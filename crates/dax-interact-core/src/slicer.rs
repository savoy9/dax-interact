use crate::*;
use dax_core::{ReferenceKind, quote_table_name};

/// Build one page of distinct slicer options. `after` is exclusive, unlike START AT.
pub fn build_slicer_query(options: &str, schema: Option<&str>) -> String {
    contracts::export_json(|| {
        let options = contracts::read_json(options, "slicer")?;
        let schema = contracts::read_optional(schema, "schema")?;
        if schema.is_null() {
            return Ok(contracts::failure(
                "DAXR3001_SCHEMA_UNAVAILABLE",
                "Slicer options require a model schema.",
                "Supply a model schema or retry hydration.",
            ));
        }
        let model = Model::new(&schema)?;
        Ok(build(&model, &options)
            .unwrap_or_else(|e| contracts::failure(e.code, &e.message, &e.hint)))
    })
}

fn resolve(model: &Model, field: &Value) -> Result<Value, Refusal> {
    let table = field["table"].as_str().unwrap_or_default();
    let name = field["column"].as_str().unwrap_or_default();
    let Some(c) = model.unique_column(table, name) else {
        return Err(
            Refusal::new(format!("Unknown or ambiguous column: {}", field_dax(field)))
                .code("DAXR1002_UNKNOWN_REFERENCE"),
        );
    };
    let mut resolved = json!({ "table": c["table"], "column": c["name"] });
    if known_data_type(c["dataType"].as_str()).is_none() && field["dataType"].is_string() {
        resolved["dataType"] = field["dataType"].clone();
    }
    Ok(resolved)
}

fn unique_measure(model: &Model, name: &str, table: Option<&str>) -> bool {
    model.is_measure(name, table)
        && list(&model.schema["measures"])
            .iter()
            .filter(|m| same(&m["name"], name))
            .count()
            == 1
        && table.is_none_or(|t| model.column(t, name).is_none())
}

fn scope_filters(
    model: &Model,
    predicates: &[Value],
    own: &[Value],
) -> Result<Vec<Value>, Refusal> {
    let is_own = |targets: &[Value]| -> Result<bool, Refusal> {
        for f in targets {
            resolve(model, f)?;
        }
        Ok(!targets.is_empty() && targets.iter().all(|f| own.iter().any(|o| matches(f, o))))
    };
    let mut scoped = Vec::new();
    for p in predicates {
        let mut exclude = is_own(&fields(p))?;
        let keys = list(&p["groupOnKeys"]);
        if !keys.is_empty() {
            let declared = p
                .get("column")
                .filter(|v| !v.is_null())
                .map_or_else(|| list(&p["columns"]), std::slice::from_ref);
            let declared_own = is_own(declared)?;
            exclude |= keys.len() == 1 && declared_own;
        }
        // Keep mixed tuples intact: removing just one component changes their meaning.
        if exclude {
            continue;
        }
        let mut p = p.clone();
        if let Some(incoming) = p.get_mut("incomingFilters") {
            *incoming = Value::Array(scope_filters(model, list(incoming), own)?);
        }
        scoped.push(p);
    }
    Ok(scoped)
}

fn filter_args(model: &Model, options: &Value, identity: &[Value]) -> Result<Vec<String>, Refusal> {
    let own = if options["includeSelf"] == true {
        &[]
    } else {
        identity
    };
    let mut predicates = scope_filters(model, list(&options["filters"]), own)?;
    if let Some(search) = options["search"].as_str().filter(|s| !s.is_empty()) {
        predicates.push(json!({
            "kind": "text", "operator": "contains", "column": identity[0], "value": search
        }));
    } else if options["includeBlank"] == false {
        predicates
            .push(json!({ "kind": "blank", "operator": "isNotBlank", "column": identity[0] }));
    }
    let filters = compile_all(model, &Value::Array(predicates))?;
    if filters
        .iter()
        .any(|f| f.mode() != "keepFilters" || !f.predicate["parameter"].is_null())
    {
        return Err(Refusal::new(
            "Slicers accept only intersecting filters without bindings.",
        ));
    }
    Ok(filters.iter().map(|f| f.apply(&f.expression)).collect())
}

fn build(model: &Model, options: &Value) -> Result<Value, Refusal> {
    let display = resolve(model, &options["field"])?;
    let table = display["table"].as_str().unwrap();
    let mut identity = vec![display.clone()];
    if !options["key"].is_null() {
        let id = resolve(model, &options["key"])?;
        if !same(&id["table"], table) || matches(&id, &display) {
            return Err(Refusal::new(
                "Use a distinct key column on the display table.",
            ));
        }
        identity.push(id);
    }
    let args = filter_args(model, options, &identity)?;
    let mut order = Vec::new();
    let column = model
        .column(table, display["column"].as_str().unwrap())
        .unwrap();
    if let Some(sort) = column["sortByColumn"].as_str().filter(|s| !s.is_empty()) {
        order.push(resolve(model, &json!({ "table": table, "column": sort }))?);
    }
    for f in identity {
        if let Some(sort) = order.iter_mut().find(|o| matches(o, &f)) {
            *sort = f;
        } else {
            order.push(f);
        }
    }
    let columns = order.iter().map(field_dax).collect::<Vec<_>>();
    let mut rows = format!(
        "SUMMARIZE(VALUES({}), {})",
        quote_table_name(table),
        columns.join(", ")
    );
    let measure = &options["nonEmptyMeasure"];
    if !measure.is_null() {
        let name = measure["name"].as_str().unwrap_or_default();
        let home = measure["table"].as_str().unwrap_or_default();
        if !unique_measure(model, name, Some(home)) {
            return Err(Refusal::new("Unknown or ambiguous non-empty measure.")
                .code("DAXR1002_UNKNOWN_REFERENCE"));
        }
        let reference = field_dax(&json!({ "table": home, "column": name }));
        rows = format!("FILTER({rows}, NOT(ISBLANK({reference})))");
    }
    if !args.is_empty() {
        rows = format!("CALCULATETABLE({rows}, {})", args.join(", "));
    }
    page(model, options, &order, &columns, &rows)
}

