use crate::{contracts, key, list, model};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Import a complete snapshot, unlike best-effort SDK hydration. Both CLIs emit
/// these exact bytes only after validating all four views and their references.
pub fn import_schema(
    tables: &str,
    columns: &str,
    relationships: &str,
    measures: &str,
    case_sensitive: bool,
) -> Result<String, String> {
    let mut schema = model::from_info_views(
        &view("TABLES", tables)?,
        &view("COLUMNS", columns)?,
        &view("RELATIONSHIPS", relationships)?,
        &view("MEASURES", measures)?,
        case_sensitive,
        None,
    )?;
    contracts::validate_contract(&schema, "schema")?;
    validate_references(&schema)?;
    for (name, keys) in [
        ("tables", &["name"][..]),
        ("columns", &["table", "name"]),
        ("measures", &["table", "name"]),
        (
            "relationships",
            &["fromTable", "fromColumn", "toTable", "toColumn"],
        ),
    ] {
        let rows = schema[name].as_array_mut().unwrap();
        rows.sort_unstable_by(|a, b| {
            keys.iter()
                .map(|k| a[k].as_str())
                .cmp(keys.iter().map(|k| b[k].as_str()))
        });
    }
    Ok(format!("{schema:#}\n"))
}

fn validate_references(schema: &Value) -> Result<(), String> {
    let field =
        |table: &Value, name: &Value| (key(table.as_str().unwrap()), key(name.as_str().unwrap()));
    let mut fields = HashSet::new();
    for column in list(&schema["columns"]) {
        if !fields.insert(field(&column["table"], &column["name"])) {
            return Err("Duplicate column in INFO.VIEW.COLUMNS.".into());
        }
    }
    let check = |table: &Value, column: &Value| {
        let id = field(table, column);
        if !fields.contains(&id) {
            return Err(format!(
                "Missing column {table}[{column}] in INFO.VIEW.COLUMNS."
            ));
        }
        Ok(id)
    };
    for column in list(&schema["columns"]) {
        if let Some(sort) = column.get("sortByColumn") {
            check(&column["table"], sort)?;
        }
    }
    let mut edges = HashSet::new();
    for r in list(&schema["relationships"]) {
        let from = check(&r["fromTable"], &r["fromColumn"])?;
        let to = check(&r["toTable"], &r["toColumn"])?;
        if !edges.insert((from, to)) {
            return Err("Duplicate relationship in INFO.VIEW.RELATIONSHIPS.".into());
        }
    }
    let mut names = HashSet::new();
    for m in list(&schema["measures"]) {
        if !names.insert(key(m["name"].as_str().unwrap())) {
            return Err("Duplicate measure in INFO.VIEW.MEASURES.".into());
        }
    }
    Ok(())
}

fn complete(payload: &Value, count: usize) -> Result<(), String> {
    if payload.get("status").is_some_and(|v| v != "success")
        || payload.get("ok").is_some_and(|v| v != true)
        || [
            "error",
            "queryError",
            "responseError",
            "truncation",
            "preview",
        ]
        .iter()
        .any(|k| !payload[k].is_null())
        || payload
            .get("errors")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        || ["truncated", "isTruncated", "incomplete", "hasMore"]
            .iter()
            .any(|k| payload.get(k).is_some_and(|v| v != false))
        || ["rowCount", "totalRows", "returnedRows"].iter().any(|k| {
            payload
                .get(k)
                .is_some_and(|v| v.as_u64() != Some(count as u64))
        })
    {
        return Err("Failed, incomplete or truncated result; supply the full result file.".into());
    }
    Ok(())
}

