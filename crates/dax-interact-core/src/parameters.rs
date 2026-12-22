use crate::*;
use NodeKind::*;
use dax_core::TokenKind;

const REQUIRED: &str = "DAXR2020_UNBOUND_REQUIRED_PARAMETER";

fn same_columns(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| matches(a, b))
}

fn tuple_order(kind: &str, bound: &[Value], p: &Value, actual: &[Value]) -> Option<Vec<usize>> {
    if kind == "scalar" || p["kind"] != "set" || bound.len() < 2 || bound.len() != actual.len() {
        return None;
    }
    let order = bound
        .iter()
        .map(|f| actual.iter().position(|a| matches(f, a)))
        .collect::<Option<Vec<_>>>()?;
    (order.iter().collect::<HashSet<_>>().len() == bound.len()).then_some(order)
}

fn accepts(kind: &str, bound: &[Value], name: &str, p: &Value) -> bool {
    if let Some(parameter) = p["parameter"].as_str() {
        return key(parameter) == name;
    }
    if kind == "scalar" {
        return false;
    }
    if bound.is_empty() {
        return kind == "filterSlot";
    }
    let actual = fields(p);
    same_columns(bound, &actual) || tuple_order(kind, bound, p, &actual).is_some()
}

fn align(model: &Model, kind: &str, bound: &[Value], f: &mut Filter) -> Result<(), Refusal> {
    let p = &f.predicate;
    let actual = fields(p);
    if let ([b], [a]) = (bound, actual.as_slice())
        && let Some(hint) = b["dataType"].as_str()
        && a["dataType"].is_null()
        && matches(a, b)
    {
        *f = compile(model, p, None, Some(hint))?;
    } else if let Some(order) = tuple_order(kind, bound, p, &actual) {
        let mut aligned = bound.to_vec();
        for (field, &i) in aligned.iter_mut().zip(&order) {
            if field["dataType"].is_null() {
                field["dataType"] = actual[i]["dataType"].clone();
            }
        }
        let mut predicate = p.clone();
        predicate["columns"] = Value::Array(aligned);
        predicate["groupOnKeys"] = Value::Null;
        *f = compile(model, &predicate, Some(&order), None)?;
    }
    Ok(())
}

fn uses(plan: &Plan, declaration: Id) -> Result<Vec<Id>, Refusal> {
    if !plan
        .variables
        .values()
        .any(|v| v.declaration == declaration)
    {
        return Err(Refusal::new("Unsupported local filter scope.").at(declaration));
    }
    Ok(identifiers(plan, declaration))
}

