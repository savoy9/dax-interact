use crate::*;
use chrono::{NaiveDate, NaiveTime, Timelike};
use dax_core::{
    ReferenceKind, quote_bracketed_name, quote_string_literal as quote, quote_table_name,
};

#[derive(Clone, Debug)]
pub struct Filter {
    pub predicate: Value,
    pub expression: String,
    pub constructor: Option<String>,
}

impl Filter {
    // Normalize before compiling: anyOf sorts columns and conditions, and a
    // ranking can itself contain filters. Never case-fold selection literals.
    pub(crate) fn context_key(&self, model: &Model) -> Result<String, Refusal> {
        fn normalize(value: &mut Value) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(normalize),
                Value::Object(obj) => {
                    for (name, child) in obj {
                        match (name.as_str(), child) {
                            ("table" | "column", Value::String(s)) => *s = key(s),
                            ("orderBy", Value::String(order)) => {
                                let tree = dax_core::parse(order, Default::default());
                                for token in tree.tokens.iter().rev() {
                                    let text = token.span.text(order);
                                    if text.starts_with(['\'', '[', '_'])
                                        || text.starts_with(char::is_alphabetic)
                                    {
                                        let start = token.span.start as usize;
                                        order.replace_range(start..start + text.len(), &key(text));
                                    }
                                }
                            }
                            ("values" | "terms" | "value", _) => {}
                            (_, child) => normalize(child),
                        }
                    }
                }
                _ => {}
            }
        }
        let mut predicate = self.predicate.clone();
        normalize(&mut predicate);
        Ok(compile(model, &predicate, None, None)?.expression)
    }

    pub(crate) fn placement_order(&self) -> (&str, &str, usize) {
        // Equal expressions can still differ in whether the writer hoists them.
        (
            &self.expression,
            self.predicate["kind"].as_str().unwrap_or_default(),
            list(&self.predicate["values"]).len(),
        )
    }

    pub fn mode(&self) -> &str {
        mode(&self.predicate)
    }

    pub fn apply(&self, expression: &str) -> String {
        match self.mode() {
            "keepFilters" => format!("KEEPFILTERS({expression})"),
            "nonVisual" => format!("NONVISUAL({expression})"),
            _ => expression.to_owned(),
        }
    }
}

fn mode(p: &Value) -> &str {
    p.get("mode")
        .map_or("keepFilters", |v| v.as_str().unwrap_or_default())
}

pub fn fields(p: &Value) -> Vec<Value> {
    for k in ["groupOnKeys", "rankingFields", "columns"] {
        if let Some(v) = p[k].as_array().filter(|v| !v.is_empty()) {
            return v.clone();
        }
    }
    p.get("column")
        .filter(|v| !v.is_null())
        .cloned()
        .into_iter()
        .collect()
}

fn table(f: &Value) -> &str {
    f["table"].as_str().unwrap_or_default()
}

fn column(f: &Value) -> &str {
    f["column"].as_str().unwrap_or_default()
}

pub fn matches(a: &Value, b: &Value) -> bool {
    key(table(a)) == key(table(b)) && key(column(a)) == key(column(b))
}

pub fn field_dax(field: &Value) -> String {
    quote_table_name(table(field)) + &quote_bracketed_name(column(field))
}

pub fn type_of<'a>(model: &'a Model, field: &'a Value) -> Option<&'a str> {
    known_data_type(
        model
            .column(table(field), column(field))
            .and_then(|c| c["dataType"].as_str()),
    )
    .or_else(|| field["dataType"].as_str())
}

fn date_literal(s: &str) -> Option<String> {
    let (date, time) = s.split_once('T').unwrap_or((s, "00:00:00"));
    let (time, fraction) = time.split_once('.').unwrap_or((time, ""));
    if date.len() != 10
        || time.len() != 8
        || fraction.len() > 3
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || date.starts_with("0000")
        || date.starts_with('-')
        || !date
            .bytes()
            .chain(time.bytes())
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':'))
    {
        return None;
    }
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let time = NaiveTime::parse_from_str(time, "%H:%M:%S").ok()?;
    if time.nanosecond() >= 1_000_000_000 {
        return None;
    }
    let fraction = fraction.trim_end_matches('0');
    let dot = if fraction.is_empty() { "" } else { "." };
    Some(format!("dt\"{date}T{time}{dot}{fraction}\""))
}

