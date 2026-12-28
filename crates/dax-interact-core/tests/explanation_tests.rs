mod common;

use common::*;
use serde_json::{Value, json};

fn explain(dax: &str, request: &Value, expected_status: &str, schema: Option<&Value>) -> Value {
    let default_schema;
    let s = match schema {
        Some(v) => v,
        None => {
            default_schema = schema_value();
            &default_schema
        }
    };
    let config = request.get("config").filter(|v| !v.is_null());
    let prepared = run_prepare(dax, config, Some(s));
    let handle = prepared["handle"].as_i64().expect("handle") as i32;

    let mut input = request.clone();
    if let Some(obj) = input.as_object_mut() {
        obj.remove("config");
    }
    let plain = run_rewrite_prepared(handle, &input);
    let mut with_explain = input.clone();
    with_explain["explain"] = json!(true);
    let traced = run_rewrite_prepared(handle, &with_explain);

    assert!(plain.get("explanation").is_none());
    assert!(
        run_rewrite_prepared(handle, &input)
            .get("explanation")
            .is_none()
    );
    assert_eq!(expected_status, traced["status"]);
    assert_eq!(plain["status"], traced["status"]);
    assert_eq!(plain["dax"], traced["dax"]);
    assert_eq!(plain["highlightDax"], traced["highlightDax"]);
    assert_eq!(plain["stateHash"], traced["stateHash"]);
    assert_eq!(plain["appliedStrategy"], traced["appliedStrategy"]);
    assert_eq!(plain["diagnostics"], traced["diagnostics"]);
    assert!(run_release(handle));

    traced["explanation"].clone()
}

#[test]
fn explanation_locates_anchor_reset_and_aggregation_in_original_template() {
    let dax = concat!(
        "DEFINE VAR AnchorDate = CALCULATE(MAX('Trend Date'[Month Start]), REMOVEFILTERS('Trend Date'))\n",
        r#"EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR], "At", AnchorDate)"#
    );
    let date = json!({
        "kind": "set",
        "column": { "table": "Trend Date", "column": "Month Start" },
        "values": ["2025-01-01"]
    });
    let explanation = explain(dax, &json!({ "filters": [date] }), "ok", None);
    let decisions = explanation["decisions"].as_array().unwrap();

    let resets: Vec<_> = decisions
        .iter()
        .filter(|d| d["code"] == "DAXR3010_FILTER_RESET")
        .collect();
    assert_eq!(1, resets.len());
    let reset = resets[0];
    assert_eq!("scalarVariable", reset["role"]);
    assert_eq!(
        "REMOVEFILTERS('Trend Date')",
        span_slice(dax, &reset["span"])
    );

    let placements: Vec<_> = decisions
        .iter()
        .filter(|d| d["code"] == "filter.evaluation")
        .collect();
    assert_eq!(2, placements.len());
    let scalar = placements
        .iter()
        .find(|d| d["role"] == "scalarVariable")
        .expect("scalarVariable placement");
    let agg = placements
        .iter()
        .find(|d| d["role"] == "aggregation")
        .expect("aggregation placement");
    assert!(span_slice(dax, &scalar["span"]).starts_with("CALCULATE(MAX("));
    assert!(span_slice(dax, &agg["span"]).starts_with("SUMMARIZECOLUMNS("));
    assert!(
        explanation["summary"]
            .as_str()
            .unwrap()
            .contains("may clear")
    );
}

#[test]
fn explicit_binding_and_paired_highlights_are_shareable_without_identifiers_or_values() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('SentinelTable'[SentinelField], @SentinelSlot, "SentinelAlias", [SentinelMeasure])"#;
    let model = json!({
        "tables": [{ "name": "SentinelTable" }],
        "columns": [{ "table": "SentinelTable", "name": "SentinelField" }],
        "relationships": [],
        "measures": [{ "table": "SentinelTable", "name": "SentinelMeasure" }]
    });
    let predicate = json!({
        "kind": "set",
        "column": { "table": "SentinelTable", "column": "SentinelField" },
        "values": ["SentinelLiteral"]
    });
    let config = json!({ "parameters": { "SentinelSlot": { "kind": "filterSlot" } } });
    let explanation = explain(
        dax,
        &json!({
            "filters": [predicate],
            "highlightOutputs": [{"name":"SentinelAlias"}], "highlights": [predicate],
            "config": config
        }),
        "ok",
        Some(&model),
    );
    let decisions = explanation["decisions"].as_array().unwrap();
    let bindings: Vec<_> = decisions
        .iter()
        .filter(|d| d["code"] == "binding.filter")
        .collect();
    assert_eq!(1, bindings.len());
    assert_eq!("filterSlot", bindings[0]["role"]);
    assert_eq!("@SentinelSlot", span_slice(dax, &bindings[0]["span"]));
    assert!(!decisions.iter().any(|d| {
        d["code"]
            .as_str()
            .unwrap_or_default()
            .starts_with("filter.")
    }));
    assert!(
        decisions
            .iter()
            .any(|d| d["code"] == "highlight.paired" && d["highlightMode"] == "singleQuery")
    );
    assert!(
        decisions
            .iter()
            .any(|d| d["code"] == "highlight.projection")
    );

    let shared = explanation.to_string();
    assert!(!shared.to_lowercase().contains("sentinel"));
    assert!(!shared.contains("SUMMARIZECOLUMNS"));
}

#[test]
fn explanation_identifies_fallback_and_separates_outputs() {
    let explanation = explain(
        r#"EVALUATE ADDCOLUMNS(CALCULATETABLE('Invoices'), "Sales", COUNTROWS('Invoices'), "__hl_Sales", 1)"#,
        &json!({ "filters": account_filters(), "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters() }),
        "degraded",
        None,
    );
    let decisions = explanation["decisions"].as_array().unwrap();
    assert!(decisions.iter().any(|d| {
        d["code"] == "DAXR3012_HIGHLIGHT_FALLBACK" && d["highlightMode"] == "dualQuery"
    }));
    let outputs: Vec<&str> = decisions
        .iter()
        .filter(|d| d["code"] == "filter.reachable")
        .map(|d| d["output"].as_str().unwrap())
        .collect();
    assert_eq!(vec!["dax", "highlightDax"], outputs);
}

#[test]
fn explanation_gives_actionable_remedy_only_when_ambiguity_refuses_placement() {
    let union = "UNION('Invoices', 'Invoices')";
    let refused = explain(
        &format!("EVALUATE {union}"),
        &account_request(),
        "refused",
        None,
    );
    let decisions = refused["decisions"].as_array().unwrap();
    let amb: Vec<_> = decisions
        .iter()
        .filter(|d| d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET")
        .collect();
    assert_eq!(1, amb.len());
    assert_eq!(
        json!({ "line": 1, "col": 10, "length": union.len() }),
        amb[0]["span"]
    );
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("filter-target")
    );

    let resolved = explain(
        &format!("EVALUATE\n-- @dax-interact: filter-target\n{union}"),
        &account_request(),
        "ok",
        None,
    );
    let resolved_decisions = resolved["decisions"].as_array().unwrap();
    assert_eq!(1, resolved_decisions.len());
    assert_eq!("filter.hint", resolved_decisions[0]["code"]);
}
