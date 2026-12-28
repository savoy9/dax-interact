mod common;

use common::*;
use dax_core::NodeKind;
use dax_interact_core::{
    DEFAULT_MAX_PREPARED_QUERIES, PreparedQueryRegistry, build_schema_from_info_views,
    prepare_query, rewrite, suggest_bindings,
};
use serde_json::{Value, json};
use std::thread;

#[test]
fn invalid_define_targets_are_parse_errors() {
    for definition in [
        "MEASURE [Local] = 1",
        "COLUMN [Local] = 1",
        "TABLE [Local] = {1}",
        "FUNCTION [Local] = () => 1",
        "FUNCTION 'Local' = () => 1",
    ] {
        let query = format!("DEFINE {definition}\n{KPI}");
        let analysis = run_analyze(&query, None, None);
        assert_eq!(analysis["tier"], "Incompatible", "{query}: {analysis}");
        assert!(has_diag(&analysis, "DAXR1000_PARSE"));

        let result = run_rewrite(&query, &account_request(), None);
        assert_eq!(result["status"], "refused", "{query}: {result}");
        assert!(has_diag(&result, "DAXR1000_PARSE"));
        assert!(result.get("dax").is_none());
    }
    for definition in [
        "MEASURE 'Invoices'[Local] = 1",
        "COLUMN 'Invoices'[Local] = 1",
        "TABLE 'Local' = {1}",
        "FUNCTION Local.Fn = () => 1",
    ] {
        let query = format!("DEFINE {definition}\n{KPI}");
        let result = run_rewrite(&query, &account_request(), None);
        assert_eq!(result["status"], "degraded", "{query}: {result}");
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .starts_with(&format!("DEFINE {definition}\n"))
        );
    }
}

