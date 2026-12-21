use crate::*;
use NodeKind::*;

pub(crate) fn suggest(dax: String, config: &Value, schema: &Value) -> Result<Value, String> {
    let plan = Plan::new(dax, config, schema)?;
    let mut diagnostics: Vec<Value> = list(&plan.analysis["diagnostics"])
        .iter()
        .filter(|d| {
            matches!(
                d["code"].as_str(),
                Some(
                    "DAXR1000_PARSE"
                        | "DAXR1001_QUERY"
                        | "DAXR1002_UNKNOWN_REFERENCE"
                        | "DAXR2021_BINDING"
                        | "DAXR2022_UNUSED_PARAMETER"
                        | "DAXR3001_SCHEMA_UNAVAILABLE"
                )
            )
        })
        .cloned()
        .collect();
    if diagnostics.iter().any(|d| {
        matches!(
            d["code"].as_str(),
            Some("DAXR1000_PARSE" | "DAXR1001_QUERY")
        )
    }) {
        return Ok(json!({
            "suggestions": [],
            "diagnostics": diagnostics
        }));
    }

    let ast = &plan.ast;
    let resolve_column = |field: &Value| -> Option<Value> {
        let table = field["table"].as_str().unwrap_or_default();
        let col = field["column"].as_str().unwrap_or_default();
        let matches: Vec<&Value> = if schema.is_null() {
            vec![]
        } else {
            list(&schema["columns"])
                .iter()
                .filter(|c| {
                    c["table"].as_str().is_some_and(|t| key(t) == key(table))
                        && c["name"].as_str().is_some_and(|n| key(n) == key(col))
                })
                .take(2)
                .collect()
        };
        if !schema.is_null() && matches.len() != 1
            || plan.model.is_measure(col, Some(table))
            || shadows_column(ast, table, col)
        {
            return None;
        }
        if let [column] = matches.as_slice() {
            let mut resolved = json!({
                "table": column["table"],
                "column": column["name"]
            });
            if let Some(ty) = known_data_type(column["dataType"].as_str()) {
                resolved["dataType"] = ty.into();
            }
            Some(resolved)
        } else {
            Some(field.clone())
        }
    };

    // Include unsupported definition uses so a second, valid use cannot confirm the same name.
    let mut groups: IndexMap<String, (String, Vec<Id>)> = IndexMap::new();
    for n in ast.descendants(ast.root()) {
        if plan.is_parameter(n) {
            let name = plan.parameter_name(n);
            groups
                .entry(key(name))
                .or_insert_with(|| (name.to_owned(), vec![]))
                .1
                .push(n);
        }
    }

    let mut suggestions = vec![];
    for (k, (group_name, nodes)) in groups {
        let mut report = |message: &str, conflict: bool| {
            let code = if conflict {
                "DAXR2023_BINDING_CONFLICT"
            } else {
                "DAXR2024_BINDING_UNRESOLVED"
            };
            let hint = if conflict {
                "Reconcile the binding or use separate parameters."
            } else {
                "Check the column and supply an explicit binding."
            };
            for &use_id in &nodes {
                diagnostics.push(plan.report(
                    code,
                    &format!("@{group_name}: {message}"),
                    hint,
                    ast.span(use_id),
                    "error",
                ));
            }
        };

        let authored = plan.bindings.get(&k);
        let configured = authored.is_some();
        let authored = authored.filter(|v| !v.is_null());
        let uses: Vec<Option<Value>> = nodes.iter().map(|&p| candidate(&plan, p)).collect();
        let first = uses.iter().find_map(Option::as_ref);
        if let Some(first_binding) = first
            && let Some(candidate_col) = first_binding.get("column").filter(|v| !v.is_null())
        {
            let first_kind = first_binding["kind"].as_str().unwrap_or_default();
            let conflicting_use = uses.iter().flatten().any(|u| {
                u["kind"].as_str().unwrap_or_default() != first_kind
                    || !matches(candidate_col, &u["column"])
            });
            let conflicting_binding = authored.is_some_and(|a| {
                let a_fields = fields(a);
                a["kind"].as_str().unwrap_or_default() != first_kind
                    || !a_fields.is_empty()
                        && (a_fields.len() != 1 || !matches(candidate_col, &a_fields[0]))
            });
            if conflicting_use || conflicting_binding {
                report(
                    "Uses or configured binding disagree on kind or column.",
                    true,
                );
                continue;
            }
        }
        if configured {
            if !schema.is_null()
                && let Some(a) = authored
            {
                let a_kind = a["kind"].as_str().unwrap_or_default();
                let a_fields = fields(a);
                if a_kind == "filterValues" || (a_kind == "scalar" && a_fields.len() == 1) {
                    for source in &a_fields {
                        if let Some(hint) = source["dataType"].as_str()
                            && let Some(resolved) = resolve_column(source)
                            && let Some(ty) = resolved["dataType"].as_str()
                            && literal_family(hint) != literal_family(ty)
                        {
                            report(
                                &format!(
                                    "Configured type disagrees with {}.",
                                    field_dax(&resolved)
                                ),
                                true,
                            );
                        }
                    }
                }
            }
            continue;
        }
        let Some(first_binding) = first else {
            report(
                "Expected a direct single-column TREATAS constructor or a comparison with a qualified column.",
                false,
            );
            continue;
        };
        if uses.iter().any(Option::is_none) {
            report(
                "Another use has an unsupported position or ambiguous lineage.",
                true,
            );
            continue;
        }
        let column = &first_binding["column"];
        let Some(field) = resolve_column(column) else {
            report(
                &format!(
                    "{} does not resolve to a unique model column.",
                    field_dax(column)
                ),
                false,
            );
            continue;
        };
        let first_kind = first_binding["kind"].as_str().unwrap_or_default();
        let mut reason = if first_kind == "filterValues" {
            "Direct single-column TREATAS constructor.".to_owned()
        } else {
            "Direct scalar comparison with a qualified column.".to_owned()
        };
        if field["dataType"].is_string() {
            reason.push_str(" Model column and type confirmed.");
        } else if schema.is_null() {
            reason.push_str(" No schema supplied.");
        } else {
            reason.push_str(" Column type is missing or unknown.");
        }
        let evidence = if field["dataType"].is_string() {
            "schemaConfirmed"
        } else {
            "syntaxOnly"
        };
        let spans: Vec<Value> = nodes
            .iter()
            .map(|&p| ast.source_span(ast.span(p)))
            .collect();
        suggestions.push(json!({
            "name": group_name,
            "binding": {
                "kind": first_kind,
                "column": field
            },
            "evidence": evidence,
            "spans": spans,
            "reason": reason
        }));
    }

    Ok(json!({
        "suggestions": suggestions,
        "diagnostics": diagnostics
    }))
}

