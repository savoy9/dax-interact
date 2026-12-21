use serde_json::{Value, json};

pub fn timing(prepare: f64, rewrite: f64) -> Value {
    json!({
        "prepareMs": prepare,
        "rewriteMs": rewrite,
        "totalMs": prepare + rewrite
    })
}

pub fn failure(code: &str, message: &str, hint: &str) -> Value {
    json!({
        "status": "refused",
        "appliedStrategy": {
            "usedSchema": false,
            "boundParameters": [],
            "injectedSites": 0
        },
        "diagnostics": [{
            "code": code,
            "severity": "error",
            "span": { "line": 1, "col": 1, "length": 0 },
            "message": message,
            "fixHint": hint
        }],
        "metrics": timing(0.0, 0.0)
    })
}

pub fn export_json(f: impl FnOnce() -> Result<Value, String>) -> String {
    f().unwrap_or_else(|e| {
        failure(
            "DAXR1004_INVALID_REQUEST",
            &e,
            "Check the input JSON against the DAX contract.",
        )
    })
    .to_string()
}

const RAW_NUMBER_KEY: &str = "\0dax_raw_number";

pub fn raw_number(v: &Value) -> Option<&str> {
    let map = v.as_object()?;
    if map.len() == 1 {
        map.get(RAW_NUMBER_KEY).and_then(Value::as_str)
    } else {
        None
    }
}

pub fn read_json(raw: &str, kind: &str) -> Result<Value, String> {
    let mut v: Value = serde_json::from_str(raw).map_err(|e| {
        // serde_json decodes escaped UTF-16 eagerly; normalize lone-surrogate errors cleanly.
        let message = e.to_string();
        if !message.contains("hex escape") && !message.contains("surrogate") {
            return message;
        }
        if kind == "json" && raw.trim_start().starts_with('[') {
            return "Invalid INFO.VIEW row encoding.".into();
        }
        let suffix = raw
            .lines()
            .nth(e.line().saturating_sub(1))
            .and_then(|line| line.get(e.column().saturating_sub(1)..))
            .unwrap_or_default();
        if suffix
            .split_once('"')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with(':'))
        {
            "Invalid JSON property name.".into()
        } else {
            "Invalid JSON string.".into()
        }
    })?;
    if v.is_null() {
        return Err("Expected a non-null document.".into());
    }
    validate_contract(&v, kind)?;
    if matches!(kind, "request" | "config") {
        preserve_raw_numbers(raw, &mut v);
    }
    Ok(v)
}

fn preserve_raw_numbers(raw: &str, v: &mut Value) {
    let mut cursor = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    walk_json(&mut cursor, v);
}

fn skip_ws(s: &mut &str) {
    *s = s.trim_start_matches([' ', '\t', '\r', '\n']);
}

fn scan_json_string<'a>(s: &mut &'a str) -> Option<&'a str> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => {
                let tok = &s[..=i];
                *s = &s[i + 1..];
                return Some(tok);
            }
            _ => i += 1,
        }
    }
    None
}

fn scan_json_token<'a>(s: &mut &'a str) -> &'a str {
    let end = s
        .bytes()
        .position(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}' | b':'))
        .unwrap_or(s.len());
    let tok = &s[..end];
    *s = &s[end..];
    tok
}

fn skip_json_value(s: &mut &str) {
    skip_ws(s);
    match s.as_bytes().first() {
        Some(b'"') => {
            let _ = scan_json_string(s);
        }
        Some(b'[') => {
            *s = &s[1..];
            skip_ws(s);
            if s.starts_with(']') {
                *s = &s[1..];
                return;
            }
            loop {
                skip_json_value(s);
                skip_ws(s);
                if s.starts_with(',') {
                    *s = &s[1..];
                } else {
                    if s.starts_with(']') {
                        *s = &s[1..];
                    }
                    break;
                }
            }
        }
        Some(b'{') => {
            *s = &s[1..];
            skip_ws(s);
            if s.starts_with('}') {
                *s = &s[1..];
                return;
            }
            loop {
                skip_ws(s);
                let _ = scan_json_string(s);
                skip_ws(s);
                if s.starts_with(':') {
                    *s = &s[1..];
                }
                skip_json_value(s);
                skip_ws(s);
                if s.starts_with(',') {
                    *s = &s[1..];
                } else {
                    if s.starts_with('}') {
                        *s = &s[1..];
                    }
                    break;
                }
            }
        }
        _ => {
            let _ = scan_json_token(s);
        }
    }
}