#[test]
fn define_var_dependencies_only_follow_completed_declarations() {
    let schema = schema_value();
    for query in [
        "DEFINE VAR x = x EVALUATE x",
        "DEFINE VAR x = y VAR y = x EVALUATE x",
        "DEFINE VAR x = y VAR y = VALUES('Account'[Key]) EVALUATE x",
    ] {
        let result = run_rewrite(query, &account_request(), Some(&schema));
        assert_eq!(result["status"], "refused", "{query}: {result}");
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn duplicate_define_vars_are_ambiguous_not_unknown_tables() {
    let query = "DEFINE VAR items = VALUES('Account'[Key])
        VAR items = VALUES('Invoices'[Billing Date]) EVALUATE items";
    let analysis = run_analyze(query, None, Some(&schema_value()));
    assert_eq!(analysis["tier"], "Incompatible");
    assert!(has_diag(&analysis, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    assert!(!has_diag(&analysis, "DAXR1002_UNKNOWN_REFERENCE"));
    assert_eq!(analysis["outputColumnsComplete"], false);
    assert_eq!(analysis["outputColumns"], json!([]));
}

#[test]
fn var_operands_keep_their_local_scope_under_filters() {
    for operand in [
        "1 + VAR n = [Net sales EUR] RETURN n",
        "- VAR n = [Net sales EUR] RETURN n",
        "+ VAR n = [Net sales EUR] RETURN n",
        "NOT VAR n = [Net sales EUR] RETURN ISBLANK(n)",
    ] {
        let row = format!(r#"ROW("V", {operand})"#);
        let result = success(&format!("EVALUATE {row}"), &account_request(), None);
        assert_eq!(
            result["dax"],
            format!(
                r#"EVALUATE CALCULATETABLE({row}, KEEPFILTERS(TREATAS({{ "Key Account" }}, 'Account'[Account Type])))"#
            )
        );
    }
}

#[test]
fn variation_groups_keep_the_suffix_and_filter_only_the_base_column() {
    let schema = date_model();
    let query = "EVALUATE SUMMARIZECOLUMNS('T'[D].[Date])";
    let result = success(query, &json!({"filters":[since_january()]}), Some(&schema));
    assert_eq!(
        result["dax"],
        r#"DEFINE
VAR __ix_f1 = FILTER(ALL('T'[D]), NOT(ISBLANK('T'[D])) && 'T'[D] >= dt"2024-01-01T00:00:00")
EVALUATE SUMMARIZECOLUMNS('T'[D].[Date], KEEPFILTERS(__ix_f1))"#
    );
    let analysis = run_analyze(query, None, Some(&schema));
    assert_eq!(analysis["outputColumnsComplete"], false);
    let sort = json!({"orderBy":[{"column":{"table":"T","column":"D"}}]});
    let refused = run_rewrite(query, &sort, Some(&schema));
    assert_eq!(refused["status"], "refused");
    assert!(has_diag(&refused, "DAXR2030_SORT"));
}

#[test]
fn variation_names_are_not_model_references() {
    let mut schema = date_model();
    schema["measures"] = json!([{"table":"T","name":"Date"}]);
    let query = r#"EVALUATE ROW("Latest", MAX('T'[D].[Date]))"#;
    let analysis = run_analyze(query, None, Some(&schema));
    assert_eq!(
        analysis["outputColumns"][0]["lineage"],
        json!({"kind":"derived","dependencies":[{"kind":"column","table":"T","name":"D"}]})
    );
    let missing = run_analyze("EVALUATE VALUES('T'[Missing].[Date])", None, Some(&schema));
    assert!(has_diag(&missing, "DAXR1002_UNKNOWN_REFERENCE"));
    let measure = run_analyze("EVALUATE VALUES('T'[Date].[Date])", None, Some(&schema));
    assert!(has_diag(&measure, "DAXR1002_UNKNOWN_REFERENCE"));
}

#[test]
fn sort_cannot_move_a_variation_into_an_unproven_topn_scope() {
    let mut schema = date_model();
    schema["measures"] = json!([{"table":"T","name":"Date"}]);
    let query = r#"EVALUATE SELECTCOLUMNS(TOPN(5, 'T', 'T'[K], ASC), "Day", 'T'[D].[Date])"#;
    let result = run_rewrite(query, &json!({"orderBy":[{"alias":"Day"}]}), Some(&schema));
    assert_eq!(result["status"], "refused");
    assert!(has_diag(&result, "DAXR2030_SORT"));
}

#[test]
fn unknown_references_only_suggest_a_unique_close_model_match() {
    let schema = json!({
        "tables": [{"name":"Item"}, {"name":"Other"}],
        "columns": [
            {"table":"Item","name":"Color"}, {"table":"Item","name":"Count"},
            {"table":"Item","name":"Court"}, {"table":"Other","name":"Color"}
        ],
        "measures": [{"table":"Item","name":"Revenue"}], "relationships":[]
    });
    let hint = |result: Value| {
        diagnostics(&result)
            .iter()
            .find(|d| d["code"] == "DAXR1002_UNKNOWN_REFERENCE")
            .unwrap()["fixHint"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for (dax, expected) in [
        (
            "EVALUATE VALUES('Item'[Colro])",
            "Did you mean 'Item'[Color]?",
        ),
        (
            "EVALUATE VALUES('Itm'[Color])",
            "Did you mean 'Item'[Color]?",
        ),
        ("EVALUATE 'Iteem'", "Did you mean 'Item'?"),
        ("EVALUATE ROW(\"N\", [Reveneu])", "Did you mean [Revenue]?"),
    ] {
        assert_eq!(hint(run_analyze(dax, None, Some(&schema))), expected);
    }
    for dax in [
        "EVALUATE VALUES('Item'[Coust])",
        "EVALUATE ROW(\"N\", [Colro])",
        "EVALUATE VALUES('Item'[Missing])",
        "EVALUATE VALUES('Other'[Cout])",
        "EVALUATE 'It'",
    ] {
        assert_eq!(
            hint(run_analyze(dax, None, Some(&schema))),
            "Correct the reference or refresh the schema.",
            "{dax}"
        );
    }
    let filter = |column: &str| {
        run_rewrite(
            "EVALUATE 'Item'",
            &json!({
                "filters":[{"kind":"set","column":{"table":"Item","column":column},"values":[1]}]
            }),
            Some(&schema),
        )
    };
    assert_eq!(hint(filter("Colour")), "Did you mean 'Item'[Color]?");
    assert!(!hint(filter("Coust")).contains("Did you mean"));
    assert!(!hint(filter("Reveneu")).contains("Did you mean"));
}

#[test]
fn single_column_binding_types_matching_predicates_without_schema() {
    for kind in ["filterValues", "filterTable", "filterSlot"] {
        let slot = if kind == "filterValues" {
            "TREATAS(@Dates, 'Invoices'[Billing Date])"
        } else {
            "@Dates"
        };
        let dax = format!(r#"EVALUATE CALCULATETABLE(ROW("N", 1), {slot})"#);
        let mut billing = billing_field();
        billing["dataType"] = json!("date");
        let binding = json!({ "kind": kind, "column": billing });
        let run = |input: Value| {
            run_rewrite(
                &dax,
                &json!({
                    "filters": [{ "kind": "set", "column": billing_field(), "values": [input] }],
                    "config": { "parameters": { "Dates": binding } }
                }),
                None,
            )
        };
        assert!(
            run(json!("2025-01-01"))["dax"]
                .as_str()
                .unwrap()
                .contains(r#"dt"2025-01-01T00:00:00""#)
        );
        assert_eq!("refused", run(json!("not-a-date"))["status"]);
    }
}

#[test]
fn deferred_json_strings_report_decoding_failures_as_json_errors() {
    let info = parse_json(&build_schema_from_info_views(
        r#"[{"\ud800":"x"}]"#,
        "[]",
        "[]",
        "[]",
        false,
        None,
    ));
    assert_eq!("refused", info["status"]);
    assert!(has_diag(&info, "DAXR1004_INVALID_REQUEST"));

    let rewritten = parse_json(&rewrite(
        r#"EVALUATE ROW("N", @N)"#,
        r#"{"parameters":{"N":{"kind":"\ud800"}},"config":{"parameters":{"N":{"kind":"scalar"}}}}"#,
        None,
    ));
    assert_eq!("refused", rewritten["status"]);
    assert!(has_diag(&rewritten, "DAXR1004_INVALID_REQUEST"));
}

#[test]
fn malformed_parameter_keys_are_json_errors() {
    let dax = r#"EVALUATE ROW("N", @N)"#;
    for raw_val in [r#"{"\ud800":1}"#, r#"{"\ud800":1,"kind":"set"}"#] {
        let cfg = format!(
            r#"{{"parameters":{{"N":{{"kind":"scalar","default":{raw_val},"onEmpty":"useDefault"}}}}}}"#
        );
        let prep = parse_json(&prepare_query(Some(dax), Some(&cfg), None));
        assert_eq!("refused", prep["status"]);
        assert!(has_diag(&prep, "DAXR1004_INVALID_REQUEST"));

        let req = format!(
            r#"{{"parameters":{{"N":{raw_val}}},"config":{{"parameters":{{"N":{{"kind":"scalar"}}}}}}}}"#
        );
        let rw = parse_json(&rewrite(dax, &req, None));
        assert_eq!("refused", rw["status"]);
        assert!(has_diag(&rw, "DAXR1004_INVALID_REQUEST"));
    }
}

#[test]
fn malformed_info_view_wrapper_keys_are_json_errors() {
    for raw in [r#"{"\ud800":1}"#, r#"{"table":{"\ud800":1}}"#] {
        let res = parse_json(&build_schema_from_info_views(
            raw, "[]", "[]", "[]", false, None,
        ));
        assert_eq!("refused", res["status"]);
        assert!(has_diag(&res, "DAXR1004_INVALID_REQUEST"));
    }
}

#[test]
fn date_hints_survive_info_view_and_syntax_only_fallback() {
    for dtype in [Some("Date/Time"), Some("unknown"), None] {
        let mut date = billing_field();
        date["dataType"] = json!("datetime");
        let mut schema = schema_value();
        for col in schema["columns"].as_array_mut().unwrap() {
            if col["table"] == date["table"] && col["name"] == date["column"] {
                col["dataType"] = match dtype {
                    Some(t) => json!(t),
                    None => Value::Null,
                };
            }
        }
        let res = success(
            KPI,
            &json!({ "filters": [{ "kind": "set", "column": date, "values": ["2026-01-01"] }] }),
            Some(&schema),
        );
        assert!(
            res["dax"]
                .as_str()
                .unwrap()
                .contains(r#"dt"2026-01-01T00:00:00""#)
        );

        let no_schema = run_rewrite(
            r#"EVALUATE ROW("D", @When)"#,
            &json!({
                "config": {
                    "parameters": {
                        "When": { "kind": "scalar", "column": date, "default": "2026-01-01" }
                    }
                }
            }),
            None,
        );
        assert!(
            no_schema["dax"]
                .as_str()
                .unwrap()
                .contains(r#"dt"2026-01-01T00:00:00""#)
        );
    }
}

#[test]
fn tuple_binding_aligns_selected_values_with_declared_columns() {
    let dax = "EVALUATE CALCULATETABLE(ROW(\"A\", 1), TREATAS(@Pairs, 'Account'[Account Type], 'Account'[Key]))";
    let binding = json!({
        "kind": "filterValues",
        "columns": [account_type_field(), { "table": "Account", "column": "Key" }],
        "default": [["old", 0]]
    });
    let tuple = json!({
        "kind": "set",
        "columns": [{ "table": "account", "column": "KEY" }, account_type_field()],
        "operator": "tupleSet",
        "values": [[7, "new"], [9, "other"]]
    });
    let result = success(
        dax,
        &json!({
            "filters": [tuple],
            "config": { "parameters": { "Pairs": binding } }
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#"{ ("new", 7), ("other", 9) }"#), "{out}");
    assert!(!out.contains("old"), "{out}");
}

#[test]
fn commutative_filters_preserve_cursor_state() {
    let text = json!({
        "kind": "text",
        "column": account_type_field(),
        "operator": "equals",
        "terms": ["Two", "One", "Two"]
    });
    let date = json!({
        "kind": "datePart",
        "column": billing_field(),
        "part": "month",
        "values": [2, 1, 2]
    });
    let blank = json!({
        "kind": "blank",
        "column": account_type_field(),
        "operator": "isBlank"
    });
    let either = json!({
        "kind": "anyOf",
        "columns": [account_type_field()],
        "alternatives": [[text], [blank], [text]]
    });
    let mut sorted = text.clone();
    sorted["terms"] = json!(["One", "Two"]);
    let mut date_b = date.clone();
    date_b["values"] = json!([1, 2]);
    let mut either_b = either.clone();
    either_b["alternatives"] = json!([[blank], [sorted]]);

    let a = success(KPI, &json!({ "filters": [text, date, either] }), None);
    let b = success(KPI, &json!({ "filters": [sorted, date_b, either_b] }), None);
    assert_eq!(a["dax"], b["dax"]);
    assert_eq!(a["stateHash"], b["stateHash"]);
}

#[test]
fn tuple_bindings_preserve_date_hints_without_schema() {
    let dax = r#"EVALUATE CALCULATETABLE(ROW("A", 1), @Pairs)"#;
    let mut billing = billing_field();
    billing["dataType"] = json!("datetime");
    for kind in ["filterTable", "filterSlot"] {
        let binding = json!({
            "kind": kind,
            "columns": [billing, account_type_field()],
            "onEmpty": "error"
        });
        let tuple = json!({
            "kind": "set",
            "columns": [account_type_field(), billing_field()],
            "operator": "tupleSet",
            "values": [["A", "2026-01-01"]]
        });
        let result = run_rewrite(
            dax,
            &json!({
                "filters": [tuple],
                "config": { "parameters": { "Pairs": binding } }
            }),
            None,
        );
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains(r#"(dt"2026-01-01T00:00:00", "A")"#)
        );
    }
}

#[test]
fn syntax_only_cursor_preserves_date_hint() {
    let dax = "EVALUATE VALUES('Invoices'[Billing Date])";
    let mut billing = billing_field();
    billing["dataType"] = json!("date");
    let request = json!({ "orderBy": [{ "column": billing }] });
    let first = run_rewrite(dax, &request, None);
    let mut next_req = request.clone();
    next_req["startAt"] = json!({ "values": ["2026-01-01"], "stateHash": first["stateHash"] });
    let next = run_rewrite(dax, &next_req, None);
    assert!(
        next["dax"]
            .as_str()
            .unwrap()
            .contains(r#"START AT dt"2026-01-01T00:00:00""#)
    );
}

#[test]
fn blank_dates_and_whitespace_do_not_use_loose_equality() {
    let result = success(
        KPI,
        &json!({
            "filters": [
                { "kind": "datePart", "column": billing_field(), "part": "hour", "value": 0 },
                { "kind": "text", "column": account_type_field(), "operator": "equals", "value": "" },
                { "kind": "text", "column": account_type_field(), "operator": "equals", "terms": ["A "] },
                { "kind": "text", "column": account_type_field(), "operator": "startsWith", "terms": ["A* "] }
            ]
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("NOT(ISBLANK('Invoices'[Billing Date])) && HOUR("));
    assert!(!out.contains("TREATAS("));
    assert!(out.contains("EXACT(UPPER("));
    assert!(out.contains(r#"SEARCH("A~* ", 'Account'[Account Type], 1, 0) == 1"#));
}

#[test]
fn add_missing_items_filters_both_stages_without_wrapping() {
    let res = success(
        &fixture("02-pbi-style.dax"),
        &json!({ "filters": [date_filter()] }),
        None,
    );
    let dax = res["dax"].as_str().unwrap();
    assert!(!dax.contains("CALCULATETABLE(ADDMISSINGITEMS"));

    let tree = parse_query_ok(dax);
    let root = tree.root().unwrap();
    let calls: Vec<_> = tree
        .descendant_nodes(root, false)
        .filter(|&n| {
            if tree.nodes[n.index()].kind != NodeKind::CallExpression {
                return false;
            }
            let callee = tree.children(n).iter().find_map(|c| c.node());
            let name = callee.map(|c| tree.trimmed_span(c).text(dax)).unwrap_or("");
            name.eq_ignore_ascii_case("ADDMISSINGITEMS")
                || name.eq_ignore_ascii_case("SUMMARIZECOLUMNS")
        })
        .collect();
    assert_eq!(2, calls.len());
    for call in calls {
        let text = tree.trimmed_span(call).text(dax);
        assert!(text.contains("KEEPFILTERS(__DS0FilterTable)"), "{text}");
        assert!(text.contains("KEEPFILTERS(__ix_f1)"), "{text}");
    }

    let direct = success(
        "EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], ALL('Trend Date'))",
        &json!({ "filters": [date_filter()] }),
        None,
    );
    assert!(!has_diag(&direct, "DAXR3010_FILTER_RESET"));
    assert!(
        direct["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(ALL('Trend Date')), KEEPFILTERS(TREATAS(")
    );
}

#[test]
fn filter_resets_follow_only_known_filter_and_comparison_uses() {
    let schema = schema_value();
    for query in [
        fixture("02-pbi-style.dax"),
        "EVALUATE CALCULATETABLE(SUMMARIZECOLUMNS('Customers'[Key], KEEPFILTERS(ALL('Customers'))))".into(),
        concat!(
            "DEFINE VAR TotalSales = CALCULATE([Net sales EUR], REMOVEFILTERS('Customers'))\n",
            "EVALUATE ROW(\"Share\", [Net sales EUR] / (TotalSales), ",
            "\"Other\", DIVIDE(SUM('Invoices'[Net Invoice Value]), TotalSales, 0))"
        ).into(),
        r#"EVALUATE ROW("Share", DIVIDE(COUNTROWS('Customers'), COUNTROWS(ALL('Customers'))))"#.into(),
        r#"EVALUATE ROW("Share", [Net sales EUR] / CALCULATE([Net sales EUR], REMOVEFILTERS()))"#.into(),
        concat!(
            "EVALUATE VAR population = FILTER(ALL('Customers'), 'Customers'[Key] > 0)\n",
            "RETURN ROW(\"Rank\", RANKX(population, [Net sales EUR], , DESC, DENSE))"
        ).into(),
        concat!(
            "EVALUATE VAR dates = ALL('Trend Date') VAR windowDates = FILTER((dates), 'Trend Date'[Month Start] > 0)\n",
            "RETURN SUMMARIZECOLUMNS('Trend Date'[Year Month], NONVISUAL(windowDates), \"Sales\", [Net sales EUR])"
        ).into(),
    ] {
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert!(!has_diag(&result, "DAXR3010_FILTER_RESET"), "{query}: {result}");
    }
}

#[test]
fn filter_reset_allexcept_distinguishes_preserved_fields_from_cleared_fields() {
    let schema = schema_value();
    for (table, exceptions, warn) in [
        ("Account", "'Account'[Key]", true),
        ("Account", "'Account'[Key], 'Account'[Account Type]", false),
        // Keeping every local column does not protect lookup-table filters.
        (
            "Products",
            "'Products'[Key], 'Products'[Type Key], 'Products'[Product Name]",
            true,
        ),
    ] {
        let reset = format!("ALLEXCEPT('{table}', {exceptions})");
        let query = format!(r#"EVALUATE ROW("Total", CALCULATE([Net sales EUR], {reset}))"#);
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1002_UNKNOWN_REFERENCE"), "{result}");
        assert_eq!(has_diag(&result, "DAXR3010_FILTER_RESET"), warn, "{result}");
        if warn {
            let diagnostic = diagnostics(&result)
                .iter()
                .find(|d| d["code"] == "DAXR3010_FILTER_RESET")
                .unwrap();
            assert_eq!(span_slice(&query, &diagnostic["span"]), reset);
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("'{table}' except {exceptions}"))
            );
        } else {
            let syntax_only = run_analyze(&query, None, None);
            assert!(
                has_diag(&syntax_only, "DAXR3010_FILTER_RESET"),
                "{syntax_only}"
            );
        }
    }
}

#[test]
fn filter_reset_allexcept_checks_reversed_lookup_relationships() {
    let mut schema = json!({
        "tables": [{"name":"Product"}, {"name":"Sales"}],
        "columns": [
            {"table":"Product","name":"Key"}, {"table":"Product","name":"Color"},
            {"table":"Sales","name":"Product Key"}, {"table":"Sales","name":"Amount"}
        ],
        "measures": [],
        "relationships": [{
            "fromTable":"Product", "fromColumn":"Key", "fromCardinality":"one",
            "toTable":"Sales", "toColumn":"Product Key", "toCardinality":"many"
        }]
    });
    let query = r#"EVALUATE ROW("N", CALCULATE(COUNTROWS('Sales'), ALLEXCEPT('Sales', 'Sales'[Product Key], 'Sales'[Amount])))"#;
    for active in [false, true] {
        schema["relationships"][0]["isActive"] = json!(active);
        let result = run_analyze(query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1002_UNKNOWN_REFERENCE"), "{result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            active,
            "{result}"
        );
    }
    schema["relationships"][0]["isActive"] = json!(false);
    let activated = r#"EVALUATE ROW("N", CALCULATE(CALCULATE(COUNTROWS('Sales'), ALLEXCEPT('Sales', 'Sales'[Product Key], 'Sales'[Amount])), USERELATIONSHIP('Sales'[Product Key], 'Product'[Key])))"#;
    let result = run_analyze(activated, None, Some(&schema));
    assert!(!has_diag(&result, "DAXR1000_PARSE"), "{result}");
    assert!(has_diag(&result, "DAXR3010_FILTER_RESET"), "{result}");

    let lookup = r#"EVALUATE ROW("N", CALCULATE(CALCULATE(COUNTROWS('Product'), ALLEXCEPT('Product', 'Product'[Key], 'Product'[Color])), USERELATIONSHIP('Sales'[Product Key], 'Product'[Key])))"#;
    let result = run_analyze(lookup, None, Some(&schema));
    assert!(!has_diag(&result, "DAXR3010_FILTER_RESET"), "{result}");
}

#[test]
fn filter_reset_related_functions_follow_the_displayed_value() {
    let schema = schema_value();
    for (query, warn) in [
        (
            r#"EVALUATE ROW("N", COUNTROWS(ALLNOBLANKROW('Account'[Key])))"#,
            true,
        ),
        (
            r#"EVALUATE ROW("Total", CALCULATE([Net sales EUR], ALLNOBLANKROW('Account')))"#,
            true,
        ),
        (
            r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], FILTER(ALLNOBLANKROW('Account'), 'Account'[Key] > 0), "Sales", [Net sales EUR])"#,
            false,
        ),
        (
            r#"EVALUATE ROW("Rank", RANKX(ALLEXCEPT('Account', 'Account'[Key]), [Net sales EUR]))"#,
            false,
        ),
        (
            r#"EVALUATE ROW("Share", [Net sales EUR] / CALCULATE([Net sales EUR], ALLEXCEPT('Account', 'Account'[Key])))"#,
            false,
        ),
        (
            r#"EVALUATE SUMMARIZECOLUMNS('Account'[Account Type], "Total", CALCULATE([Net sales EUR], ALLCROSSFILTERED('Invoices')))"#,
            true,
        ),
        (
            r#"EVALUATE ROW("Share", DIVIDE(COUNTROWS('Invoices'), CALCULATE(COUNTROWS('Invoices'), ALLCROSSFILTERED('Invoices'))))"#,
            false,
        ),
        (
            r#"EVALUATE ROW("Unknown", CUSTOM(ALLNOBLANKROW('Account')))"#,
            true,
        ),
    ] {
        let result = run_analyze(query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
        if warn && query.contains("ALLCROSSFILTERED") {
            assert!(
                diagnostics(&result).iter().any(|d| d["message"]
                    .as_str()
                    .unwrap()
                    .contains("propagated to 'Invoices'")),
                "{result}"
            );
        }
    }
}

#[test]
fn filter_reset_allselected_column_table_ignores_external_cross_filters() {
    let request = account_request();
    for (value, warn) in [
        ("COUNTROWS(ALLSELECTED('Account'[Key]))", true),
        ("COUNTROWS(ALLSELECTED('Account'))", false),
        (
            "COUNTROWS(ALLSELECTED('Account'[Key], 'Account'[Account Type]))",
            false,
        ),
        (
            "CALCULATE(COUNTROWS('Account'), ALLSELECTED('Account'[Key]))",
            false,
        ),
        (
            "DIVIDE(COUNTROWS('Account'), COUNTROWS(ALLSELECTED('Account'[Key])))",
            false,
        ),
    ] {
        let query = format!(r#"EVALUATE ROW("N", {value})"#);
        let result = success(&query, &request, None);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains("'Account'[Account Type]"),
            "{result}"
        );
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_selected_columns_used_only_as_calculate_filters_stay_responsive() {
    let schema = schema_value();
    let keys = "ALLSELECTED('Account'[Key])";
    for filter in [
        format!("FILTER({keys}, 'Account'[Key] <= MAX('Account'[Key]))"),
        format!("TOPN(3, {keys}, [Net sales EUR])"),
        format!("WINDOW(1, ABS, 0, REL, {keys})"),
        format!("CALCULATETABLE({keys})"),
        format!("KEEPFILTERS({keys})"),
        format!("TREATAS({keys}, 'Account'[Key])"),
        format!("TREATAS(FILTER({keys}, 'Account'[Key] > 0), 'Account'[Key])"),
        format!("TREATAS(TOPN(1, {keys}, 'Account'[Key]), 'Account'[Key])"),
        "KEEPFILTERS(ALLNOBLANKROW('Account'[Key]))".into(),
    ] {
        let query = format!(r#"EVALUATE ROW("N", CALCULATE([Net sales EUR], {filter}))"#);
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert!(
            !has_diag(&result, "DAXR3010_FILTER_RESET"),
            "{query}: {result}"
        );
    }
    let remapped = format!(
        r#"EVALUATE ROW("N", CALCULATE(COUNTROWS('Regions'), TREATAS({keys}, 'Regions'[Key])))"#
    );
    assert!(has_diag(
        &run_analyze(&remapped, None, Some(&schema)),
        "DAXR3010_FILTER_RESET"
    ));
    for (extra, warn) in [("", false), (r#", "N", COUNTROWS(k)"#, true)] {
        let query = format!(
            r#"EVALUATE VAR k = {keys} RETURN ROW("Selected", CALCULATE([Net sales EUR], k){extra})"#
        );
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_allselected_in_an_ignored_filter_var_can_replace_selected_keys() {
    for (hint, warn) in [("ignore-filters", true), ("filter-target", false)] {
        let query = format!(
            "DEFINE\n-- @dax-interact: {hint}\nVAR ks = ALLSELECTED('Account'[Key])\nEVALUATE ROW(\"N\", CALCULATE(COUNTROWS('Account'), ks))"
        );
        let result = run_analyze(&query, None, Some(&schema_value()));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{result}");
        assert_eq!(has_diag(&result, "DAXR3010_FILTER_RESET"), warn, "{result}");
    }
}

#[test]
fn filter_reset_selected_nested_local_var_checks_its_own_placement() {
    let local = "\n-- @dax-interact: ignore-filters\nVAR ks = ALLSELECTED('Account'[Key])";
    let count = "CALCULATE(COUNTROWS('Account'), ks)";
    let outside =
        format!("DEFINE VAR n = VAR a = 1 {local} RETURN ROW(\"N\", {count})\nEVALUATE n");
    let inside = format!("DEFINE VAR n = ROW(\"N\", {local} RETURN {count})\nEVALUATE n");
    assert_selected_reset(&outside, Some(&schema_value()), true);
    assert_selected_reset(&inside, Some(&schema_value()), false);
    let measure = "DEFINE MEASURE 'Invoices'[Sel] = VAR ks = ALLSELECTED('Account'[Key]) RETURN CALCULATE([Net sales EUR], ks)\nEVALUATE\n-- @dax-interact: filter-target\nSUMMARIZECOLUMNS('Account'[Account Type], \"S\", [Sel])";
    assert_selected_reset(measure, Some(&schema_value()), false);
}

fn assert_selected_reset(query: &str, schema: Option<&Value>, warn: bool) {
    let result = run_analyze(query, None, schema);
    assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
    let selected = diagnostics(&result)
        .iter()
        .filter(|d| {
            d["code"] == "DAXR3010_FILTER_RESET"
                && span_slice(query, &d["span"]).starts_with("ALLSELECTED(")
        })
        .count();
    let expected = if warn {
        query.matches("ALLSELECTED(").count()
    } else {
        0
    };
    assert_eq!(selected, expected, "{query}: {result}");
}

#[test]
fn filter_reset_selected_keepfilters_only_intersects_the_destination() {
    let summary = r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(TREATAS(ALLSELECTED('Account'[Key]), 'Regions'[Key])), "N", [Net sales EUR])"#;
    assert_selected_reset(summary, Some(&schema_value()), false);
    for (table, warn) in [("Regions", true), ("Account", false)] {
        let query = format!(
            r#"EVALUATE ROW("N", CALCULATE(COUNTROWS('{table}'), KEEPFILTERS(TREATAS(ALLSELECTED('Account'[Key]), '{table}'[Key]))))"#
        );
        assert_selected_reset(&query, Some(&schema_value()), warn);
    }
}

#[test]
fn filter_reset_selected_iterators_still_see_a_wider_outer_shadow() {
    let schema = schema_value();
    for value in [
        "SUMX(ALLSELECTED('Account'), COUNTROWS(ALLSELECTED('Account')))",
        "SUMX(GENERATESERIES(1, 2), CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])))",
        "RANKX(ALLEXCEPT('Account', 'Account'[Key]), CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])), [Net sales EUR])",
    ] {
        let direct = format!(r#"EVALUATE ROW("N", {value})"#);
        let wider = format!(r#"EVALUATE ROW("N", SUMX(TREATAS({{1}}, 'Account'[Key]), {value}))"#);
        assert_selected_reset(&direct, Some(&schema), false);
        assert_selected_reset(&wider, Some(&schema), true);
    }
    let retained = r#"EVALUATE ROW("N", RANKX(ALLEXCEPT('Account', 'Account'[Account Type]), CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])), [Net sales EUR]))"#;
    assert_selected_reset(retained, Some(&schema), true);
}

#[test]
fn filter_reset_selected_table_requires_every_column_to_be_covered() {
    let query = "DEFINE\n-- @dax-interact: ignore-filters\nVAR accounts = 'Account'\nEVALUATE ROW(\"N\", SUMX(accounts, SUMX(VALUES('Account'[Key]), SUMX(VALUES('Account'[Account Type]), COUNTROWS(ALLSELECTED('Account'))))))";
    let mut schema = schema_value();
    assert_selected_reset(query, Some(&schema), false);
    assert_selected_reset(query, None, true);
    let mut incomplete = schema.clone();
    incomplete["relationships"] = json!([{"fromTable":"Invoices","fromColumn":"Customer Key","toTable":"Account","toColumn":"Other"}]);
    assert_selected_reset(query, Some(&incomplete), true);
    schema["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"table":"Account","name":"Other"}));
    assert_selected_reset(query, Some(&schema), true);
}

#[test]
fn filter_reset_global_allselected_comparisons_require_a_responsive_numerator() {
    for (table, warn) in [("Account", false), ("Regions", true)] {
        let ratio = format!(
            "AVERAGEX(TREATAS({{1,2}}, 'Account'[Key]), DIVIDE(COUNTROWS('{table}'), CALCULATE(COUNTROWS('Account'), ALLSELECTED())))"
        );
        for value in [format!("AVERAGEX(VALUES('Regions'[Key]), {ratio})"), ratio] {
            let query = format!(r#"EVALUATE ROW("N", {value})"#);
            let result = run_analyze(&query, None, Some(&schema_value()));
            assert!(!has_diag(&result, "DAXR1000_PARSE"), "{result}");
            assert_eq!(
                has_diag(&result, "DAXR3010_FILTER_RESET"),
                warn,
                "{query}: {result}"
            );
        }
    }
}

#[test]
fn filter_reset_allselected_only_inherits_row_expressions() {
    let schema = schema_value();
    let keys = "TREATAS({1, 2}, 'Account'[Key])";
    let selected = "CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key]))";
    for (value, warn) in [
        (
            format!(r#"CONCATENATEX({keys}, 'Account'[Key], FORMAT({selected}, "0"))"#),
            false,
        ),
        (
            format!("CONCATENATEX({keys}, 'Account'[Key], , {selected}, ASC)"),
            true,
        ),
        (
            format!("PERCENTILEX.EXC({keys}, 'Account'[Key], {selected})"),
            false,
        ),
        (
            format!("PERCENTILEX.INC({keys}, 'Account'[Key], {selected})"),
            false,
        ),
        (format!("PERCENTILEX.INC({keys}, {selected}, 0.5)"), true),
        (format!("GEOMEANX({keys}, {selected})"), true),
        (format!("XIRR({keys}, {selected}, TODAY())"), true),
        (format!("XIRR({keys}, 1, TODAY() + {selected})"), true),
        (format!("XIRR({keys}, 1, TODAY(), {selected})"), false),
        (format!("XIRR({keys}, 1, TODAY(), 0.1, {selected})"), false),
        (format!("XNPV({keys}, {selected}, TODAY(), 0.1)"), true),
        (format!("XNPV({keys}, 1, TODAY() + {selected}, 0.1)"), true),
        (format!("XNPV({keys}, 1, TODAY(), {selected})"), false),
        (format!("CUSTOMX({keys}, {selected})"), true),
        (
            format!(r#"CUSTOMX(ADDCOLUMNS({keys}, "Extra", 1), {selected})"#),
            true,
        ),
        (
            format!(r#"CUSTOMX(SELECTCOLUMNS({keys}, "K", 'Account'[Key]), {selected})"#),
            true,
        ),
        (
            format!("CUSTOMX(VALUES('Account'[Key]), {selected})"),
            false,
        ),
        (format!("CUSTOM(1, {selected})"), false),
        (
            format!("SUMX({keys}, CUSTOMX(VALUES('Account'[Key]), {selected}))"),
            true,
        ),
    ] {
        let query = format!(r#"EVALUATE ROW("N", {value})"#);
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_allselected_scalar_date_arguments_do_not_create_shadows() {
    let schema = schema_value();
    for function in ["FIRSTDATE", "LASTDATE"] {
        let date = "'Trend Date'[Month Start]";
        let query = format!(
            r#"EVALUATE ROW("Months", DATEDIFF({function}({date}), CALCULATE(MAX({date}), ALLSELECTED({date})), MONTH))"#
        );
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert!(
            !has_diag(&result, "DAXR3010_FILTER_RESET"),
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_allselected_identity_treatas_keeps_filtered_iterator_keys() {
    let schema = schema_value();
    for (source, warn) in [
        ("VALUES('Account'[Key])", false),
        ("DISTINCT('Account'[Key])", false),
        ("FILTER(VALUES('Account'[Key]), 'Account'[Key] > 0)", false),
        ("TOPN(1, DISTINCT('Account'[Key]), 'Account'[Key])", false),
        ("FILTER(VALUES('Regions'[Key]), 'Regions'[Key] > 0)", true),
        ("VALUES('Regions'[Key])", true),
    ] {
        let query = format!(
            r#"EVALUATE ROW("N", XNPV(TREATAS({source}, 'Account'[Key]), CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])), TODAY(), 0.1))"#
        );
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_allselected_nonblank_value_shadows_only_its_column() {
    let schema = schema_value();
    for function in ["FIRSTNONBLANKVALUE", "LASTNONBLANKVALUE"] {
        for (column, warn) in [("Key", false), ("Account Type", true)] {
            let query = format!(
                r#"EVALUATE ADDCOLUMNS(TREATAS({{1, 2}}, 'Account'[Key]), "N", {function}('Account'[{column}], CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key]))))"#
            );
            let result = run_analyze(&query, None, Some(&schema));
            assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
            assert_eq!(
                has_diag(&result, "DAXR3010_FILTER_RESET"),
                warn,
                "{query}: {result}"
            );
        }
    }
}

#[test]
fn filter_reset_allselected_checks_the_var_initializer_filter_placement() {
    let schema = schema_value();
    for source in [
        "VALUES('Account'[Key])",
        "DISTINCT('Account'[Key])",
        "'Account'",
    ] {
        for (hint, warn) in [("filter-target", false), ("ignore-filters", true)] {
            let query = format!(
                "DEFINE\n-- @dax-interact: {hint}\nVAR keysToShow = {source}\nEVALUATE ROW(\"N\", SUMX(keysToShow, COUNTROWS(ALLSELECTED('Account'[Key]))))"
            );
            let result = run_analyze(&query, None, Some(&schema));
            assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
            assert_eq!(
                has_diag(&result, "DAXR3010_FILTER_RESET"),
                warn,
                "{query}: {result}"
            );
        }
    }
}

#[test]
fn filter_reset_allselected_warns_for_a_projected_wider_shadow() {
    for (value, warn) in [
        ("COUNTROWS(ALLSELECTED('Account'))", true),
        ("CALCULATE([Net sales EUR], ALLSELECTED())", true),
        (
            "SUMX(VALUES('Account'[Key]), COUNTROWS(ALLSELECTED('Account'[Key])))",
            false,
        ),
    ] {
        let query = format!(
            r#"EVALUATE
-- @dax-interact: filter-target
ROW("N", SUMX(SELECTCOLUMNS(TREATAS({{1, 2}}, 'Account'[Key]), "K", 'Account'[Key]), {value}))"#
        );
        let result = run_analyze(&query, None, Some(&schema_value()));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_allselected_uses_the_nearest_shadow_for_each_column() {
    let schema = schema_value();
    for (inner, value, warn) in [
        (
            "VALUES('Account'[Key])",
            "COUNTROWS(ALLSELECTED('Account'[Key]))",
            false,
        ),
        (
            "DISTINCT('Account'[Key])",
            "CALCULATE([Net sales EUR], ALLSELECTED())",
            false,
        ),
        ("'Account'", "COUNTROWS(ALLSELECTED('Account'))", false),
        (
            "VALUES('Account'[Account Type])",
            "CALCULATE([Net sales EUR], ALLSELECTED('Account'))",
            true,
        ),
        (
            "VALUES('Account'[Account Type])",
            "CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key]))",
            true,
        ),
    ] {
        let query = format!(
            r#"EVALUATE ADDCOLUMNS(TREATAS({{1, 2}}, 'Account'[Key]), "N", SUMX({inner}, {value}))"#
        );
        let result = run_analyze(&query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_allselected_can_restore_a_wider_iterator_but_keeps_external_selections() {
    let schema = schema_value();
    for (query, warn) in [
        (
            r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], TREATAS({1}, 'Account'[Key]), "Selected", CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])))"#,
            false,
        ),
        (
            r#"EVALUATE ROW("Selected", CALCULATE([Net sales EUR], ALLSELECTED()), "N", COUNTROWS(ALLSELECTED('Account')))"#,
            false,
        ),
        (
            r#"EVALUATE ADDCOLUMNS(VALUES('Account'[Key]), "Selected", CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])))"#,
            false,
        ),
        (
            r#"EVALUATE ADDCOLUMNS(ALL('Account'[Key]), "Total", CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])))"#,
            true,
        ),
        (
            r#"EVALUATE ADDCOLUMNS(TREATAS({1, 2}, 'Account'[Key]), "Total", CALCULATE([Net sales EUR], ALLSELECTED()))"#,
            true,
        ),
        (
            r#"EVALUATE VAR keysToShow = FILTER(ALLNOBLANKROW('Account'[Key]), 'Account'[Key] > 0) RETURN ADDCOLUMNS(keysToShow, "Total", CALCULATE([Net sales EUR], ALLSELECTED('Account')))"#,
            true,
        ),
        (
            r#"EVALUATE ADDCOLUMNS(ALL('Account'[Key]), "Selected", CALCULATE([Net sales EUR], ALLSELECTED('Account'[Account Type])))"#,
            false,
        ),
        (
            r#"EVALUATE ROW("Rank", RANKX(ALL('Account'[Key]), [Net sales EUR], CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key]))))"#,
            false,
        ),
    ] {
        let result = run_analyze(query, None, Some(&schema));
        assert!(!has_diag(&result, "DAXR1000_PARSE"), "{query}: {result}");
        let selected_reset = diagnostics(&result).iter().any(|d| {
            d["code"] == "DAXR3010_FILTER_RESET"
                && span_slice(query, &d["span"]).starts_with("ALLSELECTED(")
        });
        assert_eq!(selected_reset, warn, "{query}: {result}");
    }
}

#[test]
fn filter_reset_comparison_requires_a_filtered_numerator_through_aliases() {
    for (declaration, alias) in [("", "n"), ("VAR aliasN = (n)\n", "aliasN")] {
        for (hint, warn) in [("-- @dax-interact: ignore-filters", true), ("", false)] {
            let query = format!(
                "DEFINE\n{hint}\nVAR n = [Net sales EUR]\n{declaration}EVALUATE ROW(\"Share\", DIVIDE({alias}, CALCULATE([Net sales EUR], ALL('Customers'))))"
            );
            let result = run_analyze(&query, None, Some(&schema_value()));
            assert_eq!(
                has_diag(&result, "DAXR3010_FILTER_RESET"),
                warn,
                "{query}: {result}"
            );
        }
    }
}

#[test]
fn filter_reset_comparison_requires_the_reset_table_to_reach_the_aggregate() {
    for (table, warn) in [("Regions", true), ("Invoices", false), ("Customers", false)] {
        let query = format!(
            r#"EVALUATE ROW("Share", DIVIDE(COUNTROWS('{table}'), COUNTROWS(ALL('Customers'))))"#
        );
        let result = run_analyze(&query, None, Some(&schema_value()));
        assert_eq!(
            has_diag(&result, "DAXR3010_FILTER_RESET"),
            warn,
            "{query}: {result}"
        );
    }
}

#[test]
fn filter_reset_warns_when_the_outer_row_receives_the_interaction() {
    let query =
        r#"EVALUATE ROW("N", COUNTROWS(SUMMARIZECOLUMNS('Customers'[Key], ALL('Customers'))))"#;
    let result = success(
        query,
        &json!({"filters": [{"kind": "set", "column": {"table": "Customers", "column": "Key"}, "values": [7]}]}),
        None,
    );
    assert!(has_diag(&result, "DAXR3010_FILTER_RESET"), "{result}");
    assert_eq!(
        result["dax"],
        r#"EVALUATE CALCULATETABLE(ROW("N", COUNTROWS(SUMMARIZECOLUMNS('Customers'[Key], ALL('Customers')))), KEEPFILTERS(TREATAS({ 7 }, 'Customers'[Key])))"#
    );
    assert_eq!(
        result["stateHash"],
        "1AE8309CEE86EFECBFDF013C290639C665DB4EE3DF704B811BED869814FCD26E"
    );
}

#[test]
fn filter_resets_warn_on_displayed_unknown_and_mixed_uses() {
    let schema = schema_value();
    for query in [
        r#"EVALUATE ROW("All", CALCULATE([Net sales EUR], ALL('Customers')))"#,
        r#"EVALUATE CALCULATETABLE(VALUES('Customers'[Key]), ALL('Customers'))"#,
        r#"EVALUATE ROW("Count", COUNTROWS(FILTER(ALL('Customers'), 'Customers'[Key] > 0)))"#,
        r#"EVALUATE ROW("Inverted", DIVIDE(CALCULATE([Net sales EUR], ALL('Customers')), [Net sales EUR]))"#,
        r#"EVALUATE ROW("Constant", 1 / CALCULATE([Net sales EUR], ALL('Customers')))"#,
        r#"EVALUATE ROW("Rank", RANKX(ALL('Customers'), [Net sales EUR], 1))"#,
        r#"EVALUATE ROW("Rank", RANKX(ALL('Customers'), [Net sales EUR], COUNTROWS('Regions')))"#,
        r#"EVALUATE ROW("Share", SUM('Regions'[Key]) / CALCULATE([Net sales EUR], ALL('Customers')))"#,
        "DEFINE VAR n = [Net sales EUR]\nVAR aliasN = n\nEVALUATE -- @dax-interact: filter-target\nROW(\"Rank\", RANKX(ALL('Customers'), [Net sales EUR], aliasN))",
        r#"EVALUATE ROW("Unknown", CUSTOM(ALL('Customers')))"#,
        r#"EVALUATE VAR t = ALL('Customers') RETURN ROW("N", COUNTROWS(SUMMARIZECOLUMNS('Customers'[Key], t)))"#,
        r#"EVALUATE CALCULATETABLE(SUMMARIZECOLUMNS('Customers'[Key], ALL('Customers')))"#,
        r#"EVALUATE SUMMARIZECOLUMNS('Regions'[Key], ALL('Customers'))"#,
        "EVALUATE -- @dax-interact: ignore-filters\nSUMMARIZECOLUMNS('Customers'[Key], ALL('Customers'))",
        "EVALUATE -- @dax-interact: filter-target\nVAR t = VALUES('Regions'[Key]) RETURN NATURALINNERJOIN(t, SUMMARIZECOLUMNS('Customers'[Key], ALL('Customers')))",
        r#"EVALUATE VAR t = ALL('Customers') RETURN SUMMARIZECOLUMNS(t, "N", COUNTROWS(t))"#,
        r#"EVALUATE VAR t = CALCULATE([Net sales EUR], ALL('Customers')) RETURN ROW("Share", [Net sales EUR] / t, "Total", t)"#,
        r#"EVALUATE VAR t = CALCULATE([Net sales EUR], ALL('Customers')) RETURN ROW("Same", t / t)"#,
        r#"EVALUATE ROW("Unused", VAR t = ALL('Customers') RETURN 1)"#,
    ] {
        let result = run_analyze(query, None, Some(&schema));
        let resets: Vec<_> = diagnostics(&result)
            .iter()
            .filter(|d| d["code"] == "DAXR3010_FILTER_RESET")
            .collect();
        assert_eq!(resets.len(), 1, "{query}: {result}");
        assert_eq!(resets[0]["severity"], "warning");
        assert!(
            resets[0]["message"]
                .as_str()
                .unwrap()
                .contains("'Customers'")
        );
        assert_eq!(span_slice(query, &resets[0]["span"]), "ALL('Customers')");
    }
}

#[test]
fn filter_reset_messages_identify_columns_and_global_scope_despite_hints() {
    for hint in ["filter-target", "ignore-filters"] {
        let query = format!(
            "EVALUATE -- @dax-interact: {hint}\nVAR t = CALCULATE([Net sales EUR], REMOVEFILTERS('Customers'[Key], 'Customers'[Account Name]))\nRETURN ROW(\"Total\", t, \"Global\", CALCULATE([Net sales EUR], ALL()))"
        );
        let result = run_analyze(&query, None, Some(&schema_value()));
        let messages: Vec<_> = diagnostics(&result)
            .iter()
            .filter(|d| d["code"] == "DAXR3010_FILTER_RESET")
            .map(|d| d["message"].as_str().unwrap())
            .collect();
        assert_eq!(messages.len(), 2, "{result}");
        assert!(messages[0].contains("'Customers'[Key], 'Customers'[Account Name]"));
        assert!(messages[1].contains("all tables"));
    }
}

#[test]
fn highlight_preserves_window() {
    for name in ["02-pbi-style", "04-round-2", "03-round-1"] {
        let result = success(
            &fixture(&format!("{name}.dax")),
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        );
        let hl = result["highlightDax"].as_str().unwrap();
        assert!(hl.contains("WindowStart = [Trend start month]"));
        assert!(hl.contains("WindowEnd = [Trend end month]"));
        assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));
    }
}

#[test]
fn sibling_measure_scopes_are_opaque() {
    let defs = concat!(
        "DEFINE\n",
        "MEASURE 'Invoices'[M1] = VAR v = [Net sales EUR] RETURN v\n",
        "MEASURE 'Invoices'[M2] = VAR v = [Invoiced EUR] RETURN v"
    );
    let query = format!(
        "{defs}\nEVALUATE VAR v = [Net sales EUR] + 1 VAR w = COALESCE([Invoiced EUR], 0) RETURN ROW(\"V\", v, \"W\", w)"
    );
    let analysis = run_analyze(&query, None, Some(&schema_value()));
    assert_eq!(2, analysis["variables"].as_array().unwrap().len());
    let result = success(&query, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(&defs[6..]));
    assert!(out.contains("VAR v = CALCULATE([Net sales EUR] + 1, KEEPFILTERS("));
    assert!(out.contains("VAR w = CALCULATE(COALESCE([Invoiced EUR], 0), KEEPFILTERS("));
}

#[test]
fn nested_calculate_finds_grain_and_rank() {
    let query = concat!(
        "EVALUATE VAR G = CALCULATETABLE(VALUES('Trend Date'[Year Month]))\n",
        "RETURN CALCULATETABLE(TOPN(10, ADDCOLUMNS(G, \"Sales\", [Net sales EUR]), [Invoiced EUR], DESC))"
    );
    let result = success(query, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("VAR G = CALCULATETABLE(VALUES('Trend Date'[Year Month]))"));
    assert!(out.contains("CALCULATE([Invoiced EUR], KEEPFILTERS("));
    assert!(
        success(query, &json!({ "filters": [date_filter()] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VALUES('Trend Date'[Year Month]), KEEPFILTERS(")
    );
    let sorted = success(query, &json!({ "orderBy": [{ "alias": "Sales" }] }), None);
    assert!(sorted["dax"].as_str().unwrap().contains("[Sales], ASC)"));
    assert!(
        success(
            "EVALUATE CALCULATETABLE(Invoices)",
            &account_request(),
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(Invoices, KEEPFILTERS(")
    );
    assert_eq!(
        "Incompatible",
        run_analyze(
            "EVALUATE CALCULATETABLE(UnknownTable)",
            None,
            Some(&schema_value())
        )["tier"]
    );
}

#[test]
fn generated_columns_are_not_unknown() {
    for (input, alias) in [
        ("CALENDARAUTO()", "Date"),
        ("CALENDAR(DATE(2025,1,1),DATE(2026,1,1))", "Date"),
        (r#"DATATABLE("N", INTEGER, {{1}})"#, "N"),
        (
            r#"SUMMARIZE(Invoices, 'Invoices'[Billing Date], "Total", [Net sales EUR])"#,
            "Total",
        ),
    ] {
        let query = format!(r#"EVALUATE SELECTCOLUMNS({input}, "X", [{alias}])"#);
        let analysis = run_analyze(&query, None, Some(&schema_value()));
        assert!(
            !has_diag(&analysis, "DAXR1002_UNKNOWN_REFERENCE"),
            "{query}"
        );
    }
}

#[test]
fn shared_variable_remains_eligible_when_reached_as_output() {
    let query = concat!(
        "EVALUATE\n",
        "VAR G = SUMMARIZECOLUMNS('Trend Date'[Year Month], \"Sales\", [Net sales EUR])\n",
        "RETURN NATURALLEFTOUTERJOIN(SELECTCOLUMNS(G, \"Month\", 'Trend Date'[Year Month]), G)"
    );
    let result = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
        None,
    );
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains(r#""__hl_Sales", IGNORE(CALCULATE("#)
    );
}

#[test]
fn unrelated_join_branch_cannot_supply_backing_column() {
    let query = concat!(
        "EVALUATE NATURALLEFTOUTERJOIN(SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start]),\n",
        "    ADDCOLUMNS(VALUES('Invoices'[Billing Date]), \"Sales\", [Net sales EUR]))"
    );
    let result = run_rewrite(
        query,
        &json!({ "orderBy": [{ "column": month_field() }] }),
        Some(&schema_value()),
    );
    assert!(has_diag(&result, "DAXR2030_SORT"));
}

#[test]
fn dynamic_measure_ranking_receives_same_filters_as_rows() {
    let mut request = account_request();
    request["orderBy"] = json!([{ "alias": "Sales", "direction": "desc" }]);
    let output = success(&fixture("invoice-lines.dax"), &request, None);
    let out = output["dax"].as_str().unwrap();
    assert!(out.contains("CALCULATE([Invoice line sales EUR], KEEPFILTERS(__ix_f1)), DESC"));
    assert!(out.contains("CALCULATETABLE('Invoices', KEEPFILTERS(__ix_f1))"));
}

#[test]
fn top_depends_on_output_despite_lexical_order() {
    let result = success(
        &fixture("02-pbi-style.dax"),
        &json!({ "orderBy": [{ "alias": "Sales", "direction": "desc" }] }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("TOPN(1001, __DS0PrimaryShowAll, [Sales], DESC)"));
    assert!(out.contains("ORDER BY [Sales] DESC"));

    let upstream = r#"EVALUATE VAR T = TOPN(10, Invoices, 'Invoices'[Billing Date], ASC) RETURN SELECTCOLUMNS(T, "Amount", [Net sales EUR])"#;
    assert!(
        success(
            upstream,
            &json!({ "orderBy": [{ "alias": "Amount" }] }),
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains("TOPN(10, Invoices, [Net sales EUR], ASC)")
    );

    let invoice = fixture("invoice-lines.dax");
    assert_eq!(
        false,
        run_analyze(&invoice, None, Some(&schema_value()))["capabilities"]["topNPaging"]
    );
    assert!(
        success(
            &invoice,
            &json!({ "orderBy": [{ "alias": "Sales", "direction": "desc" }] }),
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains("ORDER BY [Sales] DESC, [BillingDocument] ASC, [Line] ASC, [RowId] ASC")
    );
}

#[test]
fn backing_column_uses_correct_row_context() {
    let after = r#"EVALUATE TOPN(5, SELECTCOLUMNS('Trend Date', "Month", 'Trend Date'[Year Month]), [Month], ASC)"#;
    let request = json!({ "orderBy": [{ "alias": "Month" }] });
    assert!(
        success(after, &request, None)["dax"]
            .as_str()
            .unwrap()
            .contains(r#""__ix_sort0", 'Trend Date'[Month Start]), [__ix_sort0], ASC)"#)
    );

    let before = r#"EVALUATE SELECTCOLUMNS(TOPN(5, Invoices, 'Invoices'[Billing Date], ASC), "Month", RELATED('Trend Date'[Year Month]))"#;
    let sorted = success(before, &request, None);
    let out = sorted["dax"].as_str().unwrap();
    assert!(out.contains("TOPN(5, Invoices, RELATED('Trend Date'[Month Start]), ASC)"));
    assert!(out.contains(r#""__ix_sort0", RELATED('Trend Date'[Month Start])"#));

    let mut no_rels = schema_value();
    no_rels["relationships"] = json!([]);
    assert!(run_rewrite(before, &request, Some(&no_rels))["dax"].is_null());
}

#[test]
fn actual_lineage_and_date_cursor() {
    for expression in [
        "DISTINCT('Invoices'[Billing Date])",
        r#"ADDCOLUMNS(VALUES('Invoices'[Billing Date]), "Sales", [Net sales EUR])"#,
        "CALCULATETABLE(Invoices)",
    ] {
        let query = format!("EVALUATE {expression}");
        let request = json!({ "orderBy": [{ "column": billing_field() }] });
        let first = success(&query, &request, None);
        let mut paged = request.clone();
        paged["startAt"] = json!({ "values": ["2026-03-01"], "stateHash": first["stateHash"] });
        assert!(
            success(&query, &paged, None)["dax"]
                .as_str()
                .unwrap()
                .contains(r#"START AT dt"2026-03-01T00:00:00""#)
        );
        assert!(
            run_rewrite(
                &query,
                &json!({ "orderBy": [{ "column": month_field() }] }),
                Some(&schema_value())
            )["dax"]
                .is_null()
        );
    }
}

#[test]
fn authored_order_and_dual_state() {
    let query = r#"EVALUATE SELECTCOLUMNS(Invoices, "Day", 'Invoices'[Billing Date], "Sales", [Net sales EUR]) ORDER BY [Day] ASC"#;
    let request = json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" });
    let first = success(query, &request, None);
    let mut page = request.clone();
    page["startAt"] = json!({ "values": ["2025-02-01"], "stateHash": first["stateHash"] });
    let next = success(query, &page, None);
    assert!(
        next["dax"]
            .as_str()
            .unwrap()
            .contains(r#"START AT dt"2025-02-01T00:00:00""#)
    );
    assert!(
        next["highlightDax"]
            .as_str()
            .unwrap()
            .contains(r#"START AT dt"2025-02-01T00:00:00""#)
    );

    let mut changed_req = page.clone();
    changed_req["highlights"] = json!([date_filter()]);
    let changed = success(query, &changed_req, None);
    assert_ne!(first["stateHash"], changed["stateHash"]);
    assert!(!changed["dax"].as_str().unwrap().contains("START AT"));
    assert!(
        !changed["highlightDax"]
            .as_str()
            .unwrap()
            .contains("START AT")
    );
}

#[test]
fn highlights_cover_every_measure_without_changing_nonblank_rows() {
    let query = concat!(
        "EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], \"A\", [Net sales EUR],\n",
        "    \"B\", [Net sales EUR] * 1.1, \"C\", CALCULATE([Invoiced EUR]))"
    );
    let request = json!({ "highlightOutputs": [{"name":"A"}, {"name":"B"}, {"name":"C"}], "highlights": account_filters(), "highlightMode": "singleQuery" });
    let result = success(query, &request, None);
    let out = result["dax"].as_str().unwrap();
    for label in ["A", "B", "C"] {
        assert!(out.contains(&format!(r#""__hl_{label}", IGNORE(CALCULATE("#)));
    }
    assert!(out.contains("CALCULATE([Net sales EUR] * 1.1, KEEPFILTERS("));
    assert!(run_rewrite(query, &request, None)["dax"].is_null());
}

#[test]
fn isolated_ranking_and_literal_text() {
    let rank = json!({
        "kind": "topN",
        "count": 4,
        "rankingFields": [account_type_field()],
        "orderBy": "'Invoices'[Net sales EUR]"
    });
    assert!(
        success(KPI, &json!({ "filters": [rank] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(TOPN(4, VALUES('Account'[Account Type]), CALCULATE('Invoices'[Net sales EUR]), DESC), REMOVEFILTERS())")
    );
    let mut with_in = rank.clone();
    with_in["incomingFilters"] = json!([date_filter()]);
    assert!(
        success(KPI, &json!({ "filters": [with_in] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(CALCULATETABLE(TOPN(")
    );
    let mut bad_rank = rank.clone();
    bad_rank["orderBy"] = json!("'Invoices'[Unknown]");
    assert!(
        run_rewrite(
            KPI,
            &json!({ "filters": [bad_rank] }),
            Some(&schema_value())
        )["dax"]
            .is_null()
    );

    let text = json!({
        "kind": "text",
        "column": account_type_field(),
        "operator": "contains",
        "value": "~*?",
        "caseSensitive": true,
        "groupOnKeys": [],
        "columns": [],
        "rankingFields": []
    });
    assert!(
        success(KPI, &json!({ "filters": [text] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains(r#"CONTAINSSTRINGEXACT('Account'[Account Type], "~*?")"#)
    );
    let mut ci = text.clone();
    ci["caseSensitive"] = json!(false);
    assert!(
        success(KPI, &json!({ "filters": [ci] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains(r#"CONTAINSSTRING('Account'[Account Type], "~~~*~?")"#)
    );
    let mut sw = ci.clone();
    sw["operator"] = json!("startsWith");
    assert!(
        success(KPI, &json!({ "filters": [sw] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains(r#"LEFT('Account'[Account Type], LEN("~*?")) = "~*?""#)
    );
}

#[test]
fn model_metadata_and_many_to_many() {
    let mut schema = schema_value();
    let mut rel = schema["relationships"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["toTable"] == "Account")
        .unwrap()
        .clone();
    rel["toCardinality"] = json!("many");
    schema["relationships"] = json!([rel]);

    assert!(
        success(
            "EVALUATE VALUES('Invoices'[Customer Key])",
            &account_request(),
            Some(&schema)
        )["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS")
    );
    assert!(
        run_rewrite(
            "EVALUATE VALUES('Account'[Key])",
            &json!({ "filters": [{ "kind": "blank", "column": billing_field(), "operator": "isBlank" }] }),
            Some(&schema)
        )["dax"]
            .is_null()
    );

    let mut empty_tables = schema_value();
    empty_tables["tables"] = json!([]);
    let bad = run_analyze(KPI, None, Some(&empty_tables));
    assert_eq!("refused", bad["status"]);
    assert!(has_diag(&bad, "DAXR1004_INVALID_REQUEST"));

    let info = parse_json(&build_schema_from_info_views(
        r#"[{"Name":"CG","CalculationGroupPrecedence":0}]"#,
        "[]",
        "[]",
        "[]",
        false,
        None,
    ));
    assert_eq!(true, info["tables"][0]["isCalculationGroup"]);
}

#[test]
fn empty_direct_parameters_honor_policy() {
    for val in [Value::Null, json!({ "kind": "set", "values": [] })] {
        let mut config = json!({
            "parameters": {
                "Types": {
                    "kind": "filterValues",
                    "column": account_type_field(),
                    "default": ["A"],
                    "onEmpty": "useDefault"
                }
            }
        });
        assert!(
            success(
                PARAM,
                &json!({ "parameters": { "Types": val }, "config": config }),
                None
            )["dax"]
                .as_str()
                .unwrap()
                .contains(r#"TREATAS({ "A" }"#)
        );

        config["parameters"]["Types"] = json!({
            "kind": "filterValues",
            "column": account_type_field(),
            "onEmpty": "elide"
        });
        assert!(
            !success(
                PARAM,
                &json!({ "parameters": { "Types": val }, "config": config }),
                None
            )["dax"]
                .as_str()
                .unwrap()
                .contains("TREATAS")
        );
    }
}

#[test]
fn typed_parameters_and_wrapper_safety() {
    let query =
        "EVALUATE VAR Account = @A RETURN CALCULATETABLE(VALUES(Account[Account Type]), Account)";
    let config = json!({
        "parameters": { "A": { "kind": "filterTable", "column": account_type_field() } }
    });
    let mut valued = account_request();
    valued["config"] = config.clone();
    assert!(
        success(query, &valued, None)["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(Account)")
    );
    assert!(
        success(query, &json!({ "config": config }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VALUES(Account[Account Type])")
    );

    let wrapped = "EVALUATE CALCULATETABLE(Invoices, KEEPFILTERS(@A))";
    assert!(
        success(wrapped, &valued, None)["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(TREATAS(")
    );
    assert!(
        !success(wrapped, &json!({ "config": config }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS")
    );

    let direct = json!({
        "parameters": {
            "A": {
                "kind": "set",
                "column": account_type_field(),
                "values": ["A"],
                "mode": "replace"
            }
        },
        "config": config
    });
    assert!(
        run_rewrite(
            "EVALUATE CALCULATETABLE(Invoices, @A)",
            &direct,
            Some(&schema_value())
        )["dax"]
            .is_null()
    );

    let scalar = json!({
        "parameters": { "D": { "kind": "scalar", "column": billing_field(), "default": "2026-01-02" } }
    });
    assert!(
        success(
            r#"EVALUATE ROW("Day", @D)"#,
            &json!({ "config": scalar }),
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains(r#"dt"2026-01-02T00:00:00""#)
    );
    for kind in ["scalar", "filterValues"] {
        let cfg = json!({
            "parameters": { "A": { "kind": kind, "column": account_type_field() } }
        });
        assert_eq!(
            "Incompatible",
            run_analyze(
                "EVALUATE CALCULATETABLE(Invoices, @A)",
                Some(&cfg),
                Some(&schema_value())
            )["tier"]
        );
    }
}

#[test]
fn bounded_registry_and_concurrent_rewrites() {
    let null_dax = parse_json(&prepare_query(None, None, None));
    assert_eq!("refused", null_dax["status"]);

    // Verify 256-entry eviction cap on an isolated registry so parallel tests are never disrupted.
    let isolated = PreparedQueryRegistry::default();
    let old = parse_json(&isolated.prepare_query(Some(KPI), None, None))["handle"]
        .as_i64()
        .unwrap() as i32;
    for _ in 0..DEFAULT_MAX_PREPARED_QUERIES {
        let _ = isolated.prepare_query(Some(KPI), None, None);
    }
    let evicted = parse_json(&isolated.rewrite_prepared(old, &account_request().to_string()));
    assert_eq!("refused", evicted["status"]);
    assert!(has_diag(&evicted, "DAXR1003_HANDLE"));

    // Verify configurable max_entries on a custom registry instance.
    let small = PreparedQueryRegistry::new(2);
    let schema_json = schema_value().to_string();
    let h1 = parse_json(&small.prepare_query(Some(KPI), None, Some(&schema_json)))["handle"]
        .as_i64()
        .unwrap() as i32;
    let h2 = parse_json(&small.prepare_query(Some(KPI), None, Some(&schema_json)))["handle"]
        .as_i64()
        .unwrap() as i32;
    let h3 = parse_json(&small.prepare_query(Some(KPI), None, Some(&schema_json)))["handle"]
        .as_i64()
        .unwrap() as i32;
    assert_eq!(
        "refused",
        parse_json(&small.rewrite_prepared(h1, "{}"))["status"]
    );
    assert_eq!(
        "ok",
        parse_json(&small.rewrite_prepared(h2, "{}"))["status"]
    );
    assert_eq!(
        "ok",
        parse_json(&small.rewrite_prepared(h3, "{}"))["status"]
    );

    let current = run_prepare(KPI, None, Some(&schema_value()))["handle"]
        .as_i64()
        .unwrap() as i32;
    let mut with_cfg = account_request();
    with_cfg["config"] = json!({});
    assert_eq!(
        "refused",
        run_rewrite_prepared(current, &with_cfg)["status"]
    );
    assert!(run_release(current));

    // Share a single prepared handle across concurrent worker threads and release cross-thread.
    let shared = run_prepare(KPI, None, Some(&schema_value()))["handle"]
        .as_i64()
        .unwrap() as i32;
    let expected = success(KPI, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let expected = expected.clone();
            thread::spawn(move || {
                let req = if i % 2 == 0 {
                    account_request()
                } else {
                    json!({})
                };
                let got = run_rewrite_prepared(shared, &req)["dax"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                assert_eq!(if i % 2 == 0 { expected } else { KPI.to_owned() }, got);
            })
        })
        .collect();
    for t in handles {
        t.join().unwrap();
    }
    let released = thread::spawn(move || run_release(shared)).join().unwrap();
    assert!(released);
    let after_release = run_rewrite_prepared(shared, &account_request());
    assert_eq!("refused", after_release["status"]);
    assert!(has_diag(&after_release, "DAXR1003_HANDLE"));
}

#[test]
fn ranking_scope_retains_candidate_restrictions() {
    let key = json!({ "table": "Account", "column": "Key" });
    let rank = json!({
        "kind": "topN",
        "count": 1,
        "rankingFields": [key],
        "orderBy": "[Net sales EUR]",
        "incomingFilters": [{ "kind": "set", "column": key, "values": [2, 1] }]
    });
    let one = success(KPI, &json!({ "filters": [rank] }), None);
    assert!(
        one["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(CALCULATETABLE(TOPN(1, VALUES('Account'[Key]), CALCULATE([Net sales EUR]), DESC), KEEPFILTERS(TREATAS({ 1, 2 }, 'Account'[Key]))), REMOVEFILTERS())")
    );
    let mut many = rank.clone();
    many["rankingFields"] = json!([key, account_type_field()]);
    assert!(
        success(KPI, &json!({ "filters": [many] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("TOPN(1, SUMMARIZE('Account', 'Account'[Key], 'Account'[Account Type])")
    );
}

#[test]
fn authored_cursor_does_not_invalidate_its_replacement() {
    let query = "EVALUATE VALUES('Account'[Key]) ORDER BY 'Account'[Key] START AT 1";
    let first = success(query, &json!({}), None);
    assert_eq!(query, first["dax"]);
    let second = success(
        query,
        &json!({ "startAt": { "values": [2], "stateHash": first["stateHash"] } }),
        None,
    );
    assert_eq!(first["stateHash"], second["stateHash"]);
    let normalized = second["dax"]
        .as_str()
        .unwrap()
        .trim()
        .replace("\r\n", " ")
        .replace('\n', " ");
    assert_eq!(query.replace("START AT 1", "START AT 2"), normalized);
    assert!(!has_diag(&second, "DAXR3030_STALE_CURSOR"));
}

#[test]
fn grouping_modifiers_are_never_filter_tables() {
    for group in [
        r#"ROLLUPADDISSUBTOTAL('Account'[Account Type], "Total")"#,
        "ROLLUPGROUP('Account'[Account Type])",
        "ROLLUP('Account'[Account Type])",
        r#"ROLLUPISSUBTOTAL('Account'[Account Type], "Total")"#,
    ] {
        let r = success(
            &format!("EVALUATE SUMMARIZECOLUMNS({group}, ALL('Account'))"),
            &account_request(),
            None,
        );
        assert!(r["dax"].as_str().unwrap().contains(&format!(
            "SUMMARIZECOLUMNS({group}, KEEPFILTERS(ALL('Account')), KEEPFILTERS("
        )));
    }
}

#[test]
fn bound_filter_clusters() {
    for (slot, expected) in [
        ("KEEPFILTERS(@P)", "KEEPFILTERS(TREATAS("),
        ("NONVISUAL(@P)", "NONVISUAL(KEEPFILTERS(TREATAS("),
        ("F", "KEEPFILTERS(F)"),
    ] {
        let prefix = if slot == "F" {
            "VAR F = @P RETURN "
        } else {
            ""
        };
        let query = format!(
            "EVALUATE {prefix}SUMMARIZECOLUMNS('Account'[Account Type], ALL('Account'), {slot})"
        );
        let config = json!({
            "parameters": {
                "P": { "kind": "filterTable", "column": account_type_field(), "columns": [] }
            }
        });
        let mut req = account_request();
        req["config"] = config;
        let r = success(&query, &req, None);
        assert!(
            r["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("KEEPFILTERS(ALL('Account')), {expected}"))
        );
        assert_eq!(0, r["appliedStrategy"]["injectedSites"]);
    }
}

#[test]
fn precomputed_scalar_disables_partial_pairing() {
    for aggregation in [
        "DISTINCTCOUNT('Invoices'[Customer Key])",
        "COUNT('Invoices'[Customer Key])",
        "COUNTAX(Invoices, 'Invoices'[Customer Key])",
        "CONCATENATEX(Invoices, 'Invoices'[Customer Key])",
        "[Net sales EUR]",
    ] {
        let query = format!(
            r#"EVALUATE VAR v = {aggregation} VAR w = v * 2 RETURN ROW("A", w, "B", [Invoiced EUR])"#
        );
        let analysis = run_analyze(&query, None, Some(&schema_value()));
        for v in analysis["variables"].as_array().unwrap() {
            assert_eq!("evaluation", v["classification"]);
        }
        assert_eq!(true, analysis["capabilities"]["singleQueryHighlight"]);
        let r = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"A"}], "highlights": account_filters() }),
            None,
        );
        assert_eq!("dualQuery", r["appliedStrategy"]["highlightMode"]);
        assert!(
            r["highlightDax"]
                .as_str()
                .unwrap()
                .contains(&format!("VAR v = CALCULATE({aggregation}, KEEPFILTERS("))
        );
        assert!(
            run_rewrite(
                &query,
                &json!({ "highlightOutputs": [{"name":"A"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
                Some(&schema_value())
            )["dax"]
                .is_null()
        );
    }
}

#[test]
fn precomputed_table_and_scalar_kpi_receive_highlight_at_definition() {
    let table = r#"EVALUATE VAR t = CALCULATETABLE(Invoices) RETURN ROW("N", COUNTROWS(t))"#;
    let r = success(
        table,
        &json!({ "highlightOutputs": [{"name":"N"}], "highlights": account_filters() }),
        None,
    );
    assert_eq!("dualQuery", r["appliedStrategy"]["highlightMode"]);
    assert!(
        r["highlightDax"]
            .as_str()
            .unwrap()
            .contains("VAR t = CALCULATETABLE(Invoices, KEEPFILTERS(__ix_hl1))")
    );
    assert!(
        success(table, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR t = CALCULATETABLE(Invoices, KEEPFILTERS(")
    );

    let scalar = r#"EVALUATE VAR v = [Net sales EUR] RETURN ROW("Sales", v)"#;
    assert!(
        success(
            scalar,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "highlightOnly" }),
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))")
    );
}

#[test]
fn rank_source_must_exist_at_top() {
    for query in [
        r#"EVALUATE SELECTCOLUMNS(ADDCOLUMNS(TOPN(5, Invoices, 'Invoices'[Billing Date], ASC), "Computed", [Net sales EUR]), "X", [Computed])"#,
        r#"EVALUATE VAR T = TOPN(5, Invoices, 'Invoices'[Billing Date], ASC) VAR Later = 2 RETURN SELECTCOLUMNS(T, "X", Later)"#,
    ] {
        let r = run_rewrite(
            query,
            &json!({ "orderBy": [{ "alias": "X" }] }),
            Some(&schema_value()),
        );
        assert!(r["dax"].is_null());
        assert!(has_diag(&r, "DAXR2030_SORT"));
    }
}

#[test]
fn output_aliases_win_over_same_named_measures() {
    let query = concat!(
        "EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, \"X\", 'Invoices'[Billing Date], \"Net sales EUR\", [Invoiced EUR]),\n",
        "[X], ASC, [Net sales EUR], DESC) ORDER BY [X] ASC, [Net sales EUR] DESC"
    );
    assert!(
        !success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATE([Net sales EUR]")
    );
    let mut req = account_request();
    req["orderBy"] = json!([{ "alias": "X", "direction": "desc" }]);
    assert!(
        success(query, &req, None)["dax"]
            .as_str()
            .unwrap()
            .contains("[X], DESC, [Net sales EUR], DESC)")
    );
}

#[test]
fn shared_backing_column_and_add_missing_consistency() {
    let grouped = "SUMMARIZECOLUMNS('Trend Date'[Year Month])";
    let request = json!({ "orderBy": [{ "column": month_field() }, { "column": month_field() }] });
    assert_eq!(
        "EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], 'Trend Date'[Year Month])\nORDER BY 'Trend Date'[Month Start] ASC",
        success(&format!("EVALUATE {grouped}"), &request, None)["dax"]
    );
    let missing = format!(
        "EVALUATE ADDMISSINGITEMS('Trend Date'[Year Month], {grouped}, 'Trend Date'[Year Month])"
    );
    let r = run_rewrite(&missing, &request, Some(&schema_value()));
    assert!(has_diag(&r, "DAXR2030_SORT"));

    let inner = r#"EVALUATE ADDMISSINGITEMS('Trend Date'[Year Month], SUMMARIZECOLUMNS('Trend Date'[Year Month], "X", SUM('Invoices'[Net Invoice Value])), 'Trend Date'[Year Month])"#;
    assert_eq!(
        1,
        success(inner, &account_request(), None)["appliedStrategy"]["injectedSites"]
    );
}

#[test]
fn inner_shadow_does_not_consume_outer_filter() {
    let query = r#"EVALUATE VAR F = @P RETURN CALCULATETABLE(ROW("X", VAR F = 2 RETURN F + 1), F)"#;
    let config = json!({
        "parameters": { "P": { "kind": "filterTable", "column": account_type_field() } }
    });
    let cleared = success(query, &json!({ "config": config }), None);
    let c_dax = cleared["dax"].as_str().unwrap();
    assert!(c_dax.contains("VAR F = 2 RETURN F + 1"));
    assert!(!c_dax.contains(", F)"));
    let mut req = account_request();
    req["config"] = config;
    assert!(
        success(query, &req, None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR F = 2 RETURN F + 1), KEEPFILTERS(F)")
    );
}

#[test]
fn scalar_binding_cannot_supply_table() {
    let config = json!({
        "parameters": { "A": { "kind": "scalar", "default": 1 } }
    });
    for expression in [
        "@A",
        "VAR v = 1 RETURN @A",
        r#"ROW("N", COUNTROWS(@A))"#,
        "TOPN(1, @A, [Net sales EUR], ASC)",
        "FILTER(@A, TRUE())",
        "SUMMARIZE(@A, 'Invoices'[Billing Date])",
        "UNION(Invoices, @A)",
        "VALUES(@A)",
        "ADDMISSINGITEMS('Trend Date'[Month Start], @A)",
    ] {
        let r = run_rewrite(
            &format!("EVALUATE {expression}"),
            &json!({ "config": config }),
            Some(&schema_value()),
        );
        assert!(r["dax"].is_null(), "{expression}");
        assert!(has_diag(&r, "DAXR2021_BINDING"), "{expression}");
    }
}

#[test]
fn reverse_one_to_one_path_can_supply_backing_key() {
    let mut schema = schema_value();
    schema["relationships"] = json!([{
        "fromTable": "Trend Date",
        "fromColumn": "Month Start",
        "toTable": "Invoices",
        "toColumn": "Billing Date",
        "fromCardinality": "one",
        "toCardinality": "one"
    }]);
    let query = r#"EVALUATE SELECTCOLUMNS(Invoices, "Month", RELATED('Trend Date'[Year Month]))"#;
    assert!(
        success(
            query,
            &json!({ "orderBy": [{ "alias": "Month" }] }),
            Some(&schema)
        )["dax"]
            .as_str()
            .unwrap()
            .contains("RELATED('Trend Date'[Month Start])")
    );
    let base = schema_value();
    for target in [
        "Customers",
        "Regions",
        "Product Type",
        "Budget Rate",
        "Invoice Document Type",
    ] {
        assert!(
            base["relationships"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["toTable"] == target && r["isActive"].as_bool().unwrap_or(true)),
            "missing active relationship to {target}"
        );
    }
}

#[test]
fn non_ascii_identifiers_match_ordinal_ignore_case() {
    let schema = json!({
        "tables": [{ "name": "Maße" }, { "name": "Masse" }],
        "columns": [
            { "table": "Maße", "name": "Größe", "dataType": "int64" },
            { "table": "Masse", "name": "Grosse", "dataType": "int64" },
            { "table": "Maße", "name": "ÄÖÜ", "dataType": "string" }
        ],
        "measures": [],
        "relationships": []
    });

    // `Maße` and `Masse` remain distinct (no `ß` -> `SS` expansion), while `MAßE` matches `Maße`
    // and `äöü` matches `ÄÖÜ` as in .NET `StringComparer.OrdinalIgnoreCase`.
    let dax = "EVALUATE SUMMARIZECOLUMNS('Maße'[Größe])";
    let cross_table_filter = parse_json(&rewrite(
        dax,
        &json!({
            "filters": [{
                "kind": "set",
                "column": { "table": "Masse", "column": "Grosse" },
                "values": [10]
            }]
        })
        .to_string(),
        Some(&schema.to_string()),
    ));
    // Because `Masse` is distinct from `Maße` with no relationship, filtering `Masse` has no
    // reachable target on `'Maße'` and is refused with DAXR2004 (whereas `ß` -> `SS` would conflate them).
    assert_eq!(
        "refused", cross_table_filter["status"],
        "{cross_table_filter}"
    );
    assert!(has_diag(
        &cross_table_filter,
        "DAXR2004_AMBIGUOUS_FILTER_TARGET"
    ));

    let same_table_folded = parse_json(&rewrite(
        dax,
        &json!({
            "filters": [{
                "kind": "set",
                "column": { "table": "MAßE", "column": "äöü" },
                "values": ["A"]
            }]
        })
        .to_string(),
        Some(&schema.to_string()),
    ));
    assert_eq!("ok", same_table_folded["status"], "{same_table_folded}");
    assert_eq!(1, same_table_folded["appliedStrategy"]["injectedSites"]);

    // Schema lookup in `suggest_bindings` keeps `Maße` distinct from `Masse` and folds 1:1 Unicode pairs.
    let suggest_distinct = parse_json(&suggest_bindings(
        "EVALUATE FILTER('Masse', 'Masse'[Größe] > @Limit)",
        None,
        Some(&schema.to_string()),
    ));
    assert!(
        suggest_distinct["suggestions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(has_diag(&suggest_distinct, "DAXR2024_BINDING_UNRESOLVED"));

    let suggest_folded = parse_json(&suggest_bindings(
        "EVALUATE TREATAS(@Vals, 'MAßE'[äöü])",
        None,
        Some(&schema.to_string()),
    ));
    assert_eq!(1, suggest_folded["suggestions"].as_array().unwrap().len());
    assert_eq!(
        "schemaConfirmed",
        suggest_folded["suggestions"][0]["evidence"]
    );
}

#[test]
fn raw_json_numeric_tokens_preserve_exponent_form() {
    let query = "EVALUATE SUMMARIZECOLUMNS('Account'[Account Type], \"Sales\", [Net sales EUR])";
    let request = r#"{
        "filters": [{
            "kind": "range",
            "column": { "table": "Invoices", "column": "Net Invoice Value" },
            "lower": 1E3,
            "upper": 2.5E+4,
            "includeLower": false,
            "includeUpper": true
        }]
    }"#;
    let result = parse_json(&rewrite(query, request, Some(&schema_value().to_string())));
    assert_eq!("ok", result["status"], "{result}");
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains("'Invoices'[Net Invoice Value] > 1E3"),
        "expected raw 1E3 token, got:\n{dax}"
    );
    assert!(
        dax.contains("'Invoices'[Net Invoice Value] <= 2.5E+4"),
        "expected raw 2.5E+4 token, got:\n{dax}"
    );
    assert!(
        !dax.contains("1e+3"),
        "must not normalize 1E3 to 1e+3:\n{dax}"
    );
    // Exact stateHash parity with .NET DaxInteract.Core on raw JSON `1E3` / `2.5E+4`.
    assert_eq!(
        "CAE72E31D8F44C7E7A1EA87D26A021B41AEC709B238E2D2B55D8E9BDECF09A4C",
        result["stateHash"]
    );

    // Set predicate with exponent token.
    let set_req = r#"{
        "filters": [{
            "kind": "set",
            "column": { "table": "Invoices", "column": "Net Invoice Value" },
            "values": [1E3, 1e3]
        }]
    }"#;
    let set_res = parse_json(&rewrite(query, set_req, Some(&schema_value().to_string())));
    assert_eq!("ok", set_res["status"], "{set_res}");
    assert!(
        set_res["dax"]
            .as_str()
            .unwrap()
            .contains("TREATAS({ 1E3, 1e3 }, 'Invoices'[Net Invoice Value])"),
        "{}",
        set_res["dax"]
    );
    assert_eq!(
        "071ED7CA481E6299DA3FDC313E4A35624984EF4069FDCF670BDBA8C5F7A920F8",
        set_res["stateHash"]
    );

    // Scalar parameter and datePart raw numeric tokens.
    let scalar_req = r#"{
        "config": { "parameters": { "N": { "kind": "scalar" } } },
        "parameters": { "N": 1E3 }
    }"#;
    let scalar = parse_json(&rewrite(r#"EVALUATE ROW("X", @N)"#, scalar_req, None));
    assert_eq!("degraded", scalar["status"], "{scalar}");
    assert_eq!(r#"EVALUATE ROW("X", 1E3)"#, scalar["dax"]);

    let date_part_req = r#"{
        "filters": [{
            "kind": "datePart",
            "column": { "table": "Invoices", "column": "Billing Date" },
            "part": "year",
            "value": 2E3
        }]
    }"#;
    let dp = parse_json(&rewrite(
        query,
        date_part_req,
        Some(&schema_value().to_string()),
    ));
    assert_eq!("ok", dp["status"], "{dp}");
    assert!(
        dp["dax"]
            .as_str()
            .unwrap()
            .contains("YEAR('Invoices'[Billing Date]) = 2E3"),
        "{}",
        dp["dax"]
    );

    // Anti-spoofing: a user-supplied JSON object with the internal sentinel key is rejected as a scalar.
    let spoof_req = r#"{
        "config": { "parameters": { "N": { "kind": "scalar" } } },
        "parameters": { "N": { "\u0000dax_raw_number": "1E3" } }
    }"#;
    let spoof = parse_json(&rewrite(r#"EVALUATE ROW("X", @N)"#, spoof_req, None));
    assert_eq!("refused", spoof["status"], "{spoof}");
}

#[test]
fn bound_request_observes_release_and_eviction() {
    let registry = PreparedQueryRegistry::new(1);
    let prepare = || {
        parse_json(&registry.prepare_query(Some(KPI), None, None))["handle"]
            .as_i64()
            .unwrap() as i32
    };
    let handle = prepare();
    assert!(
        registry
            .bind_request(handle, r#"{"unknown":true}"#)
            .is_err()
    );
    let bound = registry.bind_request(handle, "{}").unwrap();
    assert_ne!(bound()["status"], "refused");
    assert!(registry.release_query(handle));
    assert!(has_diag(&bound(), "DAXR1003_HANDLE"));

    let evicted = registry.bind_request(prepare(), "{}").unwrap();
    prepare();
    assert!(has_diag(&evicted(), "DAXR1003_HANDLE"));
}

#[test]
fn round2_duplicate_properties_keep_winning_values_and_numeric_spelling() {
    let dax = r#"EVALUATE CALCULATETABLE(ROW("N", @N), TREATAS(@P, 'T'[X]))"#;
    let config = r#"{"parameters":{"P":{"kind":"filterValues","column":{"table":"T","column":"X"}},"N":{"kind":"scalar","default":0}}}"#;
    let registry = PreparedQueryRegistry::default();
    let prepared = parse_json(&registry.prepare_query(Some(dax), Some(config), None));
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    for (duplicate, expected_dax, expected_hash) in [
        (
            r#"{"parameters":{"P":[1,2],"P":[3]}}"#,
            r#"EVALUATE CALCULATETABLE(ROW("N", 0), TREATAS({ 3 }, 'T'[X]))"#,
            "B84FE6C3E9155106BED8FAA40B48D8A8F03C871AD08543A8456ADAFBDA424EE7",
        ),
        (
            r#"{"parameters":{"P":[1],"P":[2,3]}}"#,
            r#"EVALUATE CALCULATETABLE(ROW("N", 0), TREATAS({ 2, 3 }, 'T'[X]))"#,
            "9FC8962A20546FBF3F5B3F421699DD0816BC056F5A8CF669C6B58F0D5B827C6D",
        ),
        (
            r#"{"parameters":{"P":[1,2],"P":[1E3],"N":2E3}}"#,
            r#"EVALUATE CALCULATETABLE(ROW("N", 2E3), TREATAS({ 1E3 }, 'T'[X]))"#,
            "DB19713ED3A3D32EAB253090D1C8521329E0AF57076977238EC96587278DCAE1",
        ),
        (
            r#"{"parameters":{"P":[{"\u0024serde_json::private::RawValue":null},2],"P":[1E3],"N":2E3}}"#,
            r#"EVALUATE CALCULATETABLE(ROW("N", 2E3), TREATAS({ 1E3 }, 'T'[X]))"#,
            "DB19713ED3A3D32EAB253090D1C8521329E0AF57076977238EC96587278DCAE1",
        ),
    ] {
        for result in [
            registry.bind_request(handle, duplicate).unwrap()(),
            parse_json(&registry.rewrite_prepared(handle, duplicate)),
            parse_json(&rewrite(
                dax,
                &format!(r#"{{"config":{config},{}"#, &duplicate[1..]),
                None,
            )),
        ] {
            assert_ne!("refused", result["status"], "{result}");
            assert_eq!(expected_dax, result["dax"], "{duplicate}");
            assert_eq!(expected_hash, result["stateHash"], "{duplicate}");
        }
    }

    let config = r#"{"parameters":{"N":{"kind":"scalar","default":[1,2],"default":1E3},"M":{"kind":"scalar","default":2E3}}}"#;
    let dax = r#"EVALUATE ROW("N", @N, "M", @M)"#;
    let prepared = parse_json(&registry.prepare_query(Some(dax), Some(config), None));
    for result in [
        parse_json(&registry.rewrite_prepared(prepared["handle"].as_i64().unwrap() as i32, "{}")),
        parse_json(&rewrite(dax, &format!(r#"{{"config":{config}}}"#), None)),
    ] {
        assert_eq!(r#"EVALUATE ROW("N", 1E3, "M", 2E3)"#, result["dax"]);
        assert_eq!(
            "91A99CFD6349672CA40169C6A51587E1D4943C66B5CE63E48A2CD563FE0AF100",
            result["stateHash"]
        );
    }
}

#[test]
fn numeric_parameters_map_is_a_contract_error_even_for_preserved_exponents() {
    let dax = r#"EVALUATE ROW("N", @N)"#;
    let registry = PreparedQueryRegistry::default();
    let prepared = parse_json(&registry.prepare_query(Some(dax), None, None));
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    for request in [r#"{"parameters":1000}"#, r#"{"parameters":1E3}"#] {
        for result in [
            parse_json(&rewrite(dax, request, None)),
            parse_json(&registry.rewrite_prepared(handle, request)),
        ] {
            assert_eq!("refused", result["status"], "{result}");
            assert!(has_diag(&result, "DAXR1004_INVALID_REQUEST"), "{result}");
            assert!(result.get("dax").is_none(), "{result}");
        }
    }

    // A caller-owned map with a marker-shaped entry is still a map.
    let request = json!({"parameters":{"\0dax_raw_number":"1E3"}});
    let result = dax_interact_core::rewrite_value(dax, &request, &Value::Null).unwrap();
    assert!(
        has_diag(&result, "DAXR2020_UNBOUND_REQUIRED_PARAMETER"),
        "{result}"
    );
}

#[test]
fn round2_marker_objects_remain_objects_at_string_boundaries() {
    let dax = r#"EVALUATE ROW("N", @N)"#;
    let config = r#"{"parameters":{"N":{"kind":"scalar"}}}"#;
    let registry = PreparedQueryRegistry::default();
    let prepared = parse_json(&registry.prepare_query(Some(dax), Some(config), None));
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    for marker in [
        r#"{"\u0000dax_raw_number":"1E3"}"#,
        r#"{"$serde_json::private::Number":"1E3"}"#,
        r#"{"$serde_json::private::RawValue":"1E3"}"#,
    ] {
        let request = format!(r#"{{"parameters":{{"Unused":[1,2],"Unused":[3],"N":{marker}}}}}"#);
        let defaults =
            format!(r#"{{"parameters":{{"N":{{"kind":"scalar","default":{marker}}}}}}}"#);
        let default_plan = parse_json(&registry.prepare_query(Some(dax), Some(&defaults), None));
        assert!(default_plan["handle"].is_number(), "{default_plan}");
        for result in [
            parse_json(&rewrite(
                dax,
                &format!(r#"{{"config":{config},{}"#, &request[1..]),
                None,
            )),
            parse_json(&registry.rewrite_prepared(handle, &request)),
            parse_json(
                &registry.rewrite_prepared(default_plan["handle"].as_i64().unwrap() as i32, "{}"),
            ),
            parse_json(&rewrite(dax, &format!(r#"{{"config":{defaults}}}"#), None)),
        ] {
            assert_eq!("refused", result["status"], "{marker}: {result}");
            assert!(has_diag(&result, "DAXR2001_INVALID_REQUEST"), "{result}");
            assert!(result.get("dax").is_none(), "{result}");
        }
    }
}

#[test]
fn round2_marker_objects_remain_objects_at_value_boundary() {
    let dax = r#"EVALUATE ROW("N", @N)"#;
    for key in [
        "\0dax_raw_number",
        "$serde_json::private::Number",
        "$serde_json::private::RawValue",
    ] {
        let mut object = serde_json::Map::new();
        object.insert(key.into(), json!("1E3"));
        let marker = Value::Object(object);
        for request in [
            json!({
                "config":{"parameters":{"N":{"kind":"scalar"}}},
                "parameters":{"N":marker}
            }),
            json!({"config":{"parameters":{"N":{"kind":"scalar","default":marker}}}}),
        ] {
            let result = dax_interact_core::rewrite_value(dax, &request, &Value::Null).unwrap();
            assert_eq!("refused", result["status"], "{key}: {result}");
            assert!(has_diag(&result, "DAXR2001_INVALID_REQUEST"), "{result}");
            assert!(result.get("dax").is_none(), "{result}");
        }
    }
    for (number, literal) in [(json!(1000), "1000"), (parse_json("1E3"), "1e+3")] {
        let request = json!({
            "config":{"parameters":{"N":{"kind":"scalar"}}},
            "parameters":{"N":number}
        });
        let result = dax_interact_core::rewrite_value(dax, &request, &Value::Null).unwrap();
        assert_eq!(format!(r#"EVALUATE ROW("N", {literal})"#), result["dax"]);
    }
}

#[test]
fn round2_greek_iota_subscript_uses_simple_case_mapping() {
    for (lower, upper) in [
        ("ᾀ", "ᾈ"),
        ("ᾇ", "ᾏ"),
        ("ᾐ", "ᾘ"),
        ("ᾗ", "ᾟ"),
        ("ᾠ", "ᾨ"),
        ("ᾧ", "ᾯ"),
        ("ᾳ", "ᾼ"),
        ("ῃ", "ῌ"),
        ("ῳ", "ῼ"),
    ] {
        let schema = json!({
            "tables":[{"name":lower}],
            "columns":[{"table":lower,"name":lower,"dataType":"int64"}],
            "relationships":[],
            "measures":[]
        });
        let result = run_rewrite(
            &format!("EVALUATE VALUES('{upper}'[{upper}])"),
            &json!({"filters":[{
                "kind":"set", "column":{"table":upper,"column":upper}, "values":[1]
            }]}),
            Some(&schema),
        );
        assert_eq!("ok", result["status"], "{lower}/{upper}: {result}");
        assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
    }
}