impl Writer<'_, '_> {
    pub fn bind(&mut self, mut remaining: Vec<Filter>) -> Result<Vec<Filter>, Refusal> {
        let plan = self.plan;
        let ast = &plan.ast;
        let mut values = IndexMap::new();
        for (name, value) in self.request["parameters"].as_object().into_iter().flatten() {
            if values.insert(key(name), (name, value)).is_some() {
                return Err(Refusal::new(format!("Duplicate parameter @{name}.")));
            }
        }
        let mut groups: IndexMap<String, Vec<Id>> = IndexMap::new();
        for &id in &plan.parameters {
            let name = ast.text(ast.expr(id).unwrap());
            groups.entry(key(name)).or_default().push(id);
        }
        for (k, (name, _)) in &values {
            if !groups.contains_key(k) {
                return Err(Refusal::new(format!("Unknown parameter @{name}.")));
            }
        }
        // A catch-all slot must not consume predicates intended for a specific binding.
        groups.sort_by_cached_key(|k, _| {
            let binding = &plan.bindings[k];
            if binding["kind"] != "filterSlot" {
                0
            } else if fields(binding).is_empty() {
                2
            } else {
                1
            }
        });
        for (k, nodes) in groups {
            let first = nodes[0];
            let name = ast.text(ast.expr(first).unwrap());
            let binding = &plan.bindings[&k];
            let kind = binding["kind"].as_str().unwrap_or_default();
            let bound = fields(binding);
            let (mut matched, left): (Vec<_>, Vec<_>) = remaining
                .into_iter()
                .partition(|f| accepts(kind, &bound, &k, &f.predicate));
            remaining = left;
            let mut supplied = values.get(&k).map(|&(_, v)| v).filter(|v| !empty(v));
            if !matched.is_empty() && supplied.is_some() {
                return Err(Refusal::new(format!("Multiple inputs for @{name}.")));
            }
            if matched.is_empty() && supplied.is_none() {
                if binding["onEmpty"] == "error" {
                    return Err(Refusal::new(format!("Required @{name} is empty."))
                        .code(REQUIRED)
                        .at(first));
                }
                if binding["onEmpty"] != "elide" && !empty(&binding["default"]) {
                    supplied = Some(&binding["default"]);
                }
                if supplied.is_none() && binding["onEmpty"] == "useDefault" {
                    return Err(Refusal::new(format!("Missing default for @{name}.")).at(first));
                }
            }
            if kind != "scalar"
                && let Some(v) = supplied
            {
                if v.is_array() && !bound.is_empty() {
                    matched.push(compile(
                        &plan.model,
                        &json!({ "kind": "set", "columns": bound, "values": v }),
                        None,
                        None,
                    )?);
                } else if v.is_object() && contracts::raw_number(v).is_none() {
                    if contracts::validate_contract(v, "predicate").is_err() {
                        return Err(
                            Refusal::new(format!("Invalid predicate for @{name}.")).at(first)
                        );
                    }
                    matched.push(compile(&plan.model, v, None, None)?);
                } else {
                    return Err(Refusal::new(format!(
                        "Expected a predicate or a list of values for @{name}."
                    ))
                    .at(first));
                }
            }
            if matched.iter().any(|f| f.mode() == "replace") && empty(&binding["default"]) {
                return Err(Refusal::new("Replacement requires a configured default.").at(first));
            }
            for f in &mut matched {
                align(&plan.model, kind, &bound, f)?;
            }
            if !bound.is_empty()
                && matched
                    .iter()
                    .any(|f| !same_columns(&bound, &fields(&f.predicate)))
            {
                return Err(Refusal::new("Parameter columns do not match predicate.").at(first));
            }
            for node in nodes {
                if kind == "scalar" {
                    let v = supplied.filter(|_| matched.is_empty()).ok_or_else(|| {
                        Refusal::new(format!("Expected a scalar for @{name}."))
                            .code(REQUIRED)
                            .at(node)
                    })?;
                    let ty = if let [f] = bound.as_slice() {
                        type_of(&plan.model, f)
                    } else {
                        None
                    };
                    self.replace(node, literal(v, ty)?);
                    if let Some(t) = self.trace.as_deref_mut() {
                        t.add(
                            "binding.scalar",
                            "scalar",
                            node,
                            "Fill the explicit scalar parameter.",
                        );
                    }
                } else {
                    self.bind_filter(node, kind, &matched)?;
                }
            }
        }
        self.finish_elision()?;
        Ok(remaining)
    }