fn view(name: &str, raw: &str) -> Result<Value, String> {
    let parse = || {
        let payload = contracts::read_metadata(raw.strip_prefix('\u{feff}').unwrap_or(raw))
            .map_err(|e| e.to_string())?;
        let table = payload.get("table").unwrap_or(&payload);
        let rows = table
            .get("rows")
            .unwrap_or(table)
            .as_array()
            .ok_or("Expected result rows.")?;
        complete(&payload, rows.len())?;
        if payload.get("table").is_some() {
            complete(table, rows.len())?;
        }
        if rows.is_empty() && matches!(name, "TABLES" | "COLUMNS") {
            return Err(format!("No {}.", name.to_ascii_lowercase()));
        }
        let mut headers = Vec::new();
        if let Some(columns) = table.get("columns") {
            for col in columns.as_array().ok_or("Expected result columns.")? {
                let field =
                    model::info_field(col["name"].as_str().ok_or("Missing result column name.")?);
                if field.trim().is_empty() || headers.contains(&field) {
                    return Err(format!("Empty or duplicate result column '{field}'."));
                }
                headers.push(field);
            }
        }
        if rows.is_empty() && !headers.is_empty() {
            let required = if name == "MEASURES" {
                &["table", "name"][..]
            } else {
                &[
                    "fromtable",
                    "fromcolumn",
                    "totable",
                    "tocolumn",
                    "fromcardinality",
                    "tocardinality",
                    "crossfilteringbehavior",
                    "isactive",
                ]
            };
            for k in required {
                if !headers.iter().any(|h| h == k) {
                    return Err(format!("Missing result column '{k}'."));
                }
            }
        }
        let mut result = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let mut fields = Map::new();
            match row {
                Value::Array(values) if !headers.is_empty() && headers.len() == values.len() => {
                    fields.extend(headers.iter().cloned().zip(values.iter().cloned()));
                }
                Value::Object(values) => {
                    for (k, v) in values {
                        if fields.insert(model::info_field(k), v.clone()).is_some() {
                            return Err(format!("Duplicate field '{k}'."));
                        }
                    }
                }
                _ => return Err("Expected an object or a full row matching result columns.".into()),
            }
            let mut row = Value::Object(fields);
            validate_row(name, &mut row).map_err(|e| format!("Row {}: {e}", index + 1))?;
            result.push(row);
        }
        Ok(Value::Array(result))
    };
    parse().map_err(|e| format!("INFO.VIEW.{name}: {e}"))
}

fn validate_row(view: &str, row: &mut Value) -> Result<(), String> {
    let text = |k: &str| {
        row[k]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("Missing or invalid '{k}'."))
    };
    let require = |k: &str| {
        if row[k].is_null() {
            return Err(format!("Missing '{k}'."));
        }
        Ok(())
    };
    match view {
        "TABLES" => {
            text("name")?;
            require("ishidden")?;
            if row.get("iscalculationgroup").is_some() {
                require("iscalculationgroup")?;
            } else if !row
                .get("calculationgroupprecedence")
                .is_some_and(|v| v.is_null() || v.is_i64())
            {
                return Err("Missing or invalid CalculationGroupPrecedence.".into());
            }
        }
        "COLUMNS" => {
            text("table")?;
            text("name")?;
            text("datatype")?;
            require("iskey")?;
            require("ishidden")?;
            match row.get("sortbycolumn") {
                Some(Value::Null) => {}
                Some(Value::String(s)) if s.is_empty() => row["sortbycolumn"] = Value::Null,
                Some(Value::String(_)) => {}
                _ => return Err("Missing or invalid SortByColumn (use null for none).".into()),
            }
        }
        "MEASURES" => {
            text("table")?;
            text("name")?;
        }
        "RELATIONSHIPS" => {
            for k in ["fromtable", "fromcolumn", "totable", "tocolumn"] {
                text(k)?;
            }
            require("isactive")?;
            for k in ["fromcardinality", "tocardinality"] {
                match text(k)?.to_ascii_lowercase().as_str() {
                    "one" | "many" | "1" | "*" => {}
                    _ => return Err(format!("Invalid '{k}'.")),
                }
            }
            let direction = text("crossfilteringbehavior")?.to_ascii_lowercase();
            match direction.as_str() {
                "onedirection" | "single" | "bothdirections" | "both" => {}
                _ => return Err("Invalid CrossFilteringBehavior.".into()),
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