fn is_number(value: &Value) -> bool {
    value.is_number() || contracts::raw_number(value).is_some()
}

pub fn literal(value: &Value, ty: Option<&str>) -> Result<String, Refusal> {
    if let Some(raw) = contracts::raw_number(value) {
        return Ok(raw.to_owned());
    }
    match value {
        Value::Null => Ok("BLANK()".into()),
        Value::Bool(true) => Ok("TRUE()".into()),
        Value::Bool(false) => Ok("FALSE()".into()),
        Value::Number(n) => Ok(n.to_string()),
        Value::String(s)
            if ty.is_some_and(|t| {
                matches!(
                    t.to_ascii_lowercase().as_str(),
                    "date" | "datetime" | "date/time"
                )
            }) =>
        {
            date_literal(s).ok_or_else(|| {
                Refusal::new(
                    "Use ISO dates or local timestamps with at most millisecond precision.",
                )
            })
        }
        Value::String(s) => Ok(quote(s)),
        _ => Err(Refusal::new("Expected a scalar value.")),
    }
}

pub fn direction(dir: &str) -> Result<&'static str, Refusal> {
    match dir.to_ascii_uppercase().as_str() {
        "ASC" => Ok("ASC"),
        "DESC" => Ok("DESC"),
        _ => Err(Refusal::new("Expected asc or desc.")),
    }
}

fn canonical(mut values: Vec<String>) -> Vec<String> {
    values.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    values.dedup();
    values
}

pub fn compile_all(model: &Model, predicates: &Value) -> Result<Vec<Filter>, Refusal> {
    let mut filters = list(predicates)
        .iter()
        .filter(|p| !(p["kind"] == "set" && p["values"].as_array().is_some_and(Vec::is_empty)))
        .map(|p| compile(model, p, None, None))
        .collect::<Result<Vec<_>, _>>()?;
    filters.sort_by(|a, b| {
        a.expression
            .encode_utf16()
            .cmp(b.expression.encode_utf16())
            .then_with(|| a.mode().cmp(b.mode()))
    });
    Ok(filters)
}

fn same_table(fs: &[Value]) -> bool {
    fs.iter().all(|f| key(table(f)) == key(table(&fs[0])))
}

