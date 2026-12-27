use crate::{contracts, key, list, model};
use serde_json::{Map, Value};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq)]
enum Source {
    File,
    Connector,
}

fn snapshot(
    [tables, columns, relationships, measures]: [&str; 4],
    case_sensitive: bool,
    collation: Option<&str>,
    source: Source,
) -> Result<Value, String> {
    let schema = model::from_info_views(
        &view("TABLES", tables, source)?,
        &view("COLUMNS", columns, source)?,
        &view("RELATIONSHIPS", relationships, source)?,
        &view("MEASURES", measures, source)?,
        case_sensitive,
        collation,
    )?;
    contracts::validate_contract(&schema, "schema")?;
    validate_references(&schema)?;
    Ok(schema)
}

/// Validate a shared or refreshed SDK snapshot without requiring CLI-only fields.
pub fn build_schema_snapshot(
    views: [&str; 4],
    case_sensitive: bool,
    collation: Option<&str>,
) -> String {
    contracts::export_json(|| snapshot(views, case_sensitive, collation, Source::Connector))
}

/// Both CLIs emit these exact bytes only after validating all four views and their references.
pub fn import_schema(
    tables: &str,
    columns: &str,
    relationships: &str,
    measures: &str,
    case_sensitive: bool,
) -> Result<String, String> {
    let mut schema = snapshot(
        [tables, columns, relationships, measures],
        case_sensitive,
        None,
        Source::File,
    )?;
    for &(name, keys) in model::SCHEMA_KEYS {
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

fn complete(payload: &Value, count: usize, source: Source) -> Result<(), String> {
    if payload
        .get("status")
        .is_some_and(|v| v != "success" && !(source == Source::Connector && v == 200))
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

fn view(name: &str, raw: &str, source: Source) -> Result<Value, String> {
    let parse = || {
        let payload = contracts::read_metadata(raw.strip_prefix('\u{feff}').unwrap_or(raw))
            .map_err(|e| e.to_string())?;
        let table = match source {
            Source::File => payload.get("table").unwrap_or(&payload),
            Source::Connector => payload.get("table").ok_or("Missing result table.")?,
        };
        let rows = table
            .get("rows")
            .unwrap_or(table)
            .as_array()
            .ok_or("Expected result rows.")?;
        complete(&payload, rows.len(), source)?;
        if payload.get("table").is_some() {
            complete(table, rows.len(), source)?;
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
            let required = match (name, source) {
                ("MEASURES", _) => &["table", "name"][..],
                (_, Source::Connector) => &["fromtable", "fromcolumn", "totable", "tocolumn"],
                (_, Source::File) => &[
                    "fromtable",
                    "fromcolumn",
                    "totable",
                    "tocolumn",
                    "fromcardinality",
                    "tocardinality",
                    "crossfilteringbehavior",
                    "isactive",
                ],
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
                    if source == Source::Connector
                        && let Some(missing) = headers.iter().find(|k| !fields.contains_key(*k))
                    {
                        return Err(format!(
                            "Row {}: missing advertised field '{missing}'.",
                            index + 1
                        ));
                    }
                }
                _ => return Err("Expected an object or a full row matching result columns.".into()),
            }
            let mut row = Value::Object(fields);
            validate_row(name, &mut row, source).map_err(|e| format!("Row {}: {e}", index + 1))?;
            result.push(row);
        }
        Ok(Value::Array(result))
    };
    parse().map_err(|e| format!("INFO.VIEW.{name}: {e}"))
}

fn validate_row(view: &str, row: &mut Value, source: Source) -> Result<(), String> {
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
            if source == Source::Connector {
                return Ok(());
            }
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
            let name = text("name")?;
            text("datatype")?;
            if source == Source::File {
                require("iskey")?;
                require("ishidden")?;
            }
            match row.get("sortbycolumn") {
                None if source == Source::Connector => {}
                Some(Value::Null) => {}
                Some(Value::String(s)) if s.is_empty() => row["sortbycolumn"] = Value::Null,
                Some(Value::String(s)) if source == Source::Connector && key(s) == key(name) => {
                    return Err("A column cannot use itself as its SortByColumn.".into());
                }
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
            if source == Source::File || row.get("isactive").is_some() {
                require("isactive")?;
            }
            for k in ["fromcardinality", "tocardinality"] {
                if source == Source::Connector && row.get(k).is_none() {
                    continue;
                }
                match text(k)?.to_ascii_lowercase().as_str() {
                    "one" | "many" | "1" | "*" => {}
                    _ => return Err(format!("Invalid '{k}'.")),
                }
            }
            let direction = match (
                source,
                row.get("crossfilteringbehavior"),
                row.get("crossfilterbehavior"),
            ) {
                (Source::Connector, None, None) => return Ok(()),
                (Source::Connector, None, Some(_)) => text("crossfilterbehavior")?,
                (Source::Connector, Some(_), Some(_)) => {
                    return Err("Duplicate filter direction.".into());
                }
                _ => text("crossfilteringbehavior")?,
            };
            match direction.to_ascii_lowercase().as_str() {
                "onedirection" | "single" | "bothdirections" | "both" => {}
                _ => return Err("Invalid CrossFilteringBehavior.".into()),
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
