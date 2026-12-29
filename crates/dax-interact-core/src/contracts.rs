use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json, value::RawValue};
use std::{cell::Cell, collections::BTreeMap, fmt, io};

/// Split a native request for callers that need to move `config` to preparation.
/// Preserve raw literals and validate overwritten fields before the final contract read.
pub fn request_fields(raw: &str) -> Result<BTreeMap<String, Box<RawValue>>, String> {
    struct Fields;

    impl<'de> Visitor<'de> for Fields {
        type Value = BTreeMap<String, Box<RawValue>>;

        fn expecting(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
            fmt.write_str("a request object")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
            let mut fields = Self::Value::new();
            while let Some((key, value)) = access.next_entry::<String, Box<RawValue>>()? {
                if let Some(previous) = fields.get(&key) {
                    let discarded = read_value(previous.get(), 1, ReadMode::PreserveNumbers)
                        .map_err(M::Error::custom)?;
                    validate_contract(&json!({ (&key): discarded }), "request")
                        .map_err(M::Error::custom)?;
                }
                fields.insert(key, value);
            }
            Ok(fields)
        }
    }

    let mut de = serde_json::Deserializer::from_str(raw);
    let fields = de.deserialize_map(Fields).map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(fields)
}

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
    let mode = match kind {
        "request" | "config" | "slicer" => ReadMode::PreserveNumbers,
        _ => ReadMode::Normal,
    };
    let v = read_value(raw, 0, mode).map_err(|e| {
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

#[derive(Clone, Copy, PartialEq)]
enum ReadMode {
    Normal,
    PreserveNumbers,
    RejectDuplicates,
}

pub(crate) fn read_metadata(raw: &str) -> serde_json::Result<Value> {
    read_value(raw, 0, ReadMode::RejectDuplicates)
}

fn read_value(raw: &str, depth: usize, mode: ReadMode) -> serde_json::Result<Value> {
    let raw = raw.trim_matches([' ', '\t', '\r', '\n']);
    let container = matches!(raw.as_bytes().first(), Some(b'{' | b'['));
    if !container {
        let value: Value = serde_json::from_str(raw)?;
        return Ok(match &value {
            Value::Number(n) if mode == ReadMode::PreserveNumbers && n.as_str() != raw => {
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
    let visitor = Container {
        depth: depth + 1,
        mode,
        lookahead: None,
    };
    let value = match deserializer.deserialize_any(visitor) {
        // A nested object starting with serde_json's RawValue key is valid JSON
        // but cannot be borrowed as RawValue. Retry with ordinary containers.
        Err(e) if depth == 0 && e.is_data() => {
            let last = Cell::new(0);
            let mut reader =
                serde_json::Deserializer::from_reader(Lookahead(raw.as_bytes(), &last));
            let value = reader
                .deserialize_any(Container {
                    lookahead: Some(&last),
                    ..visitor
                })
                .map_err(|_| e)?;
            reader.end()?;
            return Ok(value);
        }
        result => result?,
    };
    deserializer.end()?;
    Ok(value)
}

struct Lookahead<'a>(&'a [u8], &'a Cell<u8>);

impl io::Read for Lookahead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        if n > 0 {
            self.1.set(buf[n - 1]);
        }
        Ok(n)
    }
}

#[derive(Clone, Copy)]
struct Container<'a> {
    depth: usize,
    mode: ReadMode,
    lookahead: Option<&'a Cell<u8>>,
}

impl<'de> DeserializeSeed<'de> for Container<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        if self.lookahead.is_some() {
            return de.deserialize_option(self);
        }
        let raw = <&RawValue>::deserialize(de)?;
        read_value(raw.get(), self.depth, self.mode).map_err(D::Error::custom)
    }
}

impl<'de> Visitor<'de> for Container<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a JSON object or array")
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        // serde_json's option reader has peeked the first non-whitespace byte.
        // Keep its own recursion limit and never request raw containers here.
        if self
            .lookahead
            .is_some_and(|last| matches!(last.get(), b'{' | b'['))
        {
            return de.deserialize_any(self);
        }
        let raw = Box::<RawValue>::deserialize(de)?;
        read_value(raw.get(), self.depth, self.mode).map_err(D::Error::custom)
    }

    fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Value, M::Error> {
        let mut map = serde_json::Map::new();
        while let Some(key) = access.next_key::<String>()? {
            // Decode each occurrence independently, then replace it atomically.
            // This also validates strings in discarded duplicate properties.
            let value = access.next_value_seed(self)?;
            if map.insert(key, value).is_some() && self.mode == ReadMode::RejectDuplicates {
                return Err(M::Error::custom("Duplicate metadata field."));
            }
        }
        escape_number_object(&mut map);
        Ok(Value::Object(map))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut access: S) -> Result<Value, S::Error> {
        let mut values = Vec::new();
        while let Some(value) = access.next_element_seed(self)? {
            values.push(value);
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
    if matches!(kind, "targetDefinitions" | "targetRequests") {
        for (id, entry) in v.as_object().ok_or("Expected a targets object.")? {
            if id.trim().is_empty() {
                return Err("Expected a nonempty target ID.".into());
            }
            let result = if kind == "targetDefinitions" {
                validate_selectors(entry)
            } else {
                validate_contract(entry, "targetInteraction").and_then(|_| {
                    for reference in crate::list(&entry["highlightOutputs"]) {
                        validate_output_reference(reference, "highlightOutputs")?;
                    }
                    Ok(())
                })
            };
            result.map_err(|e| format!("Target '{id}': {e}"))?;
        }
        return Ok(());
    }
    if kind == "queryBindings" {
        for (id, binding) in v.as_object().ok_or("Expected a bindings object.")? {
            if id.trim().is_empty() {
                return Err("Expected a nonempty query binding ID.".into());
            }
            validate_query_binding(binding).map_err(|e| format!("Binding '{id}': {e}"))?;
        }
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
            "explain:bool filters:[]predicate highlights:[]predicate highlightOutputs:[]outputRef highlightMode:str baselineCached:bool orderBy:[]sort startAt:cursor parameters:map config:config targets:targetRequests"
        }
        "targetInteraction" => {
            "filters:[]predicate highlights:[]predicate highlightOutputs:[]outputRef"
        }
        "outputRef" => "name:str ordinal:int",
        "selectedOutput" => "name:str ordinal:int missing:json",
        "queryBinding" => {
            "componentIds:[]str groupingKeys:[]outputRef highlightOutputs:[]selectedOutput"
        }
        "expectedOutput" => {
            "name:str table:str ordinal:int role:str isGroupingKey:bool dataType:str lineage:lineage"
        }
        "lineage" => "kind:str source:source dependencies:[]source",
        "source" => "kind:str table:str name:str",
        "slicer" => {
            "field:field key:field filters:[]predicate includeSelf:bool nonEmptyMeasure:measure search:str includeBlank:bool pageSize:int after:cursor"
        }
        "config" => {
            "parameters:bindings bindings:queryBindings expectedOutputs:[]expectedOutput targets:targetDefinitions"
        }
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
        "measure" => "table:str name:str dataType:str",
        "relationship" => {
            "fromTable:str fromColumn:str toTable:str toColumn:str fromCardinality:str toCardinality:str crossFilterBehavior:str isActive:bool"
        }
        "map" | "bindings" => "",
        _ => return Err(format!("Unknown contract {kind}.")),
    };
    for (k, item) in v
        .as_object()
        .filter(|_| raw_number(v).is_none())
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
        if kind == "targetInteraction"
            && item
                .as_array()
                .is_some_and(|a| a.iter().any(Value::is_null))
        {
            return Err(format!("Expected non-null entries in {k}."));
        }
        if !item.is_null()
            || kind == "targetInteraction"
            || matches!(
                ty,
                "bool"
                    | "int"
                    | "queryBindings"
                    | "[]expectedOutput"
                    | "targetDefinitions"
                    | "targetRequests"
            )
        {
            validate_contract(item, ty)?;
        }
    }
    Ok(())
}