pub fn compile(
    model: &Model,
    p: &Value,
    tuple_order: Option<&[usize]>,
    binding_type: Option<&str>,
) -> Result<Filter, Refusal> {
    if p.is_null() || !matches!(mode(p), "keepFilters" | "nonVisual" | "replace") {
        return Err(Refusal::new("Missing predicate or invalid filter mode."));
    }
    let fs = fields(p);
    let mut invalid = fs.iter().filter(|f| {
        table(f).trim().is_empty()
            || column(f).trim().is_empty()
            || !model.schema.is_null() && model.column(table(f), column(f)).is_none()
    });
    let bad = invalid.next();
    if fs.is_empty() || bad.is_some() {
        let mut error = Refusal::new("Expected valid filter columns.")
            .code("DAXR1002_UNKNOWN_REFERENCE")
            .hint("Supply a valid table and column or refresh the schema.");
        if let Some(field) = bad
            && invalid.next().is_none()
            && let Some(s) = model.suggest_member(Some(table(field)), column(field), true)
        {
            error = error.hint(format!("Did you mean {s}?"));
        }
        return Err(error);
    }
    let names = fs.iter().map(field_dax).collect::<Vec<_>>();
    let col = &names[0];
    let columns = if p["kind"] == "anyOf" {
        canonical(names.clone()).join(", ")
    } else {
        names.join(", ")
    };
    let ty = type_of(model, &fs[0]).or(binding_type);
    let filter = |expression| Filter {
        predicate: p.clone(),
        expression,
        constructor: None,
    };
    let values = list(&p["values"]);
    if p["kind"] == "set"
        && !values.is_empty()
        && matches!(
            p["operator"].as_str(),
            None | Some("in" | "notIn" | "tupleSet")
        )
    {
        let row = |v: &Value| {
            if fs.len() == 1 && !v.is_array() {
                return literal(v, ty);
            }
            if list(v).len() != fs.len() {
                return Err(Refusal::new(
                    "Tuple width must match the number of columns.",
                ));
            }
            let values = fs
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    literal(
                        &v[tuple_order.map_or(i, |o| o[i])],
                        type_of(model, f).or(binding_type),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(if values.len() == 1 {
                values.join("")
            } else {
                format!("({})", values.join(", "))
            })
        };
        let rows = canonical(values.iter().map(row).collect::<Result<_, _>>()?).join(", ");
        let constructor = format!("{{ {rows} }}");
        let expression = format!("TREATAS({constructor}, {columns})");
        if p["operator"] != "notIn" {
            return Ok(Filter {
                constructor: Some(constructor),
                ..filter(expression)
            });
        }
        if !same_table(&fs) {
            return Err(Refusal::new("Excluded tuples must belong to one table."));
        }
        return Ok(filter(format!("EXCEPT(ALL({columns}), {expression})")));
    }
    if p["kind"] == "topN" {
        return ranking(model, p, &fs, &columns).map(filter);
    }
    if p["kind"] == "anyOf" && !list(&p["alternatives"]).is_empty() {
        if !same_table(&fs) {
            return Err(Refusal::new(
                "Disjunctive filters require columns from one table.",
            ));
        }
        let mut branches = Vec::new();
        for branch in list(&p["alternatives"]) {
            if list(branch).is_empty() {
                return Err(Refusal::new("Empty selection."));
            }
            let mut terms = Vec::new();
            for term in list(branch) {
                let field = &term["column"];
                if !fs.iter().any(|f| matches(f, field))
                    || mode(term) != "keepFilters"
                    || !term["parameter"].is_null()
                {
                    return Err(Refusal::new("Invalid selection comparison."));
                }
                let expr = condition(
                    model,
                    term,
                    &field_dax(field),
                    type_of(model, field).or(binding_type),
                )?;
                terms.push(format!("({expr})"));
            }
            branches.push(format!("({})", canonical(terms).join(" && ")));
        }
        return Ok(filter(format!(
            "FILTER(ALL({columns}), {})",
            canonical(branches).join(" || ")
        )));
    }
    if fs.len() != 1 {
        return Err(Refusal::new("Expected exactly one filter column."));
    }
    let mut predicate = p.clone();
    if p["kind"] == "text" && list(&p["terms"]).len() > 1 {
        predicate["terms"] = json!(text_terms(p)?);
    }
    let p = &predicate;
    if p["kind"] == "text"
        && p["operator"] == "equals"
        && p["caseSensitive"] != true
        && p["negated"] != true
        && insensitive(model)
    {
        let term = match list(&p["terms"]) {
            [s] => s.as_str(),
            _ if p["terms"].is_null() => p["value"].as_str(),
            _ => None,
        };
        if let Some(term) = term.filter(|s| can_use_equality(s)) {
            let expression = format!("TREATAS({{ {} }}, {col})", quote(term));
            return Ok(Filter {
                predicate,
                expression,
                constructor: None,
            });
        }
    }
    let cond = condition(model, p, col, ty)?;
    Ok(Filter {
        predicate,
        expression: format!("FILTER(ALL({col}), {cond})"),
        constructor: None,
    })
}

fn ranking(model: &Model, p: &Value, fs: &[Value], columns: &str) -> Result<String, Refusal> {
    let count = p["count"].as_i64().unwrap_or(0);
    let order = p["orderBy"].as_str().unwrap_or_default();
    if count <= 0 || order.trim().is_empty() || list(&p["rankingFields"]).is_empty() {
        return Err(Refusal::new(
            "Ranking needs a positive count, rankingFields and orderBy.",
        ));
    }
    let tree = dax_core::parse(order, Default::default());
    if !tree.diagnostics.is_empty()
        || tree
            .trivia
            .iter()
            .any(|t| !t.span.text(order).trim().is_empty())
        || tree.tokens.iter().any(|t| t.span.text(order) == "@")
    {
        return Err(Refusal::new(
            "Expected a single ranking expression without comments or parameters.",
        ));
    }
    let refs = tree.references(order).collect::<Vec<_>>();
    if !model.schema.is_null()
        && refs
            .iter()
            .any(|r| r.kind == ReferenceKind::Measure && !model.is_measure(&r.name, None))
    {
        return Err(Refusal::new("Unknown ranking measure."));
    }
    if !same_table(fs) {
        return Err(Refusal::new("Ranking columns must belong to one table."));
    }
    if !model.schema.is_null()
        && refs.iter().any(|r| {
            r.kind == ReferenceKind::Column
                && r.qualifier.as_deref().is_some_and(|t| {
                    model.column(t, &r.name).is_none() && !model.is_measure(&r.name, Some(t))
                })
        })
    {
        return Err(Refusal::new("Unknown ranking reference."));
    }
    let incoming = compile_all(model, &p["incomingFilters"])?;
    if incoming
        .iter()
        .any(|f| f.mode() != "keepFilters" || !f.predicate["parameter"].is_null())
    {
        return Err(Refusal::new(
            "Ranking scope accepts only intersecting filters.",
        ));
    }
    let candidates = if fs.len() == 1 {
        format!("VALUES({columns})")
    } else {
        format!("SUMMARIZE({}, {columns})", quote_table_name(table(&fs[0])))
    };
    let ties = if p["breakTies"] == true {
        fs.iter()
            .map(|f| format!(", {}, ASC", field_dax(f)))
            .collect::<String>()
    } else {
        String::new()
    };
    let dir = direction(
        p.get("direction")
            .map_or("desc", |v| v.as_str().unwrap_or_default()),
    )?;
    let mut rank = format!(
        "TOPN({count}, {candidates}, CALCULATE({}), {dir}{ties})",
        order.trim()
    );
    if !incoming.is_empty() {
        let filters = incoming
            .iter()
            .map(|f| f.apply(&f.expression))
            .collect::<Vec<_>>()
            .join(", ");
        rank = format!("CALCULATETABLE({rank}, {filters})");
    }
    Ok(format!("CALCULATETABLE({rank}, REMOVEFILTERS())"))
}

fn text_terms(p: &Value) -> Result<Vec<String>, Refusal> {
    list(&p["terms"])
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| Refusal::new("Expected text."))
        })
        .collect::<Result<_, _>>()
        .map(canonical)
}

