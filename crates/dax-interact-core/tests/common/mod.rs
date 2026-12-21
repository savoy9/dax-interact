#![allow(dead_code)]

use dax_core::{NodeId, NodeKind, ParseArena, ParseOptions, SourceKind};
use dax_interact_core::{
    analyze_query, build_schema_from_info_views, prepare_query, release_query, rewrite,
    rewrite_prepared, suggest_bindings,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn parse_query(dax: &str) -> ParseArena {
    dax_core::parse(
        dax,
        ParseOptions {
            source_kind: SourceKind::Query,
            ..Default::default()
        },
    )
}

pub const KPI: &str = r#"EVALUATE ROW("Sales", [Net sales EUR])"#;
pub const PARAM: &str = r#"EVALUATE
VAR SelectedTypes = TREATAS(@Types, 'Account'[Account Type])
RETURN SUMMARIZECOLUMNS('Trend Date'[Year Month], SelectedTypes, "Sales", [Net sales EUR])"#;

pub fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read fixture {}: {e}", path.display()))
        .replace("\r\n", "\n")
}

pub fn schema_json() -> String {
    fixture("schema.json")
}

pub fn schema_value() -> Value {
    serde_json::from_str(&schema_json()).expect("valid schema.json")
}

pub fn account_request() -> Value {
    serde_json::from_str(&fixture("request.json")).expect("valid request.json")
}

pub fn account_filters() -> Value {
    account_request()["filters"].clone()
}

pub fn account_type_field() -> Value {
    json!({ "table": "Account", "column": "Account Type" })
}

pub fn month_field() -> Value {
    json!({ "table": "Trend Date", "column": "Year Month" })
}

pub fn billing_field() -> Value {
    json!({ "table": "Invoices", "column": "Billing Date" })
}

pub fn date_filter() -> Value {
    json!({
        "kind": "set",
        "column": month_field(),
        "values": ["2026-01"]
    })
}

pub fn date_model() -> Value {
    json!({
        "tables": [{ "name": "T" }],
        "columns": [
            { "table": "T", "name": "D", "dataType": "Date" },
            { "table": "T", "name": "K", "dataType": "String" },
            { "table": "T", "name": "X", "dataType": "Double" }
        ],
        "relationships": [],
        "measures": []
    })
}

pub fn since_january() -> Value {
    json!({
        "kind": "range",
        "column": { "table": "T", "column": "D", "dataType": "Date" },
        "lower": "2024-01-01"
    })
}

pub fn spaceparts_info_views() -> Value {
    let views: Value =
        serde_json::from_str(&fixture("spaceparts-live-infoview.json")).expect("valid infoview");
    let raw = build_schema_from_info_views(
        &views["tables"].to_string(),
        &views["columns"].to_string(),
        &views["relationships"].to_string(),
        &views["measures"].to_string(),
        false,
        None,
    );
    serde_json::from_str(&raw).expect("valid schema from info views")
}

pub fn parse_json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{raw}"))
}

pub fn run_rewrite(dax: &str, request: &Value, schema: Option<&Value>) -> Value {
    let req_s = request.to_string();
    let schema_s = schema.map(ToString::to_string);
    parse_json(&rewrite(dax, &req_s, schema_s.as_deref()))
}

pub fn run_analyze(dax: &str, config: Option<&Value>, schema: Option<&Value>) -> Value {
    let cfg_s = config.map(ToString::to_string);
    let schema_s = schema.map(ToString::to_string);
    parse_json(&analyze_query(dax, cfg_s.as_deref(), schema_s.as_deref()))
}

pub fn run_suggest(dax: &str, config: Option<&Value>, schema: Option<&Value>) -> Value {
    let cfg_s = config.map(ToString::to_string);
    let schema_s = schema.map(ToString::to_string);
    parse_json(&suggest_bindings(
        dax,
        cfg_s.as_deref(),
        schema_s.as_deref(),
    ))
}

pub fn run_prepare(dax: &str, config: Option<&Value>, schema: Option<&Value>) -> Value {
    let cfg_s = config.map(ToString::to_string);
    let schema_s = schema.map(ToString::to_string);
    parse_json(&prepare_query(
        Some(dax),
        cfg_s.as_deref(),
        schema_s.as_deref(),
    ))
}

pub fn run_rewrite_prepared(handle: i32, request: &Value) -> Value {
    parse_json(&rewrite_prepared(handle, &request.to_string()))
}

pub fn run_release(handle: i32) -> bool {
    release_query(handle)
}

