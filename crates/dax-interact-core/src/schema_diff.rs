use crate::{Plan, contracts, key, list, model::SCHEMA_KEYS};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn check_failed(analysis: &Value, strict: bool) -> bool {
    analysis["tier"] == "Incompatible"
        || strict
            && list(&analysis["diagnostics"])
                .iter()
                .any(|d| d["severity"] == "warning")
}

fn support(analysis: &Value) -> u8 {
    match analysis["tier"].as_str() {
        Some("Canonical") => 3,
        Some("Hybrid") => 2,
        Some("Parameterized") => 1,
        Some("Incompatible") => 0,
        _ => unreachable!("unexpected analyzer tier"),
    }
}

fn object_changes(old: &Value, new: &Value) -> Result<Vec<Value>, String> {
    let mut changes = Vec::new();
    let settings = |schema: &Value| json!({"caseSensitive": schema["caseSensitive"] == true, "collation": schema["collation"]});
    let before = settings(old);
    let after = settings(new);
    if before != after {
        changes.push(json!({"kind":"model", "change":"modified", "old":before, "new":after}));
    }
    for &(collection, fields) in SCHEMA_KEYS {
        let mut pairs = BTreeMap::new();
        for (side, schema) in [old, new].into_iter().enumerate() {
            for row in list(&schema[collection]) {
                let id: Vec<_> = fields
                    .iter()
                    .map(|f| key(row[f].as_str().unwrap_or_default()))
                    .collect();
                let pair = pairs.entry(id).or_insert([None, None]);
                if pair[side].replace(row).is_some() {
                    return Err(format!("Duplicate object in {collection}: {row}"));
                }
            }
        }
        for [before, after] in pairs.into_values() {
            if before == after {
                continue;
            }
            let change = match (before, after) {
                (None, _) => "added",
                (_, None) => "removed",
                _ => "modified",
            };
            changes.push(json!({
                "kind": collection.trim_end_matches('s'), "change": change, "old": before, "new": after
            }));
        }
    }
    Ok(changes)
}

/// Compare the same authored queries under two snapshots, without executing DAX.
pub fn diff_schema(
    old: &str,
    new: &str,
    queries: Vec<(String, String)>,
    config: Option<&str>,
    strict: bool,
    json: bool,
) -> Result<(bool, String), String> {
    let old = contracts::read_json(old, "schema").map_err(|e| format!("Old schema: {e}"))?;
    let new = contracts::read_json(new, "schema").map_err(|e| format!("New schema: {e}"))?;
    let config = contracts::read_optional(config, "config")?;
    if queries.is_empty() {
        return Err("No .dax files found.".into());
    }
    let mut changes = Vec::new();
    let mut breaking = false;
    for (path, dax) in queries {
        let before = Plan::new(dax.clone(), &config, &old)
            .map_err(|e| format!("Old schema: {e}"))?
            .analysis;
        let after = Plan::new(dax, &config, &new)
            .map_err(|e| format!("New schema: {e}"))?
            .analysis;
        if before["tier"] == after["tier"] && before["diagnostics"] == after["diagnostics"] {
            continue;
        }
        let breaks = support(&after) < support(&before)
            || !check_failed(&before, strict) && check_failed(&after, strict);
        breaking |= breaks;
        let summary = |a: &Value| json!({"tier":a["tier"], "diagnostics":a["diagnostics"]});
        changes.push(
            json!({"path":path, "breaking":breaks, "old":summary(&before), "new":summary(&after)}),
        );
    }
    let objects = object_changes(&old, &new)?;
    let output = if json {
        json!({"objects":objects, "queries":changes, "breaking":breaking}).to_string()
    } else {
        text(&objects, &changes)
    };
    Ok((breaking, output))
}

fn text(objects: &[Value], queries: &[Value]) -> String {
    let mut lines = vec![format!("Model changes: {}", objects.len())];
    for object in objects {
        let details = match (&object["old"], &object["new"]) {
            (Value::Null, row) | (row, Value::Null) => row.to_string(),
            (old, new) => format!("{old} -> {new}"),
        };
        lines.push(format!(
            "  {} {}: {details}",
            object["change"].as_str().unwrap(),
            object["kind"].as_str().unwrap()
        ));
    }
    lines.push(format!("Changed queries: {}", queries.len()));
    for query in queries {
        let label = if query["breaking"] == true {
            "BREAK"
        } else {
            "CHANGE"
        };
        lines.push(format!(
            "  {label} {}: {} -> {}",
            query["path"].as_str().unwrap(),
            query["old"]["tier"].as_str().unwrap(),
            query["new"]["tier"].as_str().unwrap()
        ));
        for side in ["old", "new"] {
            for d in list(&query[side]["diagnostics"]) {
                lines.push(format!(
                    "    {side} {}:{} {} {}: {}",
                    d["span"]["line"],
                    d["span"]["col"],
                    d["severity"].as_str().unwrap(),
                    d["code"].as_str().unwrap(),
                    d["message"].as_str().unwrap()
                ));
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_case_sensitive_defaults_to_false() {
        let missing = json!({});
        let insensitive = json!({"caseSensitive": false});
        let sensitive = json!({"caseSensitive": true});

        let changes = object_changes(&missing, &insensitive).unwrap();
        assert!(changes.is_empty(), "unexpected changes: {changes:?}");
        for old in [&missing, &insensitive] {
            let changes = object_changes(old, &sensitive).unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0]["kind"], "model");
            assert_eq!(changes[0]["change"], "modified");
        }
    }
}