fn insensitive(model: &Model) -> bool {
    !model.schema.is_null() && model.schema["caseSensitive"] != true
}

fn can_use_equality(s: &str) -> bool {
    s.chars().next_back().is_some_and(|c| !c.is_whitespace())
}

fn compare(model: &Model, p: &Value, col: &str, s: &str) -> Result<String, Refusal> {
    let quoted = quote(s);
    let escaped = || quote(&s.replace('~', "~~").replace('*', "~*").replace('?', "~?"));
    let sensitive = p["caseSensitive"] == true;
    let equal = |left: &str| {
        if sensitive {
            format!("EXACT({left}, {quoted})")
        } else if insensitive(model) && can_use_equality(s) {
            format!("{left} = {quoted}")
        } else {
            format!("EXACT(UPPER({left}), UPPER({quoted}))")
        }
    };
    Ok(match p["operator"].as_str() {
        Some("equals") => equal(col),
        Some("startsWith") if !sensitive && !can_use_equality(s) => {
            format!("SEARCH({}, {col}, 1, 0) == 1", escaped())
        }
        Some("startsWith") => equal(&format!("LEFT({col}, LEN({quoted}))")),
        Some("contains") if sensitive => format!("CONTAINSSTRINGEXACT({col}, {quoted})"),
        Some("contains") => format!("CONTAINSSTRING({col}, {})", escaped()),
        _ => return Err(Refusal::new("Unsupported text comparison.")),
    })
}