pub fn success(dax: &str, request: &Value, schema: Option<&Value>) -> Value {
    let default_schema;
    let s = match schema {
        Some(v) => v,
        None => {
            default_schema = schema_value();
            &default_schema
        }
    };
    let result = run_rewrite(dax, request, Some(s));
    assert_ne!(
        result["status"], "refused",
        "expected non-refused status, diagnostics:\n{}",
        result["diagnostics"]
    );
    let out = result["dax"]
        .as_str()
        .expect("result.dax should be present");
    let tree = parse_query(out);
    assert!(
        tree.diagnostics.is_empty(),
        "rewritten DAX has syntax errors: {:?}\n{out}",
        tree.diagnostics
    );
    if let Some(hl) = result["highlightDax"].as_str() {
        let hl_tree = parse_query(hl);
        assert!(
            hl_tree.diagnostics.is_empty(),
            "highlight DAX has syntax errors: {:?}\n{hl}",
            hl_tree.diagnostics
        );
    }
    result
}

pub fn diagnostics(v: &Value) -> &[Value] {
    v["diagnostics"].as_array().map_or(&[], Vec::as_slice)
}

pub fn has_diag(v: &Value, code: &str) -> bool {
    diagnostics(v).iter().any(|d| d["code"] == code)
}

pub fn has_diag_with_hint(v: &Value, code: &str, hint: &str) -> bool {
    diagnostics(v)
        .iter()
        .any(|d| d["code"] == code && d["fixHint"] == hint)
}

pub fn span_slice<'a>(source: &'a str, span: &Value) -> &'a str {
    let line = span["line"].as_u64().expect("line") as usize;
    let col = span["col"].as_u64().expect("col") as usize;
    let len = span["length"].as_u64().expect("length") as usize;
    assert!(line >= 1 && col >= 1, "1-based line/col expected: {span}");

    // Find byte start of 1-based `line`, matching dax_core::LineIndex (\r\n, \n, or bare \r).
    let mut line_start = 0usize;
    let mut cur_line = 1usize;
    let bytes = source.as_bytes();
    while cur_line < line {
        let mut i = line_start;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
            i += 1;
        }
        assert!(i < bytes.len(), "line {line} out of bounds in source");
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            line_start = i + 2;
        } else {
            line_start = i + 1;
        }
        cur_line += 1;
    }

    // Advance (col - 1) UTF-16 code units from line_start.
    let mut start = line_start;
    let mut utf16 = 0usize;
    for (idx, ch) in source[line_start..].char_indices() {
        if utf16 == col - 1 {
            start = line_start + idx;
            break;
        }
        assert!(
            ch != '\n' && ch != '\r',
            "col {col} exceeded line {line} boundary"
        );
        utf16 += ch.len_utf16();
        assert!(utf16 < col, "col {col} landed inside a surrogate pair");
        start = line_start + idx + ch.len_utf8();
    }
    assert_eq!(utf16, col - 1, "col {col} out of bounds on line {line}");

    // Advance `len` UTF-16 code units across the full source (including multiline spans).
    let mut end = start;
    let mut taken = 0usize;
    for (idx, ch) in source[start..].char_indices() {
        if taken == len {
            end = start + idx;
            break;
        }
        taken += ch.len_utf16();
        assert!(taken <= len, "length {len} landed inside a surrogate pair");
        end = start + idx + ch.len_utf8();
    }
    assert_eq!(taken, len, "length {len} exceeded source length");
    &source[start..end]
}

pub fn parse_query_ok(dax: &str) -> ParseArena {
    let tree = parse_query(dax);
    assert!(
        tree.diagnostics.is_empty(),
        "DAX parse failed: {:?}\n{dax}",
        tree.diagnostics
    );
    tree
}

pub fn query_var_initializers(tree: &ParseArena, dax: &str) -> HashMap<String, NodeId> {
    let mut map = HashMap::new();
    let root = tree.root().unwrap();
    for node in tree.descendant_nodes(root, false) {
        if matches!(
            tree.nodes[node.index()].kind,
            NodeKind::QueryVariableDefinition | NodeKind::VariableDeclaration
        ) {
            let mut name = None;
            let mut init = None;
            for child in tree.children(node) {
                if let Some(tok) = child.token() {
                    if name.is_none() && tree.tokens[tok.index()].kind.is_identifier() {
                        name = Some(tree.tokens[tok.index()].span.text(dax).to_owned());
                    }
                } else if let Some(n) = child.node() {
                    init = Some(n);
                }
            }
            if let (Some(n), Some(i)) = (name, init) {
                map.insert(n, i);
            }
        }
    }
    map
}