fn literal_family(ty: &str) -> Option<String> {
    let known = known_data_type(Some(ty))?.to_ascii_lowercase();
    Some(match known.as_str() {
        "int64" | "double" | "decimal" | "currency" | "number" => "number".into(),
        "date" | "datetime" | "date/time" => "datetime".into(),
        _ => known,
    })
}

fn candidate(plan: &Plan, parameter: Id) -> Option<Value> {
    let ast = &plan.ast;
    let operand = ast.expr(parameter)?;
    if ast.kind(operand) != IdentifierName || plan.in_definition(parameter) {
        return None;
    }
    let parent = ast.parent(parameter)?;
    let binding = if ast.kind(parent) == Argument
        && let Some(arg_list) = ast.parent(parent)
        && let Some(call) = ast.parent(arg_list)
        && ast.kind(call) == CallExpression
        && ast.function(call) == "TREATAS"
        && ast.argument_slot_count(call) == 2
        && let [value, col] = ast.args(call)[..]
        && value == parameter
        && let Some((table, column)) = ast.qualified_name(col)
    {
        json!({
            "kind": "filterValues",
            "column": { "table": table, "column": column }
        })
    } else if ast.kind(parent) == BinaryExpression
        && matches!(
            plan.operator(parent),
            "=" | "==" | "<>" | "<" | "<=" | ">" | ">="
        )
        && let [left, right] = ast.children(parent)[..]
        && let other = if left == parameter { right } else { left }
        && let Some((table, column)) = ast.qualified_name(other)
    {
        json!({
            "kind": "scalar",
            "column": { "table": table, "column": column }
        })
    } else {
        return None;
    };
    parameters::compatible(plan, parameter, &binding).then_some(binding)
}

fn shadows_column(ast: &Ast, table: &str, col: &str) -> bool {
    let Some(define) = ast.child(ast.root(), DefineSection) else {
        return false;
    };
    ast.children(define).into_iter().any(|d| match ast.kind(d) {
        TableDefinition => key(ast.name(d)) == key(table),
        ColumnDefinition | MeasureDefinition => ast
            .children(d)
            .first()
            .and_then(|&q| ast.qualified_name(q))
            .is_some_and(|(t, c)| key(t) == key(table) && key(c) == key(col)),
        _ => false,
    })
}