fn safe_js_currency(value: f64) -> bool {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    let scaled = value * 10_000.0;
    // Even below the scaled integer limit, adjacent Currency ticks can round to
    // the same JS number. Neither neighbor may identify this cursor position.
    scaled.abs() <= MAX_SAFE_INTEGER
        && (scaled - 1.0) / 10_000.0 != value
        && (scaled + 1.0) / 10_000.0 != value
}

fn cursor_literal(value: &Value, ty: Option<&str>) -> Result<String, Refusal> {
    let compatible = match ty {
        Some("int64") => {
            value.is_i64() || contracts::raw_number(value).is_some_and(|s| s.parse::<i64>().is_ok())
        }
        Some("double" | "decimal" | "number" | "currency") => {
            value.is_number() || contracts::raw_number(value).is_some()
        }
        Some("boolean") => value.is_boolean(),
        Some("string" | "date" | "datetime" | "date/time") => value.is_string(),
        None => true,
        _ => false,
    };
    let mismatch = || {
        Refusal::new("Cursor value does not match its ordered field.")
            .code("DAXR2031_CURSOR")
            .hint("Use the last row in cursorFields order.")
    };
    if !compatible {
        return Err(mismatch());
    }
    let token = literal(value, ty).map_err(|_| mismatch())?;
    // The SDK supplies JS numbers; native JSON callers can supply exact digits.
    if cfg!(target_arch = "wasm32")
        && ty == Some("currency")
        && !token.parse::<f64>().is_ok_and(safe_js_currency)
    {
        return Err(
            Refusal::new("Currency cursor loses four-decimal precision in JavaScript.")
                .code("DAXR2031_CURSOR")
                .hint("Use a slicer ordered by fields with safely representable cursor values."),
        );
    }
    Ok(token)
}

fn page(
    model: &Model,
    options: &Value,
    order: &[Value],
    columns: &[String],
    rows: &str,
) -> Result<Value, Refusal> {
    let size = options["pageSize"].as_i64().unwrap_or(100);
    if size <= 0 {
        return Err(Refusal::new("Expected a positive page size."));
    }
    // Use the same blank-first total order for the window, output and seek predicate.
    let inner = columns
        .iter()
        .map(|c| format!("ISBLANK({c}), DESC, {c}, ASC"))
        .collect::<Vec<_>>()
        .join(", ");
    let outer = columns
        .iter()
        .map(|c| format!("ISBLANK({c}) DESC, {c} ASC"))
        .collect::<Vec<_>>()
        .join(", ");
    let render = |rows: &str| format!("EVALUATE TOPN({size}, {rows}, {inner})\nORDER BY {outer}");
    let mut dax = render(rows);
    // A type hint can change the seek literal without changing the first page's DAX.
    let types = order
        .iter()
        .map(|f| known_data_type(type_of(model, f)).map(str::to_ascii_lowercase))
        .collect::<Vec<_>>();
    let mut digest = Sha256::new();
    digest.update(&dax);
    digest.update(json!(types).to_string());
    let hash = format!("{:X}", digest.finalize());
    let after = &options["after"];
    if !after.is_null() {
        let values = list(&after["values"]);
        if after["stateHash"] != hash || values.len() != order.len() {
            return Err(Refusal::new(
                "Cursor must match this slicer query and its ordered fields.",
            )
            .code("DAXR2031_CURSOR")
            .hint("Restart from the first page."));
        }
        let mut seek = String::new();
        for ((col, ty), value) in columns.iter().zip(types).zip(values).rev() {
            let (greater, equal) = if value.is_null() {
                (format!("NOT(ISBLANK({col}))"), format!("ISBLANK({col})"))
            } else {
                let v = cursor_literal(value, ty.as_deref())?;
                (
                    format!("NOT(ISBLANK({col})) && {col} > {v}"),
                    format!("{col} == {v}"),
                )
            };
            seek = if seek.is_empty() {
                greater
            } else {
                format!("({greater}) || ({equal} && ({seek}))")
            };
        }
        dax = render(&format!("FILTER({rows}, {seek})"));
    }
    let tree = parse_query(&dax);
    if !tree.diagnostics.is_empty() {
        return Err(Refusal::new("Slicer query failed syntax validation.").code("DAXR2099_OUTPUT"));
    }
    // Ranking expressions can introduce references beyond the declared predicate fields.
    if list(&options["filters"])
        .iter()
        .any(|p| p["kind"] == "topN")
        && tree.references(&dax).any(|r| match r.kind {
            ReferenceKind::Measure => !unique_measure(model, &r.name, None),
            ReferenceKind::Column => r.qualifier.as_deref().is_some_and(|t| {
                model.unique_column(t, &r.name).is_none()
                    && !unique_measure(model, &r.name, Some(t))
            }),
            _ => false,
        })
    {
        return Err(Refusal::new("Unknown or ambiguous ranking reference.")
            .code("DAXR1002_UNKNOWN_REFERENCE"));
    }
    Ok(json!({ "dax": dax, "stateHash": hash, "cursorFields": order }))
}
