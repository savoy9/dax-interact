use serde::Deserializer;
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json, value::RawValue};
use std::fmt;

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
    let v = read_value(raw, 0, matches!(kind, "request" | "config")).map_err(|e| {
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
    Ok(v)
}

fn escape_number_object(map: &mut serde_json::Map<String, Value>) {
    if map.len() == 1 && map.contains_key(RAW_NUMBER_KEY) {
        map.insert("\0user".into(), Value::Null);
    }
}

// Value callers must cross the same boundary as JSON callers: an object never
// acquires the identity of a numeric token, even if it copies our internal tag.
pub fn input_value(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(input_value).collect()),
        Value::Object(map) => {
            let mut map = map
                .iter()
                .map(|(k, v)| (k.clone(), input_value(v)))
                .collect();
            escape_number_object(&mut map);
            Value::Object(map)
        }
        _ => v.clone(),
    }
}

fn read_value(raw: &str, depth: usize, preserve_numbers: bool) -> serde_json::Result<Value> {
    let raw = raw.trim_matches([' ', '\t', '\r', '\n']);
    let container = matches!(raw.as_bytes().first(), Some(b'{' | b'['));
    if !container {
        let value: Value = serde_json::from_str(raw)?;
        return Ok(match &value {
            Value::Number(n) if preserve_numbers && n.as_str() != raw => {
                json!({ RAW_NUMBER_KEY: raw })
            }
            _ => value,
        });
    }
    // RawValue skips nested containers without using serde_json's recursion
    // budget. Carry its default 128-level budget across the borrowed subvalues.
    if depth >= 127 {
        return Err(serde_json::Error::custom("recursion limit exceeded"));
    }
    let mut deserializer = serde_json::Deserializer::from_str(raw);
    let value = deserializer.deserialize_any(Container {
        depth: depth + 1,
        preserve_numbers,
    })?;
    deserializer.end()?;
    Ok(value)
}

struct Container {
    depth: usize,
    preserve_numbers: bool,
}

impl<'de> Visitor<'de> for Container {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a JSON object or array")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Value, M::Error> {
        let mut map = serde_json::Map::new();
        while let Some((key, raw)) = access.next_entry::<String, &RawValue>()? {
            // Decode each occurrence independently, then replace it atomically.
            // This also validates strings in discarded duplicate properties.
            let value = read_value(raw.get(), self.depth, self.preserve_numbers)
                .map_err(M::Error::custom)?;
            map.insert(key, value);
        }
        escape_number_object(&mut map);
        Ok(Value::Object(map))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut access: S) -> Result<Value, S::Error> {
        let mut values = Vec::new();
        while let Some(raw) = access.next_element::<&RawValue>()? {
            values.push(
                read_value(raw.get(), self.depth, self.preserve_numbers)
                    .map_err(S::Error::custom)?,
            );
        }
        Ok(Value::Array(values))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_raw_values_retain_the_json_recursion_limit() {
        for depth in [126, 127, 128, 129] {
            let raw = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
            let expected = serde_json::from_str::<Value>(&raw);
            assert_eq!(expected.is_ok(), read_json(&raw, "json").is_ok(), "{depth}");
        }
    }

    #[test]
    fn borrowed_raw_values_still_validate_discarded_duplicates_and_trailing_input() {
        for raw in [
            r#"{"N":"\ud800","N":1}"#,
            r#"{"N":{"\ud800":0},"N":1}"#,
            r#"{"N":[1,],"N":1}"#,
            r#"{"N":1} false"#,
            "\u{a0}{\"N\":1}",
        ] {
            assert!(read_json(raw, "json").is_err(), "{raw}");
        }
    }
}