fn validate_selectors(entry: &Value) -> Result<(), String> {
    let selectors = entry
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("Expected a nonempty selector array.")?;
    for selector in selectors {
        if selector.as_object().is_none_or(|o| o.len() != 1) {
            return Err("Specify exactly one of tableVar or discriminators.".into());
        }
        if selector["tableVar"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        {
            continue;
        }
        let columns = selector["discriminators"]
            .as_object()
            .filter(|o| !o.is_empty())
            .ok_or("Expected a tableVar name or a nonempty discriminators object.")?;
        let mut names = std::collections::HashSet::new();
        for (name, value) in columns {
            if name.trim().is_empty() || !names.insert(crate::key(name)) {
                return Err("Expected distinct nonempty discriminator names.".into());
            }
            if value.is_array() || value.is_object() && raw_number(value).is_none() {
                return Err(format!(
                    "Expected a scalar literal for discriminator '{name}'."
                ));
            }
        }
    }
    Ok(())
}

fn validate_output_reference(reference: &Value, field: &str) -> Result<(), String> {
    if reference.get("name").is_none() && reference.get("ordinal").is_none()
        || reference
            .get("name")
            .is_some_and(|n| !n.as_str().is_some_and(|s| !s.trim().is_empty() && s != "*"))
        || reference.get("ordinal").is_some_and(|n| !n.is_u64())
    {
        return Err(format!(
            "Expected an explicit name or zero-based ordinal in {field}."
        ));
    }
    Ok(())
}

fn validate_query_binding(binding: &Value) -> Result<(), String> {
    validate_contract(binding, "queryBinding")?;
    if let Some(ids) = binding.get("componentIds") {
        let mut seen = std::collections::HashSet::new();
        for id in ids.as_array().ok_or("Expected a componentIds array.")? {
            if !id.as_str().is_some_and(|s| !s.trim().is_empty()) || !seen.insert(id) {
                return Err("Expected distinct nonempty component IDs.".into());
            }
        }
    }
    for field in ["groupingKeys", "highlightOutputs"] {
        let refs = binding[field]
            .as_array()
            .ok_or_else(|| format!("Expected a {field} array."))?;
        if field == "highlightOutputs" && refs.is_empty() {
            return Err("Expected nonempty highlightOutputs.".into());
        }
        for reference in refs {
            validate_output_reference(reference, field)?;
            if !reference["missing"].is_null() && reference["missing"] != 0 {
                return Err("Expected missing to be null or 0.".into());
            }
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
            let marker = format!(
                r#"{}{{"$serde_json::private::RawValue":0}}{}"#,
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            );
            assert_eq!(
                expected.is_ok(),
                read_json(&marker, "json").is_ok(),
                "{depth}"
            );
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
            let nested = format!(r#"[{{"$serde_json::private::RawValue":0}},{raw}]"#);
            assert!(read_json(&nested, "json").is_err(), "{nested}");
        }
    }
}