    fn bind_filter(&mut self, node: Id, kind: &str, matched: &[Filter]) -> Result<(), Refusal> {
        let plan = self.plan;
        let ast = &plan.ast;
        let target = if kind == "filterValues" {
            argument_call(ast, node).unwrap()
        } else {
            node
        };
        let Some(first) = matched.first() else {
            self.elide(target)?;
            if let Some(t) = self.trace.as_deref_mut() {
                t.add(
                    "binding.elided",
                    kind,
                    node,
                    "Omit the empty filter binding.",
                );
            }
            return Ok(());
        };
        if kind != "filterSlot" && matched.len() > 1 {
            return Err(Refusal::new("Use filterSlot for multiple predicates.").at(node));
        }
        if kind == "filterValues" {
            let list = first
                .constructor
                .as_ref()
                .filter(|_| first.mode() != "nonVisual")
                .ok_or_else(|| Refusal::new("filterValues requires an included set.").at(node))?;
            self.replace(node, list.clone());
            if let Some(t) = self.trace.as_deref_mut() {
                t.add(
                    "binding.filter",
                    kind,
                    node,
                    "Consume filters at the explicit parameter.",
                );
            }
            return Ok(());
        }
        let slot = unwrap_slot(ast, target);
        let parent = filter_parent(ast, slot);
        let function = parent.map_or("", |id| ast.function(id));
        if ast.kind(slot) == CallExpression {
            let wrapper = ast.function(slot);
            if wrapper == "KEEPFILTERS" && first.mode() != "keepFilters"
                || wrapper == "NONVISUAL" && function != "SUMMARIZECOLUMNS"
            {
                return Err(Refusal::new("Conflicting filter wrapper.").at(node));
            }
            if matches!(function, "SUMMARIZECOLUMNS" | "ADDMISSINGITEMS")
                && first.mode() == "keepFilters"
            {
                self.intersect_cluster(parent.unwrap(), &fields(&first.predicate))?;
            }
            self.replace(
                node,
                if wrapper == "NONVISUAL" && first.mode() == "keepFilters" {
                    first.apply(&first.expression)
                } else {
                    first.expression.clone()
                },
            );
            if let Some(t) = self.trace.as_deref_mut() {
                t.add(
                    "binding.filter",
                    kind,
                    node,
                    "Fill the wrapped filter parameter.",
                );
            }
            return Ok(());
        }
        if kind == "filterSlot" && parent.is_none()
            || function != "SUMMARIZECOLUMNS" && matched.iter().any(|f| f.mode() == "nonVisual")
        {
            return Err(Refusal::new("Expected a compatible filter argument slot.").at(node));
        }
        if parent.is_none() {
            let declaration = ast
                .parent(target)
                .filter(|&p| is_declaration(ast, p))
                .ok_or_else(|| Refusal::new("Unsafe filter table location.").at(node))?;
            if first.mode() == "keepFilters" {
                for id in uses(plan, declaration)? {
                    let wrapped = unwrap_slot(ast, id);
                    let call = filter_parent(ast, wrapped)
                        .filter(|_| {
                            ast.kind(wrapped) != CallExpression
                                || ast.function(wrapped) == "KEEPFILTERS"
                        })
                        .ok_or_else(|| {
                            Refusal::new("Filter variable has a non-filter consumer.").at(id)
                        })?;
                    if matches!(ast.function(call), "SUMMARIZECOLUMNS" | "ADDMISSINGITEMS") {
                        self.intersect_cluster(call, &fields(&first.predicate))?;
                    }
                    if wrapped == id {
                        self.insert(ast.span(id).start, "KEEPFILTERS(".into());
                        self.insert(ast.span(id).end, ")".into());
                        self.intersected.insert(ast.span(id).start);
                    }
                }
            }
        }
        if matches!(function, "SUMMARIZECOLUMNS" | "ADDMISSINGITEMS") {
            for f in matched.iter().filter(|f| f.mode() == "keepFilters") {
                self.intersect_cluster(parent.unwrap(), &fields(&f.predicate))?;
            }
        }
        let text = matched
            .iter()
            .map(|f| {
                if parent.is_none() {
                    f.expression.clone()
                } else {
                    f.apply(&f.expression)
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.replace(node, text);
        if let Some(t) = self.trace.as_deref_mut() {
            t.add(
                "binding.filter",
                kind,
                node,
                "Consume filters at the explicit parameter.",
            );
        }
        Ok(())
    }

    fn elide(&mut self, mut target: Id) -> Result<(), Refusal> {
        let plan = self.plan;
        let ast = &plan.ast;
        while let Some(w) = wrapper(ast, target) {
            target = w;
        }
        if let Some(call) = filter_parent(ast, target) {
            let i = ast.args(call).iter().position(|&a| a == target).unwrap();
            self.removed.entry(call).or_default().insert(i);
        } else if let Some(declaration) = ast.parent(target).filter(|&p| is_declaration(ast, p)) {
            if !self.declarations.insert(ast.span(declaration).start) {
                return Err(Refusal::new("Circular parameter binding.").at(target));
            }
            for id in uses(plan, declaration)? {
                self.elide(id)?;
            }
            self.replace(declaration, String::new());
        } else {
            return Err(Refusal::new("Cannot elide a non-filter argument.")
                .code(REQUIRED)
                .at(target)
                .hint("Supply a default or use the parameter only in filter arguments."));
        }
        Ok(())
    }

    fn finish_elision(&mut self) -> Result<(), Refusal> {
        let plan = self.plan;
        let ast = &plan.ast;
        for (&call, indexes) in &self.removed {
            let args = ast.child(call, ArgumentList).unwrap();
            let nodes = ast.children(args);
            if indexes.len() == nodes.len() {
                return Err(Refusal::new("Cannot remove every argument.").at(call));
            }
            let mut retained = false;
            let mut commas = direct_tokens(ast, args, TokenKind::CommaToken);
            for (i, &node) in nodes.iter().enumerate() {
                let removed = indexes.contains(&i);
                if i > 0
                    && let Some(comma) = commas.next()
                    && (!retained || removed)
                {
                    self.edits.push((comma.start, comma.end, String::new()));
                }
                if removed {
                    let s = ast.span(node);
                    self.edits.push((s.start, s.end, String::new()));
                } else {
                    retained = true;
                }
            }
        }
        if !self.declarations.is_empty() {
            for v in ast
                .descendants(ast.root())
                .into_iter()
                .filter(|&v| ast.kind(v) == VariableExpression && !plan.in_definition(v))
            {
                if ast
                    .declarations(v)
                    .into_iter()
                    .all(|d| self.declarations.contains(&ast.span(d).start))
                    && let Some(ret) = ast.child(v, ReturnClause)
                    && let Some(s) = direct_tokens(ast, ret, TokenKind::ReturnKeyword).next()
                {
                    self.edits.push((s.start, s.end, String::new()));
                }
            }
        }
        Ok(())
    }
}

fn direct_tokens(ast: &Ast, id: Id, kind: TokenKind) -> impl Iterator<Item = Span> + '_ {
    ast.tree
        .children(ast::node(id))
        .iter()
        .filter_map(|child| child.token())
        .map(|token| &ast.tree.tokens[token.index()])
        .filter(move |token| token.kind == kind)
        .map(|token| token.span.into())
}

pub fn empty(v: &Value) -> bool {
    v.is_null()
        || v.as_array().is_some_and(Vec::is_empty)
        || (v["kind"] == "set" && v["values"].as_array().is_some_and(Vec::is_empty))
}

pub(crate) fn argument_call(ast: &Ast, node: Id) -> Option<Id> {
    let arg = ast.parent(node)?;
    if ast.kind(arg) != Argument {
        return None;
    }
    ast.parent(ast.parent(arg)?)
        .filter(|&c| ast.kind(c) == CallExpression)
}

fn wrapper(ast: &Ast, node: Id) -> Option<Id> {
    argument_call(ast, node).filter(|&c| matches!(ast.function(c), "KEEPFILTERS" | "NONVISUAL"))
}

fn unwrap_slot(ast: &Ast, node: Id) -> Id {
    wrapper(ast, node)
        .filter(|&c| ast.args(c).len() == 1)
        .unwrap_or(node)
}

fn filter_parent(ast: &Ast, node: Id) -> Option<Id> {
    let call = argument_call(ast, node)?;
    let args = ast.args(call);
    let i = args.iter().position(|&arg| arg == node)?;
    match ast.function(call) {
        "CALCULATETABLE" | "CALCULATE" if i > 0 => Some(call),
        "SUMMARIZECOLUMNS" if !args[..i].iter().any(|&a| ast.is_label(a)) => Some(call),
        "ADDMISSINGITEMS"
            if args[..i].iter().any(|&a| {
                let a = ast.unwrap(a);
                matches!(
                    ast.kind(a),
                    IdentifierName | CallExpression | VariableExpression
                )
            }) =>
        {
            Some(call)
        }
        _ => None,
    }
}

pub fn is_filter_argument(ast: &Ast, node: Id) -> bool {
    filter_parent(ast, unwrap_slot(ast, node)).is_some()
}

fn is_declaration(ast: &Ast, node: Id) -> bool {
    matches!(
        ast.kind(node),
        VariableDeclaration | QueryVariableDefinition
    )
}

pub fn compatible(plan: &Plan, node: Id, binding: &Value) -> bool {
    let ast = &plan.ast;
    let target = unwrap_slot(ast, node);
    let parent = filter_parent(ast, target);
    let constructor = argument_call(ast, node)
        .filter(|&c| ast.function(c) == "TREATAS" && ast.args(c).first() == Some(&node));
    match binding["kind"].as_str().unwrap_or_default() {
        "scalar" => {
            parent.is_none()
                && constructor.is_none()
                && target == node
                && scalar_compatible(plan, node)
        }
        "filterValues" => constructor.is_some_and(|c| {
            let fields = fields(binding);
            let args = ast.args(c);
            !fields.is_empty()
                && args.len() == fields.len() + 1
                && args[1..].iter().zip(&fields).all(|(&a, f)| {
                    ast.qualified_name(a).is_some_and(|(t, col)| {
                        key(t) == key(f["table"].as_str().unwrap_or_default())
                            && key(col) == key(f["column"].as_str().unwrap_or_default())
                    })
                })
        }),
        "filterTable" => {
            parent.is_some() || ast.parent(node).is_some_and(|p| is_declaration(ast, p))
        }
        "filterSlot" => parent.is_some() && target == node,
        _ => false,
    }
}

fn identifiers(plan: &Plan, declaration: Id) -> Vec<Id> {
    plan.ast
        .var_uses(declaration)
        .iter()
        .copied()
        .filter(|&id| !plan.in_definition(id))
        .collect()
}

fn scalar_compatible(plan: &Plan, node: Id) -> bool {
    let ast = &plan.ast;
    let mut pending = vec![node];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        let consumer = plan.consumer_expression(id);
        if requires_table_or_column(ast, consumer) || filter_parent(ast, consumer).is_some() {
            return false;
        }
        if let Some(decl) = ast.parent(consumer).filter(|&p| is_declaration(ast, p))
            && seen.insert(consumer)
        {
            pending.extend(identifiers(plan, decl));
        }
    }
    true
}

fn requires_table_or_column(ast: &Ast, node: Id) -> bool {
    if let Some(parent) = ast.parent(node) {
        match ast.kind(parent) {
            EvaluateStatement => return true,
            MembershipExpression => return ast.children(parent).last() == Some(&node),
            _ => {}
        }
    }
    let Some(call) = argument_call(ast, node) else {
        return false;
    };
    let args = ast.args(call);
    let Some(i) = args.iter().position(|&arg| arg == node) else {
        return false;
    };
    match ast.function(call) {
        "TOPN" | "SAMPLE" => i == 1,
        "TOPNSKIP" => i == 2,
        "CONTAINS" => i == 0 || i % 2 == 1,
        "UNION"
        | "INTERSECT"
        | "EXCEPT"
        | "CROSSJOIN"
        | "GENERATE"
        | "GENERATEALL"
        | "NATURALLEFTOUTERJOIN"
        | "NATURALINNERJOIN"
        | "ADDMISSINGITEMS"
        | "CALCULATETABLE"
        | "VALUES"
        | "DISTINCT"
        | "ALL"
        | "ALLSELECTED"
        | "REMOVEFILTERS"
        | "KEEPFILTERS"
        | "NONVISUAL"
        | "TREATAS" => true,
        "MIN" | "MAX" if args.len() == 2 => false,
        "SUMMARIZE" | "GROUPBY" => {
            i == 0
                || !ast.is_label(args[i - 1])
                || args
                    .iter()
                    .position(|&a| ast.is_label(a))
                    .is_some_and(|first| (i - first) % 2 == 0)
        }
        "COUNTROWS"
        | "FILTER"
        | "SELECTCOLUMNS"
        | "ADDCOLUMNS"
        | "ISEMPTY"
        | "SELECTEDVALUE"
        | "HASONEVALUE"
        | "HASONEFILTER"
        | "ISFILTERED"
        | "ISCROSSFILTERED"
        | "FILTERS"
        | "RELATED"
        | "RELATEDTABLE"
        | "STDEVX.P"
        | "STDEVX.S"
        | "VARX.P"
        | "VARX.S"
        | "PERCENTILEX.INC"
        | "PERCENTILEX.EXC"
        | "SUM"
        | "AVERAGE"
        | "AVERAGEA"
        | "MIN"
        | "MINA"
        | "MAX"
        | "MAXA"
        | "COUNT"
        | "COUNTA"
        | "COUNTBLANK"
        | "DISTINCTCOUNT"
        | "DISTINCTCOUNTNOBLANK"
        | "STDEV.S"
        | "STDEV.P"
        | "VAR.S"
        | "VAR.P"
        | "MEDIAN"
        | "PRODUCT"
        | "PERCENTILE.INC"
        | "PERCENTILE.EXC"
        | "SUMX"
        | "COUNTX"
        | "COUNTAX"
        | "MINX"
        | "MAXX"
        | "AVERAGEX"
        | "MEDIANX"
        | "PRODUCTX"
        | "CONCATENATEX"
        | "CONTAINSROW"
        | "RANKX" => i == 0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuple_binding_reorders_columns_and_preserves_date_type() {
        let day = json!({ "table": "Orders", "column": "Day", "dataType": "date" });
        let id = json!({ "table": "Orders", "column": "Id" });
        let config =
            json!({ "parameters": { "Pairs": { "kind": "filterValues", "columns": [day, id] } } });
        let query = "EVALUATE CALCULATETABLE(Orders, TREATAS(@Pairs, Orders[Day], Orders[Id]))";
        let plan = Plan::new(query.into(), &config, &Value::Null).unwrap();
        assert!(compatible(
            &plan,
            plan.parameters[0],
            &config["parameters"]["Pairs"]
        ));
        let filters = compile_all(
            &plan.model,
            &json!([{
                "kind": "set",
                "columns": [id, { "table": "orders", "column": "day" }],
                "values": [[1, "2024-02-29"]]
            }]),
        )
        .unwrap();
        let mut writer = Writer::new(&plan, &Value::Null, None);
        assert!(writer.bind(filters).unwrap().is_empty());
        assert!(
            writer
                .render(None)
                .unwrap()
                .contains("{ (dt\"2024-02-29T00:00:00\", 1) }")
        );
    }

    #[test]
    fn empty_filter_removes_variable_return_and_filter_separators() {
        let config = json!({
            "parameters": {
                "P": { "kind": "filterTable" },
                "Rest": { "kind": "filterSlot" }
            }
        });
        let query = "EVALUATE VAR F = @P RETURN CALCULATETABLE(Orders, KEEPFILTERS(F), @Rest)";
        let plan = Plan::new(query.into(), &config, &Value::Null).unwrap();
        let request =
            json!({ "parameters": { "p": null, "rest": { "kind": "set", "values": [] } } });
        let mut writer = Writer::new(&plan, &request, None);
        writer.bind(vec![]).unwrap();
        assert_eq!(
            writer.render(None).unwrap().replace(' ', ""),
            "EVALUATECALCULATETABLE(Orders)"
        );
    }
}
