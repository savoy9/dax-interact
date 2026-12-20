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

pub fn read_json(raw: &str, kind: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| {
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