fn walk_json(s: &mut &str, v: &mut Value) {
    skip_ws(s);
    match s.as_bytes().first() {
        Some(b'"') => {
            let _ = scan_json_string(s);
        }
        Some(b'[') => {
            *s = &s[1..];
            skip_ws(s);
            if s.starts_with(']') {
                *s = &s[1..];
                return;
            }
            if let Value::Array(items) = v {
                for item in items.iter_mut() {
                    walk_json(s, item);
                    skip_ws(s);
                    if s.starts_with(',') {
                        *s = &s[1..];
                    }
                }
                skip_ws(s);
                if s.starts_with(']') {
                    *s = &s[1..];
                }
            }
        }
        Some(b'{') => {
            *s = &s[1..];
            skip_ws(s);
            if s.starts_with('}') {
                *s = &s[1..];
                return;
            }
            if let Value::Object(map) = v {
                loop {
                    skip_ws(s);
                    let Some(raw_key) = scan_json_string(s) else {
                        break;
                    };
                    skip_ws(s);
                    if s.starts_with(':') {
                        *s = &s[1..];
                    }
                    let decoded: Option<String> = serde_json::from_str(raw_key).ok();
                    if let Some(child) = decoded.as_deref().and_then(|k| map.get_mut(k)) {
                        skip_ws(s);
                        let matches_shape = match (s.as_bytes().first(), &*child) {
                            (Some(b'{'), Value::Object(_)) => true,
                            (Some(b'['), Value::Array(_)) => true,
                            (Some(b'"'), Value::String(_)) => true,
                            (Some(b'-' | b'0'..=b'9'), Value::Number(_)) => true,
                            (Some(b'-' | b'0'..=b'9'), Value::Object(_))
                                if raw_number(child).is_some() =>
                            {
                                true
                            }
                            (Some(b't' | b'f'), Value::Bool(_)) => true,
                            (Some(b'n'), Value::Null) => true,
                            _ => false,
                        };
                        if matches_shape {
                            walk_json(s, child);
                        } else {
                            skip_json_value(s);
                        }
                    } else {
                        skip_json_value(s);
                    }
                    skip_ws(s);
                    if s.starts_with(',') {
                        *s = &s[1..];
                    } else {
                        if s.starts_with('}') {
                            *s = &s[1..];
                        }
                        break;
                    }
                }
                if map.len() == 1 && map.contains_key(RAW_NUMBER_KEY) {
                    map.insert("\0user".into(), Value::Null);
                }
            }
        }
        Some(b'-' | b'0'..=b'9') => {
            let tok = scan_json_token(s);
            if let Value::Number(n) = v
                && n.as_str() == tok
            {
                return;
            }
            if v.is_number() || raw_number(v).is_some() {
                if let Ok(n) = serde_json::from_str::<serde_json::Number>(tok)
                    && n.as_str() == tok
                {
                    *v = Value::Number(n);
                } else {
                    let mut m = serde_json::Map::with_capacity(1);
                    m.insert(RAW_NUMBER_KEY.into(), Value::String(tok.to_owned()));
                    *v = Value::Object(m);
                }
            }
        }
        _ => {
            let _ = scan_json_token(s);
        }
    }
}

pub fn read_optional(raw: Option<&str>, kind: &str) -> Result<Value, String> {
    raw.map_or(Ok(Value::Null), |s| read_json(s, kind))
}

// Mirror the closed records at the boundary while retaining open JSON
// values (notably parameter defaults) for context-dependent compilation.
pub fn validate_contract(v: &Value, kind: &str) -> Result<(), String> {
    if kind == "json" {
        return Ok(());
    }
    if let Some(item) = kind.strip_prefix("[]") {
        for x in v.as_array().ok_or_else(|| format!("Expected {kind}."))? {
            if !x.is_null() {
                validate_contract(x, item)?;
            }
        }
        return Ok(());
    }
    if matches!(kind, "str" | "bool" | "int") {
        return if match kind {
            "str" => v.is_string(),
            "bool" => v.is_boolean(),
            _ => v.is_i64(),
        } {
            Ok(())
        } else {
            Err(format!("Expected {kind}."))
        };
    }
    let fields = match kind {
        "request" => {
            "explain:bool filters:[]predicate highlights:[]predicate highlightMode:str baselineCached:bool orderBy:[]sort startAt:cursor parameters:map config:config"
        }
        "config" => "parameters:bindings",
        "field" => "table:str column:str dataType:str",
        "binding" => "kind:str column:field default:json onEmpty:str columns:[]field",
        "sort" => "alias:str column:field direction:str",
        "cursor" => "values:[]json stateHash:str",
        "predicate" => {
            "kind:str column:field operator:str values:[]json columns:[]field value:json lower:json upper:json includeLower:bool includeUpper:bool caseSensitive:bool part:str count:int direction:str orderBy:str rankingFields:[]field incomingFilters:[]predicate groupOnKeys:[]field mode:str parameter:str alternatives:[][]predicate terms:[]str match:str negated:bool breakTies:bool"
        }
        "schema" => {
            "tables:[]table columns:[]column relationships:[]relationship measures:[]measure caseSensitive:bool collation:str"
        }
        "table" => "name:str isHidden:bool isCalculationGroup:bool",
        "column" => "table:str name:str dataType:str sortByColumn:str isKey:bool isHidden:bool",
        "measure" => "table:str name:str",
        "relationship" => {
            "fromTable:str fromColumn:str toTable:str toColumn:str fromCardinality:str toCardinality:str crossFilterBehavior:str isActive:bool"
        }
        "map" | "bindings" => "",
        _ => return Err(format!("Unknown contract {kind}.")),
    };
    for (k, item) in v
        .as_object()
        .ok_or_else(|| format!("Expected {kind} object."))?
    {
        let ty = match kind {
            "bindings" => "binding",
            "map" => "json",
            _ => {
                fields
                    .split_ascii_whitespace()
                    .filter_map(|f| f.split_once(':'))
                    .find(|(name, _)| *name == k)
                    .ok_or_else(|| format!("Unmapped property '{k}' in {kind}."))?
                    .1
            }
        };
        if !item.is_null() || matches!(ty, "bool" | "int") {
            validate_contract(item, ty)?;
        }
    }
    Ok(())
}
