mod common;

use common::*;
use dax_interact_core::rewrite;
use serde_json::{Value, json};

fn items_schema() -> Value {
    json!({
        "tables": [{ "name": "Item" }],
        "columns": [
            { "table": "Item", "name": "Color", "dataType": "string" },
            { "table": "Item", "name": "Cost", "dataType": "double" },
            { "table": "Item", "name": "Day", "dataType": "date" }
        ],
        "relationships": [],
        "measures": []
    })
}

#[test]
fn reviewed_bindings_match_hand_authored_strings_numbers_and_dates() {
    let dax = concat!(
        "EVALUATE CALCULATETABLE(\n",
        "    FILTER('Item', 'Item'[Cost] >= @MinCost && @Until > 'Item'[Day]),\n",
        "    TREATAS(@Colors, 'Item'[Color]))"
    );
    let items = items_schema();
    let review = run_suggest(dax, None, Some(&items));
    assert!(diagnostics(&review).is_empty());
    let suggestions = review["suggestions"].as_array().unwrap();
    let names: Vec<&str> = suggestions
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(vec!["MinCost", "Until", "Colors"], names);
    for s in suggestions {
        assert_eq!("schemaConfirmed", s["evidence"]);
        assert!(!s["reason"].as_str().unwrap_or_default().trim().is_empty());
        assert!(s["binding"].get("default").is_none());
        assert!(s["binding"].get("onEmpty").is_none());
    }

    let manual = json!({
        "parameters": {
            "Colors": { "kind": "filterValues", "column": { "table": "Item", "column": "Color", "dataType": "string" } },
            "MinCost": { "kind": "scalar", "column": { "table": "Item", "column": "Cost", "dataType": "double" } },
            "Until": { "kind": "scalar", "column": { "table": "Item", "column": "Day", "dataType": "date" } }
        }
    });
    let request = json!({
        "parameters": {
            "Colors": ["red", "blue"],
            "MinCost": 12.5,
            "Until": "2025-02-03"
        }
    });
    assert_eq!(
        "refused",
        run_rewrite(dax, &request, Some(&items))["status"]
    );

    let mut approved_params = serde_json::Map::new();
    for s in suggestions {
        approved_params.insert(s["name"].as_str().unwrap().to_owned(), s["binding"].clone());
    }
    let approved = json!({ "parameters": approved_params });
    assert_eq!(manual, approved);

    let mut req_approved = request.clone();
    req_approved["config"] = approved;
    let mut req_manual = request;
    req_manual["config"] = manual;
    let actual = success(dax, &req_approved, Some(&items));
    let expected = success(dax, &req_manual, Some(&items));
    assert_eq!(expected["dax"], actual["dax"]);
    let out = actual["dax"].as_str().unwrap();
    assert!(out.contains(r#"dt"2025-02-03T00:00:00""#));
    assert!(out.contains(">= 12.5"));
    assert!(out.contains(r#""blue""#));
}

#[test]
fn repeated_references_use_original_spans_and_decoded_model_names() {
    let dax = concat!(
        "-- @ghost\n",
        "EVALUATE FILTER('O''Brien', 'O''Brien'[A]]B] = @Choice ||\n",
        r#"    /* @other */ @choice == 'o''brien'[a]]b] || 'O''Brien'[A]]B] = "@text")"#
    );
    let schema = json!({
        "tables": [{ "name": "O'Brien" }],
        "columns": [{ "table": "O'Brien", "name": "A]B", "dataType": "string" }],
        "relationships": [],
        "measures": []
    });
    let review = run_suggest(dax, None, Some(&schema));
    assert!(diagnostics(&review).is_empty());
    let suggestions = review["suggestions"].as_array().unwrap();
    assert_eq!(1, suggestions.len());
    let proposal = &suggestions[0];
    assert_eq!("Choice", proposal["name"]);
    assert_eq!(
        json!({
            "kind": "scalar",
            "column": { "table": "O'Brien", "column": "A]B", "dataType": "string" }
        }),
        proposal["binding"]
    );
    let spans: Vec<&str> = proposal["spans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| span_slice(dax, s))
        .collect();
    assert_eq!(vec!["@Choice", "@choice"], spans);
}

#[test]
fn any_disagreement_blocks_the_whole_name_but_not_other_bindings() {
    let items = items_schema();
    for second in [
        "TREATAS(@p, 'Item'[Cost])",
        "FILTER('Item', 'Item'[Color] = @p)",
        r#"ROW("Label", @p)"#,
    ] {
        let dax = format!(
            "EVALUATE CALCULATETABLE(FILTER('Item', 'Item'[Cost] < @Max), TREATAS(@P, 'Item'[Color]), {second})"
        );
        let review = run_suggest(&dax, None, Some(&items));
        let suggestions = review["suggestions"].as_array().unwrap();
        assert_eq!(1, suggestions.len(), "{second}");
        assert_eq!("Max", suggestions[0]["name"]);
        let conflict_spans: Vec<&str> = diagnostics(&review)
            .iter()
            .filter(|d| d["code"] == "DAXR2023_BINDING_CONFLICT")
            .map(|d| span_slice(&dax, &d["span"]))
            .collect();
        assert_eq!(vec!["@P", "@p"], conflict_spans, "{second}");
    }
}

#[test]
fn authored_configuration_wins_and_conflicts_are_reported() {
    let dax = "EVALUATE FILTER('Item', 'Item'[Cost] > @Min)";
    let items = items_schema();
    let config = json!({
        "parameters": {
            "min": {
                "kind": "scalar",
                "column": { "table": "Item", "column": "Cost" },
                "default": 0,
                "onEmpty": "useDefault"
            }
        }
    });
    let review = run_suggest(dax, Some(&config), Some(&items));
    assert!(review["suggestions"].as_array().unwrap().is_empty());
    assert!(diagnostics(&review).is_empty());

    for wrong in [
        json!({ "kind": "filterValues", "column": { "table": "Item", "column": "Cost" } }),
        json!({ "kind": "scalar", "column": { "table": "Item", "column": "Day" } }),
        json!({ "kind": "scalar", "column": { "table": "Item", "column": "Cost", "dataType": "date" } }),
    ] {
        let bad_cfg = json!({ "parameters": { "min": wrong } });
        let conflict = run_suggest(dax, Some(&bad_cfg), Some(&items));
        assert!(conflict["suggestions"].as_array().unwrap().is_empty());
        assert!(has_diag(&conflict, "DAXR2023_BINDING_CONFLICT"));
    }
}

#[test]
fn unsupported_use_does_not_hide_authored_type_conflict() {
    let items = items_schema();
    for condition in [
        "'Item'[Cost] > @Min && NOT ISBLANK(@Min)",
        "'Item'[Cost] > (@Min)",
    ] {
        let dax = format!("EVALUATE FILTER('Item', {condition})");
        let bad_cfg = json!({
            "parameters": {
                "Min": { "kind": "scalar", "column": { "table": "Item", "column": "Cost", "dataType": "date" } }
            }
        });
        let review = run_suggest(&dax, Some(&bad_cfg), Some(&items));
        assert!(review["suggestions"].as_array().unwrap().is_empty());
        assert!(has_diag(&review, "DAXR2023_BINDING_CONFLICT"));

        let good_cfg = json!({
            "parameters": {
                "Min": { "kind": "scalar", "column": { "table": "Item", "column": "Cost", "dataType": "double" } }
            }
        });
        let compatible = run_suggest(&dax, Some(&good_cfg), Some(&items));
        assert!(compatible["suggestions"].as_array().unwrap().is_empty());
        assert!(diagnostics(&compatible).is_empty());
    }
}

#[test]
fn authored_timestamp_alias_matches_schema() {
    let mut schema = items_schema();
    schema["columns"] = json!([{ "table": "Item", "name": "Stamp", "dataType": "Date/Time" }]);
    for (kind, dax) in [
        ("scalar", "EVALUATE FILTER('Item', 'Item'[Stamp] > @When)"),
        ("filterValues", "EVALUATE TREATAS(@When, 'Item'[Stamp])"),
    ] {
        let config = json!({
            "parameters": {
                "When": { "kind": kind, "column": { "table": "Item", "column": "Stamp", "dataType": "datetime" } }
            }
        });
        let review = run_suggest(dax, Some(&config), Some(&schema));
        assert!(review["suggestions"].as_array().unwrap().is_empty());
        assert!(diagnostics(&review).is_empty());
    }
}

#[test]
fn authored_type_matches_schema_within_literal_family() {
    let dax = "EVALUATE FILTER('Item', 'Item'[X] > @P)";
    for (hint, model_type) in [
        ("number", "double"),
        ("number", "int64"),
        ("number", "decimal"),
        ("number", "currency"),
        ("Int64", "Double"),
        ("date", "datetime"),
        ("datetime", "date"),
    ] {
        let mut schema = items_schema();
        schema["columns"] = json!([{ "table": "Item", "name": "X", "dataType": model_type }]);
        let config = json!({
            "parameters": {
                "P": { "kind": "scalar", "column": { "table": "Item", "column": "X", "dataType": hint } }
            }
        });
        let review = run_suggest(dax, Some(&config), Some(&schema));
        assert!(review["suggestions"].as_array().unwrap().is_empty());
        assert!(diagnostics(&review).is_empty());
    }
}

#[test]
fn authored_type_conflicts_across_literal_families() {
    let dax = "EVALUATE TREATAS(@P, 'Item'[X])";
    for (hint, model_type) in [
        ("date", "double"),
        ("string", "int64"),
        ("boolean", "number"),
    ] {
        let mut schema = items_schema();
        schema["columns"] = json!([{ "table": "Item", "name": "X", "dataType": model_type }]);
        let config = json!({
            "parameters": {
                "P": { "kind": "filterValues", "column": { "table": "Item", "column": "X", "dataType": hint } }
            }
        });
        let review = run_suggest(dax, Some(&config), Some(&schema));
        assert!(review["suggestions"].as_array().unwrap().is_empty());
        let diags = diagnostics(&review);
        assert_eq!(1, diags.len());
        assert_eq!("DAXR2023_BINDING_CONFLICT", diags[0]["code"]);
        assert_eq!("error", diags[0]["severity"]);
    }
}

#[test]
fn authored_tuple_checks_each_column_without_proposing_a_binding() {
    let dax = "EVALUATE TREATAS(@Pairs, 'Item'[Cost], 'Item'[Day])";
    let items = items_schema();
    let ok_cfg = json!({
        "parameters": {
            "Pairs": {
                "kind": "filterValues",
                "columns": [
                    { "table": "Item", "column": "Cost", "dataType": "number" },
                    { "table": "Item", "column": "Day", "dataType": "datetime" }
                ]
            }
        }
    });
    let review = run_suggest(dax, Some(&ok_cfg), Some(&items));
    assert!(review["suggestions"].as_array().unwrap().is_empty());
    assert!(diagnostics(&review).is_empty());

    let bad_cfg = json!({
        "parameters": {
            "Pairs": {
                "kind": "filterValues",
                "columns": [
                    { "table": "Item", "column": "Cost", "dataType": "number" },
                    { "table": "Item", "column": "Day", "dataType": "number" }
                ]
            }
        }
    });
    let conflict = run_suggest(dax, Some(&bad_cfg), Some(&items));
    assert!(conflict["suggestions"].as_array().unwrap().is_empty());
    let diags = diagnostics(&conflict);
    assert_eq!(1, diags.len());
    assert_eq!("DAXR2023_BINDING_CONFLICT", diags[0]["code"]);
    assert!(
        diags[0]["message"]
            .as_str()
            .unwrap()
            .contains("'Item'[Day]")
    );
}

#[test]
fn absent_schema_or_unrecognized_type_leaves_only_syntax_evidence() {
    let dax = "EVALUATE TREATAS(@Colors, 'Item'[Color])";
    let mut untyped = items_schema();
    untyped["columns"] = json!([{ "table": "Item", "name": "Color" }]);
    let mut unknown = items_schema();
    unknown["columns"] = json!([{ "table": "Item", "name": "Color", "dataType": "unknown" }]);

    for schema in [None, Some(&untyped), Some(&unknown)] {
        let review = run_suggest(dax, None, schema);
        let suggestions = review["suggestions"].as_array().unwrap();
        assert_eq!(1, suggestions.len());
        assert_eq!("syntaxOnly", suggestions[0]["evidence"]);
        assert_eq!(
            json!({
                "kind": "filterValues",
                "column": { "table": "Item", "column": "Color" }
            }),
            suggestions[0]["binding"]
        );
    }
}

#[test]
fn missing_lineage_and_unsupported_positions_are_not_proposed() {
    let items = items_schema();
    for dax in [
        "EVALUATE TREATAS(@P, 'Item'[Missing])",
        "EVALUATE TREATAS(@P, 'Item'[Cost], 'Item'[Day])",
        "EVALUATE TREATAS({@P}, 'Item'[Cost])",
        "EVALUATE FILTER('Item', [Cost] < @P)",
        "EVALUATE FILTER('Item', 'Item'[Cost] + 1 = @P)",
        "EVALUATE FILTER('Item', 'Item'[Cost] > @P + 1)",
        "DEFINE COLUMN 'Item'[Cost] = 1 EVALUATE FILTER('Item', 'Item'[Cost] = @P)",
        "DEFINE MEASURE 'Item'[Other] = @P EVALUATE TREATAS(@P, 'Item'[Cost])",
    ] {
        let review = run_suggest(dax, None, Some(&items));
        assert!(
            review["suggestions"].as_array().unwrap().is_empty(),
            "{dax}"
        );
        assert!(
            diagnostics(&review).iter().any(|d| {
                d["code"] == "DAXR2023_BINDING_CONFLICT"
                    || d["code"] == "DAXR2024_BINDING_UNRESOLVED"
            }),
            "{dax}: {}",
            review["diagnostics"]
        );
    }
}

#[test]
fn ambiguous_metadata_cannot_confirm_a_column() {
    let dax = "EVALUATE FILTER('Item', 'Item'[Cost] < @Limit)";
    let mut with_measure = items_schema();
    with_measure["measures"] = json!([{ "table": "Item", "name": "Cost" }]);
    let mut with_dup = items_schema();
    with_dup["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "table": "item", "name": "cost", "dataType": "string" }));

    for schema in [&with_measure, &with_dup] {
        let review = run_suggest(dax, None, Some(schema));
        assert!(review["suggestions"].as_array().unwrap().is_empty());
        assert!(has_diag(&review, "DAXR2024_BINDING_UNRESOLVED"));
    }
}

#[test]
fn define_table_shadows_model_table_quoted_and_unquoted() {
    let mut schema = items_schema();
    schema["tables"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "name": "O'Brien" }));
    schema["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "table": "O'Brien", "name": "Cost", "dataType": "double" }));

    for dax in [
        "DEFINE TABLE Item = DATATABLE(\"Cost\", DOUBLE, {{1}}) EVALUATE FILTER(Item, 'Item'[Cost] > @Limit)",
        "DEFINE TABLE 'Item' = DATATABLE(\"Cost\", DOUBLE, {{1}}) EVALUATE FILTER('Item', 'Item'[Cost] > @Limit)",
        "DEFINE TABLE 'O''Brien' = DATATABLE(\"Cost\", DOUBLE, {{1}}) EVALUATE FILTER('O''Brien', 'O''Brien'[Cost] > @Limit)",
    ] {
        let review = run_suggest(dax, None, Some(&schema));
        assert!(
            review["suggestions"].as_array().unwrap().is_empty(),
            "expected DEFINE TABLE shadowing to suppress schema confirmation for:\n{dax}\ngot: {review}"
        );
        assert!(
            has_diag(&review, "DAXR2024_BINDING_UNRESOLVED"),
            "expected DAXR2024_BINDING_UNRESOLVED for:\n{dax}\ngot: {review}"
        );
    }
}

#[test]
fn source_spans_use_utf16_columns_and_lengths_across_emoji_crlf_and_multiline() {
    let items = items_schema();

    // 1. Supplementary-plane emoji (2 UTF-16 code units) shifts subsequent column offsets.
    let emoji_dax = "EVALUATE ROW(\"😀\", @N)";
    let emoji_review = run_suggest(emoji_dax, None, Some(&items));
    let emoji_diag = diagnostics(&emoji_review)
        .iter()
        .find(|d| d["code"] == "DAXR2024_BINDING_UNRESOLVED")
        .expect("unresolved binding diagnostic");
    let emoji_span = &emoji_diag["span"];
    assert_eq!(json!({ "line": 1, "col": 20, "length": 2 }), *emoji_span);
    assert_eq!("@N", span_slice(emoji_dax, emoji_span));

    // 2. CRLF line endings combined with supplementary-plane emoji on line 2.
    let crlf_dax = "EVALUATE\r\nROW(\"😀\", @N)";
    let crlf_review = run_suggest(crlf_dax, None, Some(&items));
    let crlf_diag = diagnostics(&crlf_review)
        .iter()
        .find(|d| d["code"] == "DAXR2024_BINDING_UNRESOLVED")
        .expect("unresolved binding diagnostic");
    let crlf_span = &crlf_diag["span"];
    assert_eq!(json!({ "line": 2, "col": 11, "length": 2 }), *crlf_span);
    assert_eq!("@N", span_slice(crlf_dax, crlf_span));

    // 3. Multiline expression span with CRLF and supplementary-plane emoji via explain trace.
    let multiline_dax =
        "EVALUATE\r\nSUMMARIZECOLUMNS(\r\n    'Item'[Color],\r\n    \"😀\", COUNTROWS('Item')\r\n)";
    let explained = parse_json(&rewrite(
        multiline_dax,
        &json!({
            "explain": true,
            "filters": [{ "kind": "set", "column": { "table": "Item", "column": "Color" }, "values": ["Red"] }]
        })
        .to_string(),
        Some(&items.to_string()),
    ));
    assert_eq!("ok", explained["status"], "{explained}");
    let inject_step = explained["explanation"]["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["role"] == "aggregation")
        .expect("aggregation decision");
    let expected_expr =
        "SUMMARIZECOLUMNS(\r\n    'Item'[Color],\r\n    \"😀\", COUNTROWS('Item')\r\n)";
    let expected_span = json!({
        "line": 2,
        "col": 1,
        "length": expected_expr.encode_utf16().count()
    });
    assert_eq!(expected_span, inject_step["span"]);
    assert_eq!(
        expected_expr,
        span_slice(multiline_dax, &inject_step["span"])
    );
}