fn condition(model: &Model, p: &Value, col: &str, ty: Option<&str>) -> Result<String, Refusal> {
    let present = format!("NOT(ISBLANK({col}))");
    let kind = p["kind"].as_str().unwrap_or_default();
    let op = p["operator"].as_str();
    let part = p["part"].as_str().unwrap_or_default();
    let match_mode = p
        .get("match")
        .map_or("any", |v| v.as_str().unwrap_or_default());
    let values = list(&p["values"]);
    let members = || {
        values
            .iter()
            .map(|v| literal(v, ty))
            .collect::<Result<Vec<_>, _>>()
            .map(|v| canonical(v).join(", "))
    };
    Ok(match kind {
        "set" if p["values"].is_array() && matches!(op, None | Some("in" | "notIn")) => {
            let expr = if values.is_empty() {
                "FALSE()".to_owned()
            } else {
                format!("{col} IN {{ {} }}", members()?)
            };
            if op == Some("notIn") {
                format!("NOT({expr})")
            } else {
                expr
            }
        }
        "range" if !p["lower"].is_null() || !p["upper"].is_null() => {
            let mut terms = vec![present];
            for (bound, include, comparison) in [
                ("lower", "includeLower", ">"),
                ("upper", "includeUpper", "<"),
            ] {
                if !p[bound].is_null() {
                    let equals = if p[include] == false { "" } else { "=" };
                    terms.push(format!(
                        "{col} {comparison}{equals} {}",
                        literal(&p[bound], ty)?
                    ));
                }
            }
            terms.join(" && ")
        }
        "blank" if op == Some("isBlank") => format!("ISBLANK({col})"),
        "blank" if op == Some("isNotBlank") => format!("NOT ISBLANK({col})"),
        "text" if !list(&p["terms"]).is_empty() && matches!(match_mode, "any" | "all") => {
            let join = if match_mode == "any" { " || " } else { " && " };
            let terms = text_terms(p)?
                .iter()
                .map(|s| compare(model, p, col, s))
                .collect::<Result<Vec<_>, _>>()?
                .join(join);
            let positive = format!("{present} && ({terms})");
            if p["negated"] == true {
                format!("NOT({positive})")
            } else {
                positive
            }
        }
        "text" if p["value"].is_string() => format!(
            "{present} && {}",
            compare(model, p, col, p["value"].as_str().unwrap())?
        ),
        "datePart"
            if matches!(
                part,
                "year"
                    | "semester"
                    | "quarter"
                    | "month"
                    | "day"
                    | "weekday"
                    | "hour"
                    | "minute"
                    | "second"
            ) =>
        {
            let part = if part == "semester" {
                format!("INT((MONTH({col}) - 1) / 6) + 1")
            } else {
                format!("{}({col})", part.to_ascii_uppercase())
            };
            if p["values"].is_array() && values.iter().all(is_number) {
                if values.is_empty() {
                    "FALSE()".to_owned()
                } else {
                    format!("{present} && ({part}) IN {{ {} }}", members()?)
                }
            } else if is_number(&p["value"]) {
                format!("{present} && {part} = {}", literal(&p["value"], None)?)
            } else {
                return Err(Refusal::new("Expected a date part."));
            }
        }
        _ => {
            return Err(Refusal::new(format!(
                "Unsupported or incomplete {kind} predicate."
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_checks_measure_and_disallows_trivia_or_parameters() {
        let model = Model::new(&json!({
            "tables":[{"name":"T"}],
            "columns":[{"table":"T","name":"K"}],
            "measures":[{"table":"T","name":"Amount"}],
            "relationships":[]
        }))
        .unwrap();
        let mut p = json!({
            "kind":"topN",
            "rankingFields":[{"table":"T","column":"K"}],
            "count":3,
            "orderBy":"[Amount]"
        });
        assert_eq!(
            compile(&model, &p, None, None).unwrap().expression,
            "CALCULATETABLE(TOPN(3, VALUES('T'[K]), CALCULATE([Amount]), DESC), REMOVEFILTERS())"
        );
        for bad in [
            "[Other]",
            "'T'[Other]",
            "[Amount] -- comment",
            "[Amount] + @n",
        ] {
            p["orderBy"] = bad.into();
            assert!(compile(&model, &p, None, None).is_err());
        }
    }
}
