mod common;

use common::*;
use serde_json::json;

#[test]
fn local_count_filters_its_precomputed_table() {
    let query = concat!(
        "EVALUATE VAR typesSeen = VALUES('Account'[Account Type])\n",
        "RETURN SELECTCOLUMNS(VAR n = COUNTROWS(typesSeen) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), \"K\", 'Account'[Key])"
    );
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains(
        "VAR typesSeen = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))"
    ));
    assert!(dax.contains("VAR n = CALCULATE(COUNTROWS(typesSeen), KEEPFILTERS(__ix_f1))"));
}

#[test]
fn local_count_cannot_highlight_shared_query_table() {
    let query = concat!(
        "EVALUATE VAR rows = VALUES('Account'[Key])\n",
        "VAR result = VAR n = COUNTROWS(rows) RETURN TOPN(n, rows, 'Account'[Key], ASC)\n",
        "RETURN ADDCOLUMNS(result, \"Sales\", [Net sales EUR])"
    );
    let result = run_rewrite(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        Some(&schema_value()),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag_with_hint(
        &result,
        "DAXR2004_AMBIGUOUS_FILTER_TARGET",
        "Use a separate table VAR for the TOPN count."
    ));
}

#[test]
fn local_count_in_table_variable_gets_ordinary_filters() {
    let query = concat!(
        "EVALUATE VAR result = VAR n = COUNTROWS(VALUES('Account'[Account Type]))\n",
        "    RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)\n",
        "RETURN result"
    );
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR n = CALCULATE(COUNTROWS(VALUES('Account'[Account Type])), KEEPFILTERS(__ix_f1))")
    );
}

#[test]
fn extracted_count_gets_ordinary_filters_but_not_highlights() {
    for count in [
        "IF(HASONEVALUE('Account'[Account Type]), 1, 10)",
        "SELECTEDVALUE('Account'[Key], 10)",
        "SWITCH(TRUE(), ISFILTERED('Account'[Key]), 1, 10)",
    ] {
        let query = format!(
            "EVALUATE VAR n = {count} RETURN TOPN(n, ADDCOLUMNS(VALUES('Account'[Key]), \"Sales\", [Net sales EUR]), 'Account'[Key], ASC)"
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))"))
        );
        let highlighted = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        );
        assert!(
            highlighted["highlightDax"]
                .as_str()
                .unwrap()
                .contains(&format!(
                    "VAR n = {count} RETURN TOPN(n, CALCULATETABLE(ADDCOLUMNS("
                ))
        );
    }
}

#[test]
fn authored_filter_table_is_not_wrapped_as_a_context_sensitive_scalar() {
    let query =
        "EVALUATE VAR f = ALL('Account'[Account Type]) RETURN SUMMARIZECOLUMNS('Account'[Key], f)";
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains(
        "VAR f = ALL('Account'[Account Type]) RETURN SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(f), KEEPFILTERS("
    ));
}

#[test]
fn calculate_table_inspects_local_count_and_prunes_redundant_return_site() {
    let query = "EVALUATE ADDCOLUMNS(CALCULATETABLE(VAR n = COUNTROWS(VALUES('Account'[Account Type])) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)), \"Sales\", [Net sales EUR])";
    let result = run_rewrite(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        Some(&schema_value()),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag_with_hint(
        &result,
        "DAXR2004_AMBIGUOUS_FILTER_TARGET",
        "Extract the TOPN count into a query-level VAR."
    ));
    let simple = "EVALUATE CALCULATETABLE((VAR n = 1 RETURN (VALUES('Account'[Key]))))";
    let filtered = success(simple, &account_request(), None);
    assert_eq!(1, filtered["appliedStrategy"]["injectedSites"]);
    assert!(
        filtered["dax"]
            .as_str()
            .unwrap()
            .contains("RETURN (VALUES('Account'[Key]))), KEEPFILTERS(")
    );
}

#[test]
fn disconnected_count_does_not_block_highlight() {
    let query = r#"EVALUATE ADDCOLUMNS(TOPN(IF(HASONEVALUE('Product Type'[Type]), 1, 10), VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])"#;
    for mode in ["dualQuery", "highlightOnly"] {
        let req = json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": mode });
        let result = success(query, &req, None);
        let dax = result["highlightDax"]
            .as_str()
            .or_else(|| result["dax"].as_str())
            .unwrap();
        assert!(dax.contains("CALCULATETABLE(ADDCOLUMNS(TOPN(IF(HASONEVALUE('Product Type'[Type]), 1, 10), CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))"));
        let reachable = json!({
            "highlightOutputs": [{"name":"Sales"}], "highlights": [{
                "kind": "set",
                "column": { "table": "Product Type", "column": "Type" },
                "values": ["Parts"]
            }],
            "highlightMode": mode
        });
        assert!(has_diag(
            &run_rewrite(query, &reachable, Some(&schema_value())),
            "DAXR2004_AMBIGUOUS_FILTER_TARGET"
        ));
    }
}

#[test]
fn top_count_only_table_keeps_baseline_rows() {
    let query = concat!(
        "EVALUATE VAR typesSeen = VALUES('Account'[Account Type])\n",
        "VAR n = COUNTROWS(typesSeen)\n",
        "RETURN ADDCOLUMNS(TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])"
    );
    for mode in ["dualQuery", "highlightOnly"] {
        let result = success(
            query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": mode }),
            None,
        );
        let dax = result["highlightDax"]
            .as_str()
            .or_else(|| result["dax"].as_str())
            .unwrap();
        assert!(dax.contains("VAR typesSeen = VALUES('Account'[Account Type])"));
        assert!(dax.contains("VAR n = COUNTROWS(typesSeen)"));
        assert!(
            dax.contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))")
        );
        let filtered = success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(filtered.contains(
            "VAR typesSeen = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS("
        ));
        assert!(filtered.contains("VAR n = CALCULATE(COUNTROWS(typesSeen), KEEPFILTERS("));
    }
}

#[test]
fn shared_top_count_table_cannot_be_highlighted() {
    let query = concat!(
        "EVALUATE VAR rows = VALUES('Account'[Key])\n",
        "VAR n = COUNTROWS(rows)\n",
        "RETURN ADDCOLUMNS(TOPN(n, rows, 'Account'[Key], ASC), \"Sales\", [Net sales EUR])"
    );
    for mode in ["dualQuery", "highlightOnly"] {
        let result = run_rewrite(
            query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": mode }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag_with_hint(
            &result,
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
            "Use a separate table VAR for the TOPN count."
        ));
        assert!(
            success(query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("VAR rows = CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(")
        );
    }
}

#[test]
fn context_sensitive_count_rejects_enclosing_highlight_but_allows_pairs() {
    for count in [
        "IF(HASONEVALUE('Account'[Account Type]), 1, 10)",
        "IF(ISFILTERED('Account'[Account Type]), 1, 10)",
        "IF(ISCROSSFILTERED('Account'[Account Type]), 1, 10)",
        "SELECTEDVALUE('Account'[Key], 10)",
    ] {
        let query = format!(
            r#"EVALUATE ADDCOLUMNS(TOPN({count}, VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])"#
        );
        let result = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
        let paired = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
            None,
        );
        let p_dax = paired["dax"].as_str().unwrap();
        assert!(p_dax.contains(&format!("TOPN({count}, VALUES(")));
        assert!(p_dax.contains(r#""__hl_Sales", CALCULATE([Net sales EUR], KEEPFILTERS("#));
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("TOPN(CALCULATE({count}, KEEPFILTERS("))
        );
    }
}

#[test]
fn local_count_inside_projection_is_not_isolated_from_highlights() {
    for declaration in [
        "VAR n = COUNTROWS(VALUES('Account'[Account Type]))",
        "VAR sizeValue = COUNTROWS(VALUES('Account'[Account Type])) VAR n = sizeValue",
    ] {
        let query = format!(
            r#"EVALUATE SELECTCOLUMNS({declaration} RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key], "Sales", [Net sales EUR])"#
        );
        let result = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag_with_hint(
            &result,
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
            "Extract the TOPN count into a query-level VAR."
        ));
    }
}

#[test]
fn local_constant_count_is_not_a_context_sensitive_table_reference() {
    let query = r#"EVALUATE ADDCOLUMNS(VAR n = 2 + 3 RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])"#;
    let result = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    );
    assert!(
        result["highlightDax"]
            .as_str()
            .unwrap()
            .contains("VAR n = 2 + 3 RETURN TOPN(n, CALCULATETABLE(")
    );
}

#[test]
fn enclosing_highlight_requires_extracted_top_count() {
    let count = "COUNTROWS(VALUES('Account'[Account Type]))";
    let query = r#"EVALUATE SELECTCOLUMNS(TOPN(COUNTROWS(VALUES('Account'[Account Type])), VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key], "Sales", [Net sales EUR])"#;
    for mode in ["dualQuery", "highlightOnly"] {
        let req = json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": mode });
        let refused = run_rewrite(query, &req, Some(&schema_value()));
        assert!(refused["dax"].is_null());
        assert!(has_diag_with_hint(
            &refused,
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
            "Extract the TOPN count into a query-level VAR."
        ));
        let extracted = query
            .replace(count, "n")
            .replace("EVALUATE", &format!("EVALUATE VAR n = {count} RETURN"));
        let result = success(&extracted, &req, None);
        let dax = result["highlightDax"]
            .as_str()
            .or_else(|| result["dax"].as_str())
            .unwrap();
        assert!(dax.contains(&format!("VAR n = {count} RETURN")));
        assert!(
            dax.contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))")
        );
        assert!(
            success(query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("TOPN(CALCULATE({count}, KEEPFILTERS("))
        );
    }
}

#[test]
fn inline_top_count_is_filtered_but_not_highlighted() {
    let query = "EVALUATE TOPN(COUNTROWS(VALUES('Account'[Account Type])), ADDCOLUMNS(VALUES('Account'[Key]), \"Sales\", [Net sales EUR]), 'Account'[Key], ASC)";
    let filtered = success(query, &account_request(), None);
    assert!(
        filtered["dax"]
            .as_str()
            .unwrap()
            .contains("TOPN(CALCULATE(COUNTROWS(VALUES('Account'[Account Type])), KEEPFILTERS(__ix_f1)), CALCULATETABLE(")
    );
    let highlighted = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    );
    assert!(
        highlighted["highlightDax"]
            .as_str()
            .unwrap()
            .contains("TOPN(COUNTROWS(VALUES('Account'[Account Type])), CALCULATETABLE(ADDCOLUMNS(CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))")
    );
}

#[test]
fn parenthesized_filter_keeps_original_span_and_nested_override_guard() {
    let prefix = "EVALUATE VAR f = (TREATAS({1, 2}, 'Account'[Key])) RETURN ";
    let grouped = "SUMMARIZECOLUMNS('Account'[Key], (f))";
    let dax = success(&format!("{prefix}{grouped}"), &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS((f)), KEEPFILTERS("));
    for filter in ["f", "(f)"] {
        let nested = format!(
            "{prefix}CALCULATETABLE(SUMMARIZECOLUMNS('Account'[Key], {filter}), TREATAS({{2}}, 'Account'[Key]))"
        );
        let result = run_rewrite(&nested, &account_request(), Some(&schema_value()));
        assert!(result["dax"].is_null());
        assert!(
            diagnostics(&result)
                .iter()
                .any(|d| { d["message"] == "Cannot safely change nested overriding filter." })
        );
    }
}

#[test]
fn parenthesized_filter_reference_is_not_a_row_source() {
    let query =
        "EVALUATE VAR f = TREATAS({1, 2}, 'Account'[Key]) RETURN CALCULATETABLE(Invoices, (f))";
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(Invoices, (f), KEEPFILTERS(")
    );
}

#[test]
fn inline_treat_as_ignore_hint_leaves_only_outer_injection() {
    let query = concat!(
        "EVALUATE ADDCOLUMNS(\n",
        "    -- @dax-interact: ignore-filters\n",
        "    TREATAS({1, 2}, 'Account'[Key]), \"A\", [Net sales EUR])"
    );
    let result = success(query, &account_request(), None);
    assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("CALCULATETABLE(ADDCOLUMNS("));
    assert!(
        out.contains(r#"TREATAS({1, 2}, 'Account'[Key]), "A", [Net sales EUR]), KEEPFILTERS("#)
    );
}

#[test]
fn replaced_rank_cannot_make_an_unrelated_date_table_filterable() {
    let query = concat!(
        "EVALUATE DISTINCT(FILTER(TOPN(5, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC), NOT ISBLANK('Trend Date'[Month Start])))\n",
        "ORDER BY [Net sales EUR] DESC"
    );
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
    let result = run_rewrite(query, &req, Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    let qualified = run_rewrite(
        &query.replace("[Net sales EUR]", "'Invoices'[Net sales EUR]"),
        &req,
        Some(&schema_value()),
    );
    assert!(has_diag(&qualified, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATE([Net sales EUR], KEEPFILTERS(")
    );
    let live = success(
        &query.replace(
            "NOT ISBLANK('Trend Date'[Month Start])",
            "[Invoiced EUR] > 0",
        ),
        &req,
        None,
    );
    let l_dax = live["dax"].as_str().unwrap();
    assert!(l_dax.contains("CALCULATETABLE(DISTINCT(FILTER("));
    assert!(l_dax.contains("[Invoiced EUR] > 0)), KEEPFILTERS("));
    assert!(!l_dax.contains("[Net sales EUR]"));
}

#[test]
fn inline_treat_as_row_source_requires_an_explicit_target() {
    for output in [
        "DISTINCT(FILTER(TREATAS({1, 2}, 'Account'[Key]), 'Account'[Key] > 0))",
        r#"ADDCOLUMNS(TREATAS({1, 2}, 'Account'[Key]), "A", [Net sales EUR])"#,
    ] {
        let result = run_rewrite(
            &format!("EVALUATE {output}"),
            &account_request(),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn unknown_grouping_or_join_input_cannot_be_partially_highlighted() {
    for output in [
        r#"SUMMARIZE(UNION(ROW("A", [Net sales EUR]), ROW("A", [Invoiced EUR])), [A], "B", [Net quantity])"#,
        r#"NATURALLEFTOUTERJOIN(DISTINCT(UNION(ROW("A", [Net sales EUR]), ROW("A", [Invoiced EUR]))), ROW("A", 1, "B", [Net quantity]))"#,
    ] {
        let query = format!("EVALUATE {output}");
        let result = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
            None,
        );
        assert_eq!("dualQuery", result["appliedStrategy"]["highlightMode"]);
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains("KEEPFILTERS(__ix_hl1)")
        );
        assert!(!result["dax"].as_str().unwrap().contains("__hl_B"));
    }
}

#[test]
fn trend_filter_input_matches_inline_placement() {
    let bounds =
        "EVALUATE\nVAR WindowStart = [Trend start month]\nVAR WindowEnd = [Trend end month]\n";
    let grain = "FILTER(SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start]), 'Trend Date'[Month Start] >= WindowStart && 'Trend Date'[Month Start] <= WindowEnd)";
    let projections = concat!(
        "\"Sales\", [Trend Net sales EUR], \"Budget\", [Trend Budget EUR], ",
        "\"ReturnsPct\", [Trend Returns & warranty %], \"OTD\", [Trend On-time delivery %]\n",
        ")\nORDER BY 'Trend Date'[Month Start] ASC"
    );
    let inline = format!("{bounds}RETURN ADDCOLUMNS({grain},\n    {projections}");
    let schema = schema_value();
    let reference = run_analyze(&inline, None, Some(&schema));
    assert_eq!("Canonical", reference["tier"]);
    assert_eq!(true, reference["capabilities"]["singleQueryHighlight"]);
    for name in ["Grain", "__otherName"] {
        let bound =
            format!("{bounds}VAR {name} = {grain}\nRETURN ADDCOLUMNS({name},\n    {projections}");
        let analysis = run_analyze(&bound, None, Some(&schema));
        assert_eq!("Canonical", analysis["tier"], "{analysis}");
        assert_eq!(reference["capabilities"], analysis["capabilities"]);
        assert_eq!(reference["outputColumns"], analysis["outputColumns"]);
        for (request, sites) in [
            (account_request(), 3),
            (json!({"filters": [date_filter()]}), 4),
        ] {
            let expected = success(&inline, &request, Some(&schema));
            let result = success(&bound, &request, Some(&schema));
            assert_eq!(sites, result["appliedStrategy"]["injectedSites"]);
            let dax = result["dax"].as_str().unwrap();
            let (prefix, rest) = dax.split_once(&format!("VAR {name} = ")).unwrap();
            let (definition, tail) = rest.split_once("\nRETURN ").unwrap();
            assert!(definition.starts_with("FILTER(SUMMARIZECOLUMNS("));
            let expanded = tail.replace(
                &format!("ADDCOLUMNS({name},"),
                &format!("ADDCOLUMNS({definition},"),
            );
            assert_eq!(expected["dax"], format!("{prefix}RETURN {expanded}"));
        }
        let dual = success(
            &bound,
            &json!({"highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery"}),
            Some(&schema),
        );
        let highlight = dual["highlightDax"].as_str().unwrap();
        assert!(highlight.starts_with("DEFINE"));
        assert!(highlight.contains(&format!(
            "{bounds}VAR {name} = {grain}\nRETURN CALCULATETABLE(ADDCOLUMNS("
        )));
    }
}

#[test]
fn reused_filter_is_materialized_once_before_consumers_reset_context() {
    let query = concat!(
        "EVALUATE VAR g = FILTER(VALUES('Account'[Key]), 'Account'[Key] > 0)\n",
        "VAR aliasG = (g)\n",
        "RETURN ADDCOLUMNS(aliasG, \"N\", CALCULATE(COUNTROWS(g), REMOVEFILTERS('Account')), ",
        "\"M\", COUNTROWS(CALCULATETABLE(aliasG, REMOVEFILTERS())))"
    );
    let result = success(query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert_eq!(2, result["appliedStrategy"]["injectedSites"]);
    assert_eq!(1, dax.matches("FILTER(").count());
    assert_eq!(2, dax.matches("KEEPFILTERS(__ix_f1)").count());
    assert!(dax.contains("VAR g = FILTER(CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), 'Account'[Key] > 0)"));
    assert!(dax.contains("VAR aliasG = (g)\nRETURN CALCULATETABLE(ADDCOLUMNS(aliasG,"));
    assert!(dax.contains("CALCULATE(COUNTROWS(g), REMOVEFILTERS('Account'))"));
    assert!(dax.contains("COUNTROWS(CALCULATETABLE(aliasG, REMOVEFILTERS()))"));
    assert_eq!(
        false,
        run_analyze(query, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
    );
}

#[test]
fn materialized_filter_does_not_inherit_context_from_addcolumns() {
    for (grain, placement) in [
        (
            "FILTER(Invoices, 'Invoices'[Net Invoice Value] > 0)",
            "VAR g = FILTER(CALCULATETABLE(Invoices, KEEPFILTERS(__ix_f1)),",
        ),
        (
            "FILTER(VALUES('Trend Date'[Month Start]), [Net sales EUR] > 0)",
            "VAR g = CALCULATETABLE(FILTER(VALUES('Trend Date'[Month Start]), [Net sales EUR] > 0), KEEPFILTERS(__ix_f1))",
        ),
    ] {
        let query =
            format!("EVALUATE VAR g = {grain} RETURN ADDCOLUMNS(g, \"Sales\", [Net sales EUR])");
        let result = success(&query, &account_request(), None);
        assert!(
            result["dax"].as_str().unwrap().contains(placement),
            "{result}"
        );
    }
}

#[test]
fn filter_input_uses_lexical_declaration_not_spelling() {
    let query = concat!(
        "DEFINE VAR g = FILTER(VALUES('Account'[Account Type]), TRUE())\n",
        "EVALUATE VAR g = FILTER(VALUES('Account'[Key]), TRUE())\n",
        "RETURN ADDCOLUMNS(G, \"N\", COUNTROWS(g))"
    );
    let result = success(query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(dax.contains("VAR g = FILTER(VALUES('Account'[Account Type]), TRUE())"));
    assert!(dax.contains(
        "VAR g = FILTER(CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), TRUE())"
    ));
}

const RESET_GROUPS: &str =
    "SUMMARIZECOLUMNS('Account'[Key], 'Trend Date'[Year Month], \"S\", [Net sales EUR])";

const LOCAL_ROW: &str = r#"VAR n = [Net sales EUR] RETURN ROW("N", n)"#;

#[test]
fn inline_reset_applies_before_local_and_direct_scalar_evaluation() {
    let schema = schema_value();
    let account = r#"KEEPFILTERS(TREATAS({ "Key Account" }, 'Account'[Account Type]))"#;
    let nested = format!("CALCULATETABLE({LOCAL_ROW}, REMOVEFILTERS('Trend Date'))");
    for input in [LOCAL_ROW, r#"ROW("N", [Net sales EUR])"#, &nested] {
        for reset in [
            "REMOVEFILTERS('Account')",
            "ALL('Account'[Account Type])",
            "REMOVEFILTERS()",
        ] {
            let calculation = format!("CALCULATETABLE({input}, {reset})");
            let result = success(
                &format!("EVALUATE {calculation}"),
                &account_request(),
                Some(&schema),
            );
            assert_eq!(
                format!("EVALUATE CALCULATETABLE({calculation}, {account})"),
                result["dax"]
            );
        }
    }
}

fn assert_external_account_filter(calculation: &str) {
    let result = success(
        &format!("EVALUATE {calculation}"),
        &account_request(),
        Some(&schema_value()),
    );
    assert_eq!(
        format!(
            r#"EVALUATE CALCULATETABLE({calculation}, KEEPFILTERS(TREATAS({{ "Key Account" }}, 'Account'[Account Type])))"#
        ),
        result["dax"]
    );
}

#[test]
fn inline_reset_keeps_grouping_for_constant_locals() {
    for (inline, local) in [
        (
            r#"SUMMARIZECOLUMNS('Account'[Key], "N", 1)"#,
            r#"VAR n = 1 RETURN SUMMARIZECOLUMNS('Account'[Key], "N", n)"#,
        ),
        (
            "TOPN(1, SUMMARIZECOLUMNS('Account'[Key]), 'Account'[Key], ASC)",
            "VAR n = 1 RETURN TOPN(n, SUMMARIZECOLUMNS('Account'[Key]), 'Account'[Key], ASC)",
        ),
        (
            "TOPN(MIN(1, 2), SUMMARIZECOLUMNS('Account'[Key]), 'Account'[Key], ASC)",
            r#"VAR n = MAX(1, 2) RETURN SUMMARIZECOLUMNS('Account'[Key], "N", n)"#,
        ),
        (
            r#"SUMMARIZECOLUMNS('Account'[Key], "N", COUNTROWS({1, 2}))"#,
            r#"VAR n = COUNTROWS({1, 2}) RETURN SUMMARIZECOLUMNS('Account'[Key], "N", n)"#,
        ),
    ] {
        for input in [inline, local] {
            let query = format!("EVALUATE CALCULATETABLE({input}, REMOVEFILTERS('Account'))");
            assert_placement(
                &query,
                &account_request(),
                "SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(",
            );
        }
    }
}

#[test]
fn inline_reset_covers_inline_topn_counts_and_ranks() {
    for (binding, count, rank) in [
        (
            "",
            "COUNTROWS(VALUES('Account'[Account Type]))",
            "'Account'[Key]",
        ),
        ("", "5", "[Net sales EUR]"),
        ("VAR n = [Net sales EUR] RETURN ", "5", "n"),
        ("", "5", "ISFILTERED('Account'[Account Type])"),
    ] {
        assert_external_account_filter(&format!(
            "CALCULATETABLE({binding}TOPN({count}, VALUES('Account'[Key]), {rank}, ASC), REMOVEFILTERS('Account'))"
        ));
    }
}

#[test]
fn inline_reset_distinguishes_input_alias_from_output_label() {
    let renamed = r#"EVALUATE CALCULATETABLE(SELECTCOLUMNS(SUMMARIZECOLUMNS('Account'[Key], "Net sales EUR", [Net sales EUR]), "Sales", [Net sales EUR]), REMOVEFILTERS('Account'))"#;
    let row = r#"CALCULATETABLE(ROW("Net sales EUR", [Net sales EUR]), REMOVEFILTERS('Account'))"#;
    for schema in [Some(&schema_value()), None] {
        let result = run_rewrite(renamed, &account_request(), schema);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS("),
            "{result}"
        );
        let result = run_rewrite(&format!("EVALUATE {row}"), &account_request(), schema);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .starts_with(&format!("EVALUATE CALCULATETABLE({row}, KEEPFILTERS(")),
            "{result}"
        );
    }
}

#[test]
fn inline_reset_preserves_earlier_measures_and_iterator_columns_without_schema() {
    let query = r#"EVALUATE VAR earlier = [Net sales EUR] RETURN CALCULATETABLE(ROW("Net sales EUR", [Net sales EUR], "Before", earlier), REMOVEFILTERS('Account'))"#;
    let result = run_rewrite(query, &account_request(), None);
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains("VAR earlier = CALCULATE([Net sales EUR], KEEPFILTERS("),
        "{result}"
    );
    for input in [
        r#"GENERATE(VALUES('Account'[Key]), SELECTCOLUMNS({(1, 2)}, "Y", [Value2]))"#,
        r#"SELECTCOLUMNS(SUMMARIZECOLUMNS('Account'[Key]), "K", [Key])"#,
        r#"GENERATE(SUMMARIZECOLUMNS('Account'[Key], "S", 1), ROW("Copy", [S]))"#,
        r#"GENERATE(VALUES('Account'[Key]), ADDCOLUMNS(GENERATESERIES(1, 3), "Twice", [Value] * 2))"#,
        r#"GENERATE(VALUES('Account'[Key]), TOPN(2, GENERATESERIES(1, 5), [Value], DESC))"#,
    ] {
        let query = format!("EVALUATE CALCULATETABLE({input}, REMOVEFILTERS('Account'))");
        let result = run_rewrite(&query, &account_request(), None);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains("REMOVEFILTERS('Account'), KEEPFILTERS("),
            "{result}"
        );
    }
}

#[test]
fn inline_reset_uses_lexical_measure_names_in_bound_calculations() {
    for (query, expected) in [
        (
            r#"EVALUATE VAR result = CALCULATETABLE(ROW("Net sales EUR", [Net sales EUR]), REMOVEFILTERS('Account')) RETURN result"#,
            "REMOVEFILTERS('Account')), KEEPFILTERS(",
        ),
        (
            r#"EVALUATE VAR result = VAR n = [Invoice line count] RETURN CALCULATETABLE(TOPN(n, SUMMARIZECOLUMNS('Account'[Key], "Invoice line count", 1), 'Account'[Key], ASC), REMOVEFILTERS('Account')) RETURN result"#,
            "VAR n = CALCULATE([Invoice line count], KEEPFILTERS(",
        ),
    ] {
        let result = run_rewrite(query, &account_request(), None);
        assert!(
            result["dax"]
                .as_str()
                .is_some_and(|dax| dax.contains(expected)),
            "{result}"
        );
    }
}

#[test]
fn inline_reset_scopes_filter_predicate_like_its_local_form() {
    for (binding, predicate) in [
        ("", "ISFILTERED('Account'[Account Type])"),
        ("VAR n = ISFILTERED('Account'[Account Type]) RETURN ", "n"),
    ] {
        assert_external_account_filter(&format!(
            r#"CALCULATETABLE({binding}ADDCOLUMNS(FILTER(VALUES('Account'[Key]), {predicate}), "N", 1), REMOVEFILTERS('Account'))"#
        ));
    }
}

#[test]
fn inline_reset_expands_only_table_targets_along_lookup_paths() {
    assert_external_account_filter(&format!(
        "CALCULATETABLE({LOCAL_ROW}, REMOVEFILTERS('Invoices'))"
    ));
    for reset in [
        "REMOVEFILTERS('Invoices'[Customer Key])",
        "ALLEXCEPT('Invoices', 'Account'[Account Type])",
    ] {
        let query = format!("EVALUATE CALCULATETABLE({LOCAL_ROW}, {reset})");
        assert_placement(
            &query,
            &account_request(),
            "VAR n = CALCULATE([Net sales EUR], KEEPFILTERS(",
        );
    }
    let mut schema = schema_value();
    let relationship = schema["relationships"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["toTable"] == "Account")
        .unwrap();
    relationship["isActive"] = json!(false);
    let query = format!("EVALUATE CALCULATETABLE({LOCAL_ROW}, REMOVEFILTERS('Invoices'))");
    let result = success(&query, &account_request(), Some(&schema));
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains("VAR n = CALCULATE([Net sales EUR], KEEPFILTERS("),
        "{result}"
    );
}

#[test]
fn inline_reset_scopes_rank_synthesized_from_outer_projection() {
    let query = r#"EVALUATE ADDCOLUMNS(CALCULATETABLE(TOPN(5, VALUES('Account'[Key]), 'Account'[Key], ASC), REMOVEFILTERS('Account')), "Sales", [Net sales EUR])"#;
    let mut request = account_request();
    request["orderBy"] = json!([{ "alias": "Sales", "direction": "desc" }]);
    assert_placement(
        query,
        &request,
        "CALCULATETABLE(CALCULATETABLE(TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC), REMOVEFILTERS('Account')), KEEPFILTERS(",
    );
    assert_placement(
        query,
        &account_request(),
        "REMOVEFILTERS('Account'), KEEPFILTERS(",
    );
    let replaced = query.replace("'Account'[Key], ASC", "[Net sales EUR], DESC");
    request["orderBy"] = json!([{ "column": { "table": "Account", "column": "Key" } }]);
    let local = "EVALUATE CALCULATETABLE(VAR n = [Net sales EUR] RETURN TOPN(5, SUMMARIZECOLUMNS('Account'[Key]), n, DESC), REMOVEFILTERS('Account'))";
    assert_placement(
        local,
        &request,
        "SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(",
    );
    assert_placement(
        &replaced,
        &request,
        "REMOVEFILTERS('Account'), KEEPFILTERS(",
    );
}

#[test]
fn inline_reset_covers_local_topn_counts() {
    let count = "COUNTROWS(VALUES('Account'[Account Type]))";
    let top = "TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)";
    assert_external_account_filter(&format!(
        "CALCULATETABLE(VAR n = {count} RETURN {top}, REMOVEFILTERS('Account'))"
    ));

    let query = format!(
        "EVALUATE VAR result = VAR n = {count} RETURN CALCULATETABLE({top}, REMOVEFILTERS('Account')) RETURN result"
    );
    let result = success(&query, &account_request(), Some(&schema_value()));
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains(&format!("VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))")),
        "{dax}"
    );
    assert!(
        dax.contains("REMOVEFILTERS('Account'), KEEPFILTERS(__ix_f1))"),
        "{dax}"
    );
}

#[test]
fn inline_reset_covers_scalar_projections_in_either_operand() {
    assert_external_account_filter(
        r#"CALCULATETABLE(NATURALINNERJOIN(ROW("K", 1), ROW("K", 1, "N", [Net sales EUR])), REMOVEFILTERS('Account'))"#,
    );
    let keys = "VALUES('Account'[Key])";
    for (operator, projection) in [
        (
            "NATURALINNERJOIN",
            r#"ADDCOLUMNS(VALUES('Account'[Key]), "N", [Net sales EUR])"#,
        ),
        (
            "NATURALLEFTOUTERJOIN",
            r#"ADDCOLUMNS(VALUES('Account'[Key]), "N", [Net sales EUR])"#,
        ),
        ("GENERATE", r#"ROW("N", [Net sales EUR])"#),
        ("GENERATEALL", r#"ROW("N", [Net sales EUR])"#),
    ] {
        let local = format!(
            "VAR n = [Net sales EUR] RETURN {}",
            projection.replace("[Net sales EUR]", "n")
        );
        for operand in [projection, &local] {
            for (left, right) in [(keys, operand), (operand, keys)] {
                assert_external_account_filter(&format!(
                    "CALCULATETABLE({operator}({left}, {right}), REMOVEFILTERS('Account'))"
                ));
            }
        }
    }
}

#[test]
fn inline_reset_stops_at_earlier_operands_and_direct_groups() {
    let query = r#"EVALUATE VAR earlier = ROW("N", [Net sales EUR]) RETURN CALCULATETABLE(GENERATE(SUMMARIZECOLUMNS('Account'[Key]), earlier), REMOVEFILTERS('Account'))"#;
    let result = success(query, &account_request(), Some(&schema_value()));
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains(
            r#"VAR earlier = CALCULATETABLE(ROW("N", [Net sales EUR]), KEEPFILTERS(__ix_f1))"#
        ),
        "{dax}"
    );
    assert!(
        dax.ends_with("REMOVEFILTERS('Account'), KEEPFILTERS(__ix_f1))"),
        "{dax}"
    );
}

#[test]
fn inline_reset_keeps_dynamic_topn_filters_scoped_to_the_rank() {
    let query = r#"EVALUATE CALCULATETABLE(ADDCOLUMNS(TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC), "Sales", [Net sales EUR]), REMOVEFILTERS('Account'))"#;
    let mut request = account_request();
    request["orderBy"] = json!([{ "alias": "Sales", "direction": "desc" }]);
    let result = success(query, &request, None);
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains("TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC)"),
        "{dax}"
    );
    assert_eq!(1, dax.matches("KEEPFILTERS(").count(), "{dax}");

    request["filters"] = json!([account_filters()[0], date_filter()]);
    let result = success(query, &request, None);
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains("VAR __ix_f1 = TREATAS({ \"2026-01\" }, 'Trend Date'[Year Month])"),
        "{dax}"
    );
    assert!(
        dax.contains("CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC"),
        "{dax}"
    );
}

#[test]
fn inline_reset_preserves_grouping_through_a_rename() {
    let query = format!(
        r#"EVALUATE CALCULATETABLE(SELECTCOLUMNS({RESET_GROUPS}, "K", 'Account'[Key], "S", [S]), REMOVEFILTERS('Account'))"#
    );
    for result in [
        success(&query, &account_request(), None),
        run_rewrite(&query, &account_request(), None),
    ] {
        let dax = result["dax"].as_str().unwrap();
        assert!(
            dax.contains(r#"KEEPFILTERS(__ix_f1), "S", [Net sales EUR]"#),
            "{dax}"
        );
        assert!(
            dax.ends_with("REMOVEFILTERS('Account'), KEEPFILTERS(__ix_f1))"),
            "{dax}"
        );
    }
}

#[test]
fn inline_reset_follows_scalar_projections_beneath_group_only_summarize() {
    let scalar = "ISFILTERED('Account'[Account Type])";
    for (binding, value) in [
        (format!("VAR n = {scalar} RETURN "), "n"),
        (String::new(), scalar),
    ] {
        assert_external_account_filter(&format!(
            r#"CALCULATETABLE({binding}SUMMARIZE(FILTER(ADDCOLUMNS(VALUES('Account'[Key]), "N", {value}), [N]), 'Account'[Key]), REMOVEFILTERS('Account'))"#
        ));
    }
}

#[test]
fn inline_reset_excludes_only_matching_selections_from_local_scalar_sites() {
    let schema = schema_value();
    for modifier in ["", ", REMOVEFILTERS('Trend Date')", ", ALL('Account'[Key])"] {
        let query = format!("EVALUATE CALCULATETABLE({LOCAL_ROW}{modifier})");
        let result = success(&query, &account_request(), Some(&schema));
        let dax = result["dax"].as_str().unwrap();
        assert!(
            dax.contains("VAR n = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))"),
            "{dax}"
        );
        assert!(
            dax.ends_with(&format!(
                "RETURN ROW(\"N\", n){modifier}, KEEPFILTERS(__ix_f1))"
            )),
            "{dax}"
        );
    }
    let query = format!("EVALUATE CALCULATETABLE({LOCAL_ROW}, REMOVEFILTERS('Account'))");
    let mixed = json!({"filters": [account_filters()[0], date_filter()]});
    let result = success(&query, &mixed, Some(&schema));
    assert_eq!(
        concat!(
            "DEFINE\nVAR __ix_f1 = TREATAS({ \"2026-01\" }, 'Trend Date'[Year Month])\n",
            "EVALUATE CALCULATETABLE(CALCULATETABLE(VAR n = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)) ",
            "RETURN ROW(\"N\", n), REMOVEFILTERS('Account'), KEEPFILTERS(__ix_f1)), ",
            "KEEPFILTERS(TREATAS({ \"Key Account\" }, 'Account'[Account Type])))"
        ),
        result["dax"]
    );
}

#[test]
fn inline_reset_does_not_clear_an_earlier_scalar_binding() {
    let calculation = r#"CALCULATETABLE(VAR n = [Net sales EUR] RETURN ROW("N", n, "Before", earlier), REMOVEFILTERS('Account'))"#;
    let query = format!("EVALUATE VAR earlier = [Net sales EUR] RETURN {calculation}");
    let result = success(&query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.ends_with(&format!(
            "VAR earlier = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)) RETURN CALCULATETABLE({calculation}, KEEPFILTERS(__ix_f1))"
        )),
        "{dax}"
    );
}

#[test]
fn inline_scalar_reset_keeps_nonvisual_at_the_grouping_site() {
    let query = r#"EVALUATE CALCULATETABLE(VAR n = [Net sales EUR] RETURN SUMMARIZECOLUMNS('Account'[Key], "N", n), REMOVEFILTERS('Account'))"#;
    let mut request = account_request();
    let result = success(query, &request, None);
    let calculation = query.strip_prefix("EVALUATE ").unwrap();
    assert_eq!(
        format!(
            r#"EVALUATE CALCULATETABLE({calculation}, KEEPFILTERS(TREATAS({{ "Key Account" }}, 'Account'[Account Type])))"#
        ),
        result["dax"]
    );
    request["filters"][0]["mode"] = json!("nonVisual");
    let result = success(query, &request, None);
    assert_eq!(
        query.replace(
            "\"N\", n",
            r#"NONVISUAL(TREATAS({ "Key Account" }, 'Account'[Account Type])), "N", n"#
        ),
        result["dax"]
    );
}

#[test]
fn paired_and_dual_highlights_keep_the_baseline_selection_outside_the_reset() {
    let query = r#"EVALUATE CALCULATETABLE(ROW("N", [Net sales EUR]), REMOVEFILTERS('Account'))"#;
    let mut request = account_request();
    request["highlightOutputs"] = json!([{"name":"N"}]);
    request["highlights"] = json!([date_filter()]);
    for (mode, key, projection) in [
        (
            "singleQuery",
            "dax",
            r#""__hl_N", CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))"#,
        ),
        (
            "dualQuery",
            "highlightDax",
            "REMOVEFILTERS('Account'), KEEPFILTERS(__ix_hl1))",
        ),
    ] {
        request["highlightMode"] = json!(mode);
        let result = success(query, &request, None);
        let dax = result[key].as_str().unwrap();
        assert!(dax.contains(projection), "{dax}");
        assert!(
            dax.ends_with(
                r#"), KEEPFILTERS(TREATAS({ "Key Account" }, 'Account'[Account Type])))"#
            ),
            "{dax}"
        );
    }
}

#[test]
fn inline_resets_preserve_grouping_and_intersection_sites() {
    let schema = schema_value();
    for modifier in [
        "REMOVEFILTERS('Account')",
        "REMOVEFILTERS('Trend Date')",
        "ALL('Trend Date'[Year Month])",
    ] {
        let query = format!("EVALUATE CALCULATETABLE({RESET_GROUPS}, {modifier})");
        let appended = format!("{modifier}, KEEPFILTERS(__ix_f1))");
        for mut filter in [account_filters()[0].clone(), date_filter()] {
            let result = success(&query, &json!({"filters": [filter]}), Some(&schema));
            let dax = result["dax"].as_str().unwrap();
            assert!(dax.contains(&appended), "{dax}");
            assert_eq!(2, result["appliedStrategy"]["injectedSites"], "{dax}");

            filter["mode"] = json!("nonVisual");
            let result = success(&query, &json!({"filters": [filter]}), Some(&schema));
            let dax = result["dax"].as_str().unwrap();
            assert!(dax.contains("NONVISUAL("), "{dax}");
            assert!(dax.ends_with(&format!(", {modifier})")), "{dax}");
            assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
        }
    }
}

#[test]
fn inline_reset_keeps_highlight_modes_consistent() {
    let query =
        "EVALUATE CALCULATETABLE(ROW(\"Sales\", [Net sales EUR]), REMOVEFILTERS('Account'))";
    let appended = "REMOVEFILTERS('Account'), KEEPFILTERS(__ix_hl1))";
    let paired = "CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))";
    for (mode, key, expected) in [
        ("singleQuery", "dax", paired),
        ("dualQuery", "highlightDax", appended),
        ("highlightOnly", "dax", appended),
    ] {
        let request = json!({"highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": mode});
        let result = success(query, &request, Some(&schema_value()));
        let dax = result[key].as_str().unwrap();
        assert!(dax.contains(expected), "{dax}");
    }
}

fn account_key_request() -> serde_json::Value {
    json!({"filters": [{"kind": "set", "column": {"table": "Account", "column": "Key"}, "values": [1]}]})
}

fn assert_placement(query: &str, request: &serde_json::Value, expected: &str) {
    let result = success(query, request, Some(&schema_value()));
    let dax = result["dax"].as_str().unwrap();
    assert!(dax.contains(expected), "expected {expected} in {dax}");
}

#[test]
fn bound_reset_keeps_unrelated_sites_and_respects_exceptions() {
    let schema = schema_value();
    let grouped = |modifier: &str| {
        format!(
            "EVALUATE VAR g = FILTER(CALCULATETABLE({RESET_GROUPS}, {modifier}), TRUE()) RETURN ADDCOLUMNS(g, \"M\", [Net sales EUR])"
        )
    };
    for modifier in [
        "REMOVEFILTERS('Trend Date')",
        "ALLEXCEPT('Account', 'Account'[Account Type])",
    ] {
        let query = grouped(modifier);
        let appended = format!("{modifier}, KEEPFILTERS(__ix_f1))");
        let result = success(&query, &account_request(), Some(&schema));
        let dax = result["dax"].as_str().unwrap();
        assert!(dax.contains(&appended), "{dax}");
        assert_eq!(3, result["appliedStrategy"]["injectedSites"], "{dax}");

        let mut request = account_request();
        request["filters"][0]["mode"] = json!("nonVisual");
        let result = success(&query, &request, Some(&schema));
        assert!(result["dax"].as_str().unwrap().contains("NONVISUAL("));
    }
    let mixed = grouped("REMOVEFILTERS('Trend Date')");
    let request = json!({"filters": [account_filters()[0], date_filter()]});
    let result = success(&mixed, &request, Some(&schema));
    let dax = result["dax"].as_str().unwrap();
    assert!(dax.contains("VAR __ix_f1 = TREATAS({ \"2026-01\" }, 'Trend Date'[Year Month])"));
    assert!(
        dax.contains("REMOVEFILTERS('Trend Date'), KEEPFILTERS(__ix_f2)), KEEPFILTERS(__ix_f1))"),
        "{dax}"
    );
    for modifier in [
        "ALLEXCEPT('Account', 'Account'[Account Type])",
        "ALL('Account'[Key])",
        "ALLNOBLANKROW('Account')",
        "ALLSELECTED('Account')",
    ] {
        let source = format!("CALCULATETABLE(VALUES('Account'[Key]), {modifier})");
        let query = format!(
            "EVALUATE VAR g = FILTER({source}, TRUE()) RETURN ADDCOLUMNS(g, \"M\", [Net sales EUR])"
        );
        let expected = format!("CALCULATETABLE({source}, KEEPFILTERS(");
        assert_placement(&query, &account_key_request(), &expected);
    }
}

#[test]
fn bound_projected_keys_intersect_at_the_all_source() {
    let schema = schema_value();
    let query = "EVALUATE VAR keysG = ALL('Account'[Key]) VAR g = FILTER(keysG, 'Account'[Key] > 0) RETURN SELECTCOLUMNS(g, \"K\", 'Account'[Key])";
    let expected = "VAR keysG = INTERSECT(ALL('Account'[Key]), TREATAS(";
    assert_placement(query, &account_key_request(), expected);
    let refused = run_rewrite(query, &account_request(), Some(&schema));
    assert!(refused["dax"].is_null());
    assert!(has_diag(&refused, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn bound_reset_follows_topn_input_and_nested_return() {
    let source = "CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account'))";
    let query = format!(
        "EVALUATE VAR g = FILTER(TOPN(1, {source}, 'Account'[Key], ASC), TRUE()) RETURN ADDCOLUMNS(g, \"S\", [Net sales EUR])"
    );
    let expected = format!("TOPN(1, CALCULATETABLE({source}, KEEPFILTERS(");
    assert_placement(&query, &account_request(), &expected);
    let query = concat!(
        "EVALUATE VAR g = VAR cutoff = 0 RETURN FILTER(VALUES('Account'[Key]), 'Account'[Key] > cutoff) ",
        "RETURN CALCULATETABLE(ADDCOLUMNS(g, \"S\", [Net sales EUR]), REMOVEFILTERS('Account'))"
    );
    assert_placement(
        query,
        &account_request(),
        "REMOVEFILTERS('Account')), KEEPFILTERS(",
    );
}

#[test]
fn bound_reset_excludes_late_local_but_not_the_earlier_filter() {
    let query = concat!(
        "EVALUATE VAR g = FILTER(VALUES('Account'[Key]), TRUE()) ",
        "RETURN CALCULATETABLE(VAR n = [Net sales EUR] RETURN ADDCOLUMNS(g, \"N\", n), REMOVEFILTERS('Account'))"
    );
    let result = success(query, &account_request(), Some(&schema_value()));
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains(
            "VAR n = [Net sales EUR] RETURN ADDCOLUMNS(g, \"N\", n), REMOVEFILTERS('Account'))"
        ),
        "{dax}"
    );
    assert!(
        dax.contains("VAR g = FILTER(CALCULATETABLE(VALUES("),
        "{dax}"
    );
}

#[test]
fn materialized_inputs_receive_context_at_the_source() {
    for (source, predicate) in [
        ("{[Net sales EUR]}", "TRUE()"),
        ("{ISFILTERED('Account'[Account Type])}", "TRUE()"),
        ("ALL('Account'[Key])", "TRUE()"),
        ("ALLNOBLANKROW('Account'[Key])", "TRUE()"),
        (
            "SELECTCOLUMNS(VALUES('Trend Date'[Month Start]), \"Flag\", ISFILTERED('Account'[Account Type]))",
            "[Flag]",
        ),
    ] {
        for (declaration, input) in [
            (String::new(), source),
            (format!("VAR keysG = {source} "), "keysG"),
        ] {
            let query = format!(
                "EVALUATE {declaration}VAR g = FILTER({input}, {predicate}) RETURN ADDCOLUMNS(g, \"Sales\", [Net sales EUR])"
            );
            let result = success(&query, &account_request(), Some(&schema_value()));
            let dax = result["dax"].as_str().unwrap();
            assert!(
                dax.contains(&format!("CALCULATETABLE({source}, KEEPFILTERS(__ix_f1))")),
                "{dax}"
            );
            assert_eq!(2, result["appliedStrategy"]["injectedSites"], "{dax}");
        }
    }
}

#[test]
fn nested_filter_hints_override_automatic_input_traversal() {
    for hint in ["ignore-filters", "filter-target"] {
        let hinted =
            format!("-- @dax-interact: {hint}\nFILTER(TREATAS({{1}}, 'Account'[Key]), TRUE())");
        for source in [
            format!("FILTER({hinted}, TRUE())"),
            format!("FILTER(CALCULATETABLE({hinted}), TRUE())"),
        ] {
            let query = format!(
                "EVALUATE VAR g = {source} RETURN ADDCOLUMNS(g, \"Sales\", [Net sales EUR])"
            );
            let result = success(&query, &account_request(), Some(&schema_value()));
            let dax = result["dax"].as_str().unwrap();
            assert_eq!(
                hint == "filter-target",
                dax.contains("\nCALCULATETABLE(FILTER(TREATAS("),
                "{dax}"
            );
            assert_eq!(
                hint == "ignore-filters",
                dax.contains("RETURN CALCULATETABLE(ADDCOLUMNS("),
                "{dax}"
            );
        }
    }
}

#[test]
fn filter_input_keeps_removal_at_evaluation() {
    let query = concat!(
        "EVALUATE VAR cutoff = CALCULATE([Net sales EUR], REMOVEFILTERS('Account'))\n",
        "VAR g = FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('Account'[Key]), REMOVEFILTERS('Account')), 'Account'[Key] > cutoff)\n",
        "RETURN ADDCOLUMNS(g, \"Sales\", [Net sales EUR])"
    );
    let result = success(query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(dax.contains("CALCULATE([Net sales EUR], REMOVEFILTERS('Account'))"));
    assert!(
        dax.contains("CALCULATETABLE(SUMMARIZECOLUMNS('Account'[Key]), REMOVEFILTERS('Account'))"),
        "{dax}"
    );
    assert!(dax.contains("RETURN CALCULATETABLE(ADDCOLUMNS(g,"));

    let later_reset = concat!(
        "EVALUATE VAR g = FILTER(VALUES('Account'[Key]), TRUE())\n",
        "RETURN CALCULATETABLE(ADDCOLUMNS(g, \"Sales\", [Net sales EUR]), REMOVEFILTERS('Account'))"
    );
    let result = success(later_reset, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(dax.contains(
        "VAR g = FILTER(CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), TRUE())"
    ));
    assert!(dax.contains(
        "CALCULATETABLE(ADDCOLUMNS(g, \"Sales\", [Net sales EUR]), REMOVEFILTERS('Account'))"
    ));
}

#[test]
fn alias_does_not_turn_a_filter_modifier_into_a_row_source() {
    let query = concat!(
        "EVALUATE VAR f = FILTER(ALL('Account'[Key]), ISFILTERED('Account'[Account Type]))\n",
        "VAR aliasF = (f) RETURN CALCULATETABLE(Invoices, aliasF)"
    );
    let refused = run_rewrite(query, &account_request(), Some(&schema_value()));
    assert!(refused["dax"].is_null());
    assert!(has_diag(&refused, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn filter_input_preserves_ambiguous_source_and_hints() {
    let query = concat!(
        "EVALUATE\nVAR g = FILTER(TREATAS({1}, 'Account'[Key]), TRUE())\n",
        "RETURN ADDCOLUMNS(g, \"Sales\", [Net sales EUR])"
    );
    for source in ["TREATAS({1}, 'Account'[Key])", "UNION(Invoices, Invoices)"] {
        let ambiguous = query.replace("TREATAS({1}, 'Account'[Key])", source);
        let refused = run_rewrite(&ambiguous, &account_request(), Some(&schema_value()));
        assert!(refused["dax"].is_null(), "{refused}");
        assert!(has_diag(&refused, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
    for (hint, placement) in [
        ("ignore-filters", "RETURN CALCULATETABLE(ADDCOLUMNS(g,"),
        ("filter-target", "VAR g = CALCULATETABLE(FILTER(TREATAS("),
    ] {
        let hinted = query.replace("VAR g", &format!("-- @dax-interact: {hint}\nVAR g"));
        let result = success(&hinted, &account_request(), None);
        assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
        assert!(result["dax"].as_str().unwrap().contains(placement));
    }
}

#[test]
fn inline_table_inputs_inherit_filter_context() {
    for expression in [
        r#"SUMMARIZE(FILTER(Invoices, 'Invoices'[Net Invoice Value] > 0), 'Invoices'[Customer Key], "Revenue", [Net sales EUR])"#,
        "DISTINCT(FILTER(VALUES('Account'[Key]), 'Account'[Key] > 0))",
        r#"ADDCOLUMNS(DISTINCT(ALL('Account'[Account Type])), "S", [Net sales EUR])"#,
        r#"ADDCOLUMNS(FILTER(Invoices, 'Invoices'[Net Invoice Value] > 0), "S", [Net sales EUR])"#,
    ] {
        let query = format!("EVALUATE {expression}");
        assert_eq!(
            "Canonical",
            run_analyze(&query, None, Some(&schema_value()))["tier"]
        );
        let dax = success(&query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains("EVALUATE CALCULATETABLE("));
        assert!(dax.contains("KEEPFILTERS("));
        assert!(!dax.contains("CALCULATETABLE(FILTER("));
    }
}

#[test]
fn treat_as_row_source_cannot_silently_bypass_filtering() {
    let query = "EVALUATE VAR t = TREATAS({1, 2}, 'Account'[Key]) RETURN DISTINCT(FILTER(t, 'Account'[Key] > 0))";
    let result = run_rewrite(query, &account_request(), Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn filter_preserves_output_cap_but_not_across_aggregation() {
    for (expression, output_cap) in [
        (
            r#"ADDCOLUMNS(FILTER(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Net Invoice Value] > 0), "B", [Invoiced EUR])"#,
            true,
        ),
        (
            "DISTINCT(FILTER(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Net Invoice Value] > 0))",
            true,
        ),
        (
            "SUMMARIZE(FILTER(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Net Invoice Value] > 0), 'Invoices'[Customer Key])",
            false,
        ),
    ] {
        let query = format!("EVALUATE {expression} ORDER BY 'Invoices'[Net Invoice Value] DESC");
        let result = success(
            &query,
            &json!({ "orderBy": [{ "column": { "table": "Invoices", "column": "Customer Key" } }] }),
            None,
        );
        let expected = if output_cap {
            expression.replace(
                "'Invoices'[Net Invoice Value], DESC",
                "'Invoices'[Customer Key], ASC",
            )
        } else {
            expression.to_owned()
        };
        assert_eq!(
            format!("EVALUATE {expected} ORDER BY 'Invoices'[Customer Key] ASC"),
            result["dax"]
        );
    }
}

#[test]
fn filter_predicate_table_does_not_cap_output() {
    let query = concat!(
        "EVALUATE VAR t = TOPN(2, Invoices, 'Invoices'[Net Invoice Value], DESC)\n",
        "RETURN ADDCOLUMNS(FILTER(Invoices, COUNTROWS(t) > 0), \"B\", [Invoiced EUR])"
    );
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Invoices", "column": "Customer Key" } }]);
    let result = success(query, &req, None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("TOPN(2, CALCULATETABLE(Invoices, KEEPFILTERS("));
    assert!(out.contains("'Invoices'[Net Invoice Value], DESC)"));
    assert!(out.ends_with("ORDER BY 'Invoices'[Customer Key] ASC"));
}

#[test]
fn inline_filter_still_visits_precomputed_input() {
    let query = concat!(
        "EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR])\n",
        "RETURN SUMMARIZE(FILTER(t, [A] > 0), 'Account'[Key], \"B\", [Invoiced EUR])"
    );
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("VAR t = CALCULATETABLE(ADDCOLUMNS("));
    assert!(dax.contains("RETURN CALCULATETABLE(SUMMARIZE(FILTER(t, [A] > 0)"));
}

#[test]
fn output_sort_does_not_rerank_pre_aggregation_top() {
    let query = "EVALUATE SUMMARIZE(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Customer Key])";
    let result = success(
        query,
        &json!({ "orderBy": [{ "column": { "table": "Invoices", "column": "Customer Key" } }] }),
        None,
    );
    assert_eq!(
        format!("{query}\nORDER BY 'Invoices'[Customer Key] ASC"),
        result["dax"]
    );
}

#[test]
fn replaced_rank_cannot_leave_filter_on_unused_variable() {
    for (declarations, rank) in [
        ("VAR v = [Net sales EUR]", "DIVIDE([Invoiced EUR], v)"),
        ("VAR v = [Net sales EUR] VAR w = v", "w"),
    ] {
        let query = format!(
            "EVALUATE {declarations} RETURN TOPN(5, VALUES('Trend Date'[Month Start]), {rank}, DESC)"
        );
        let mut req = account_request();
        req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
        let result = run_rewrite(&query, &req, Some(&schema_value()));
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
        let mut live_req = req.clone();
        live_req["filters"] = json!([date_filter()]);
        let filtered = success(&query, &live_req, None);
        let out = filtered["dax"].as_str().unwrap();
        assert!(out.contains("VAR v = [Net sales EUR]"));
        assert!(out.contains("CALCULATETABLE(VALUES('Trend Date'[Month Start]), KEEPFILTERS("));
    }
}

#[test]
fn retained_rank_still_filters_its_scalar() {
    let query = concat!(
        "DEFINE VAR v = [Net sales EUR]\n",
        "EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, v, DESC)\n",
        "ORDER BY 'Trend Date'[Month Start] ASC, v DESC"
    );
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
    let result = success(query, &req, None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS("));
    assert!(out.ends_with("ORDER BY 'Trend Date'[Month Start] ASC, v DESC"));
}

#[test]
fn projected_measure_only_defines_grain_when_consumed() {
    for (consumer, protected_grain) in [
        ("[Invoiced EUR]", false),
        ("[Sales] + [Invoiced EUR]", true),
    ] {
        let query = format!(
            "EVALUATE VAR v = [Net sales EUR]\nVAR t = SELECTCOLUMNS(VALUES('Trend Date'[Month Start]), \"Month\", 'Trend Date'[Month Start], \"Sales\", v)\nRETURN ADDCOLUMNS(t, \"B\", {consumer})"
        );
        let dax = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        )["highlightDax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains(if protected_grain {
            "VAR v = [Net sales EUR]"
        } else {
            "VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))"
        }));
        assert!(dax.contains("RETURN CALCULATETABLE(ADDCOLUMNS(t,"));
    }
}

#[test]
fn local_table_return_is_in_scope() {
    let query = "EVALUATE CALCULATETABLE((VAR t = VALUES('Account'[Key]) RETURN t))";
    assert!(!has_diag(
        &run_analyze(query, None, Some(&schema_value())),
        "DAXR1002_UNKNOWN_REFERENCE"
    ));
    let result = success(query, &account_request(), None);
    assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains("VAR t = VALUES('Account'[Key]) RETURN t), KEEPFILTERS(")
    );
}

#[test]
fn slot_follows_parenthesized_missing_items_source() {
    let query = "EVALUATE ADDMISSINGITEMS('Account'[Key], (SUMMARIZECOLUMNS('Account'[Key])), 'Account'[Key], @Slot)";
    let mut req = account_request();
    req["config"] = json!({ "parameters": { "Slot": { "kind": "filterSlot" } } });
    let result = success(query, &req, None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(
        r#"'Account'[Key], KEEPFILTERS(TREATAS({ "Key Account" }, 'Account'[Account Type]))"#
    ));
    assert!(!out.contains("@Slot"));
}

#[test]
fn paired_measure_does_not_refer_to_elided_filter() {
    let query = concat!(
        "EVALUATE VAR Selected = TREATAS(@Types, 'Account'[Account Type])\n",
        "RETURN ROW(\"Sales\", CALCULATE([Net sales EUR], Selected))"
    );
    let result = success(
        query,
        &json!({
            "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(),
            "highlightMode": "singleQuery",
            "config": {
                "parameters": {
                    "Types": {
                        "kind": "filterValues",
                        "column": account_type_field(),
                        "onEmpty": "elide"
                    }
                }
            }
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(!out.contains("Selected"));
    assert!(!out.contains("@Types"));
    assert!(out.contains(
        r#""__hl_Sales", CALCULATE(CALCULATE([Net sales EUR] ), KEEPFILTERS(__ix_hl1))"#
    ));
}

#[test]
fn paired_measure_uses_edited_inline_slot_and_scale() {
    let query = concat!(
        "EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month],\n",
        "    \"Sales\", IGNORE(CALCULATE([Net sales EUR], @Slot) * @Scale))"
    );
    let config = json!({
        "parameters": {
            "Slot": { "kind": "filterSlot" },
            "Scale": { "kind": "scalar", "default": 2 }
        }
    });
    for bind_slot in [true, false] {
        let filters = if bind_slot {
            account_filters()
        } else {
            json!([])
        };
        let result = success(
            query,
            &json!({
                "filters": filters,
                "highlightOutputs": [{"name":"Sales"}], "highlights": [date_filter()],
                "highlightMode": "singleQuery",
                "config": config
            }),
            None,
        );
        let expression = if bind_slot {
            r#"CALCULATE([Net sales EUR], KEEPFILTERS(TREATAS({ "Key Account" }, 'Account'[Account Type]))) * 2"#
        } else {
            "CALCULATE([Net sales EUR] ) * 2"
        };
        let out = result["dax"].as_str().unwrap();
        assert!(out.contains(&format!(r#""Sales", IGNORE({expression})"#)));
        assert!(out.contains(&format!(
            r#""__hl_Sales", IGNORE(CALCULATE({expression}, KEEPFILTERS(__ix_hl1)))"#
        )));
    }
}

#[test]
fn projection_boundary_edits_precede_paired_insertion() {
    let query = r#"EVALUATE ROW("Sales", @Scale * [Net sales EUR] + @Offset)"#;
    let result = success(
        query,
        &json!({
            "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(),
            "highlightMode": "singleQuery",
            "config": {
                "parameters": {
                    "Scale": { "kind": "scalar", "default": 3 },
                    "Offset": { "kind": "scalar", "default": 7 }
                }
            }
        }),
        None,
    );
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains(r#""Sales", 3 * [Net sales EUR] + 7, "__hl_Sales", CALCULATE(3 * [Net sales EUR] + 7, KEEPFILTERS("#)
    );
}

#[test]
fn paired_measure_replays_nested_filter_cluster_edits() {
    let query =
        r#"EVALUATE ROW("N", COUNTROWS(SUMMARIZECOLUMNS('Account'[Key], ALL('Account'), @Slot)))"#;
    let mut req = account_request();
    req["config"] = json!({ "parameters": { "Slot": { "kind": "filterSlot" } } });
    req["highlightOutputs"] = json!([{"name":"N"}]);
    req["highlights"] = json!([date_filter()]);
    req["highlightMode"] = json!("singleQuery");
    let result = success(query, &req, None);
    let cluster = "KEEPFILTERS(ALL('Account')), KEEPFILTERS(TREATAS(";
    assert_eq!(2, result["dax"].as_str().unwrap().matches(cluster).count());
}

#[test]
fn add_columns_must_not_drop_inherited_measure_pairs() {
    for input in [
        r#"UNION(ROW("A", [Net sales EUR]), ROW("A", [Invoiced EUR]))"#,
        r#"CROSSJOIN(VALUES('Account'[Key]), ROW("__hl_B", 1))"#,
        r#"DISTINCT(UNION(ROW("A", [Net sales EUR]), ROW("A", [Invoiced EUR])))"#,
        r#"DISTINCT(ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]))"#,
        r#"ADDMISSINGITEMS('Account'[Key], SUMMARIZECOLUMNS('Account'[Key], "A", [Net sales EUR]), 'Account'[Key])"#,
        r#"(VAR x = 1 RETURN ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]))"#,
        r#"SUMMARIZE(ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]), 'Account'[Key], [A])"#,
        r#"ADDCOLUMNS(VALUES('Account'[Key]), "__hl_B", 1)"#,
        r#"ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR])"#,
        r#"SELECTCOLUMNS(Invoices, "A", [Net sales EUR])"#,
        r#"SUMMARIZECOLUMNS('Account'[Key], "A", [Net sales EUR])"#,
        r#"TOPN(5, ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]), [A], DESC)"#,
        r#"NATURALLEFTOUTERJOIN(ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]), VALUES('Account'[Key]))"#,
        r#"NATURALINNERJOIN(VALUES('Account'[Key]), ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]))"#,
    ] {
        let query = format!(r#"EVALUATE ADDCOLUMNS({input}, "B", [Invoiced EUR])"#);
        assert_eq!(
            false,
            run_analyze(&query, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"],
            "{input}"
        );
        assert_eq!(
            "dualQuery",
            success(
                &query,
                &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
                None
            )["appliedStrategy"]["highlightMode"]
        );
        assert!(
            run_rewrite(
                &query,
                &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
                Some(&schema_value())
            )["dax"]
                .is_null()
        );
    }
}

#[test]
fn join_preserves_left_measures_but_select_columns_can_discard_them() {
    let left = r#"ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR])"#;
    let right = r#"ADDCOLUMNS(VALUES('Account'[Key]), "B", [Invoiced EUR])"#;
    let query = format!("EVALUATE NATURALLEFTOUTERJOIN({left}, {right})");
    assert_eq!(
        "dualQuery",
        success(
            &query,
            &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
            None
        )["appliedStrategy"]["highlightMode"]
    );
    let selected = format!(r#"EVALUATE SELECTCOLUMNS({left}, "B", [Invoiced EUR])"#);
    assert_eq!(
        "singleQuery",
        success(
            &selected,
            &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
            None
        )["appliedStrategy"]["highlightMode"]
    );
    for file in ["03-round-1.dax", "04-round-2.dax"] {
        let analysis = run_analyze(&fixture(file), None, Some(&schema_value()));
        assert_eq!("Canonical", analysis["tier"]);
        assert_eq!(true, analysis["capabilities"]["singleQueryHighlight"]);
    }
}

#[test]
fn mixed_rank_filters_the_measure_even_when_an_alias_is_present() {
    let query = concat!(
        "EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, \"X\", 1), [X], ASC, [X] + [Invoiced EUR], DESC)\n",
        "ORDER BY [X] ASC, [X] + [Invoiced EUR] DESC"
    );
    let mut with_order = account_request();
    with_order["orderBy"] = json!([{ "alias": "X", "direction": "desc" }]);
    for request in [account_request(), with_order] {
        let result = success(query, &request, None);
        let out = result["dax"].as_str().unwrap();
        assert_eq!(
            2,
            out.matches("CALCULATE([X] + [Invoiced EUR], KEEPFILTERS(")
                .count()
        );
        assert!(!out.contains("CALCULATE([X],"));
    }
}

#[test]
fn parentheses_do_not_hide_query_variables() {
    for query in [
        r#"EVALUATE (VAR v = [Net sales EUR] RETURN ROW("X", v, "Y", [Invoiced EUR]))"#,
        r#"EVALUATE VAR a = 1 RETURN (VAR v = [Net sales EUR] RETURN ROW("X", v, "Y", [Invoiced EUR]))"#,
    ] {
        let analysis = run_analyze(query, None, Some(&schema_value()));
        assert!(
            analysis["variables"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "v" && v["classification"] == "evaluation")
        );
        assert_eq!(true, analysis["capabilities"]["singleQueryHighlight"]);
        let request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"X"}]});
        assert_eq!(
            success(query, &request, None)["appliedStrategy"]["highlightMode"],
            "dualQuery"
        );
        assert!(
            success(query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(")
        );
    }
}

#[test]
fn invalid_scalar_consumers_are_rejected_transitively() {
    let config = json!({ "parameters": { "A": { "kind": "scalar", "default": 42 } } });
    for expression in [
        r#"ROW("X", CONTAINS(Invoices, @A, 1))"#,
        r#"ROW("X", CONTAINS(Invoices, 'Invoices'[Customer Key], 1, @A, 2))"#,
        r#"ROW("X", 1 IN @A)"#,
        r#"VAR v = @A RETURN ROW("X", 1 IN (v))"#,
        r#"VAR v = (VAR x = @A RETURN x) RETURN ROW("N", COUNTROWS(v))"#,
        r#"ROW("N", CALCULATE([Net sales EUR], (VAR w = 1 RETURN @A)))"#,
        r#"SUMMARIZE(Invoices, @A, "N", [Net sales EUR])"#,
        r#"GROUPBY(Invoices, @A, "N", COUNTX(CURRENTGROUP(), 1))"#,
        r#"SUMMARIZE(Invoices, 'Invoices'[Customer Key], "N", 1, @A, 2)"#,
        r#"VAR v = @A VAR w = v RETURN ROW("N", COUNTROWS(w))"#,
        r#"VAR v = @A VAR w = (v) VAR x = w RETURN ROW("N", RELATED(x))"#,
        r#"ROW("N", SELECTEDVALUE(@A))"#,
        r#"ROW("N", HASONEVALUE(@A))"#,
        r#"ROW("N", HASONEFILTER(@A))"#,
        r#"ROW("N", ISFILTERED(@A))"#,
        r#"ROW("N", ISCROSSFILTERED(@A))"#,
        r#"ROW("N", COUNTROWS(FILTERS(@A)))"#,
        r#"ROW("N", COUNTROWS(RELATEDTABLE(@A)))"#,
    ] {
        let result = run_rewrite(
            &format!("EVALUATE {expression}"),
            &json!({ "config": config }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null(), "{expression}");
        assert!(has_diag(&result, "DAXR2021_BINDING"), "{expression}");
    }
}

#[test]
fn initializer_ignore_hint_keeps_projection_pairable() {
    let query = concat!(
        "EVALUATE VAR t =\n",
        "    -- @dax-interact: ignore-filters\n",
        "    CALCULATETABLE(Invoices)\n",
        "RETURN ROW(\"N\", CALCULATE([Net sales EUR], t))"
    );
    let mut req = account_request();
    req["highlightOutputs"] = json!([{"name":"N"}]);
    req["highlights"] = json!([date_filter()]);
    req["highlightMode"] = json!("singleQuery");
    let result = success(query, &req, None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("CALCULATETABLE(Invoices)"));
    assert!(out.contains(r#""__hl_N", CALCULATE(CALCULATE([Net sales EUR], t), KEEPFILTERS("#));
}

#[test]
fn ranking_replays_bindings_and_discards_old_rank_and_order_edits() {
    let query = concat!(
        "EVALUATE VAR Selected = TREATAS(@Types, 'Account'[Account Type])\n",
        "RETURN SELECTCOLUMNS(TOPN(5, Invoices, @Scale, DESC),\n",
        "    \"Sales\", CALCULATE([Net sales EUR], Selected) * @Scale)\n",
        "ORDER BY @Scale DESC"
    );
    let result = success(
        query,
        &json!({
            "filters": [date_filter()],
            "config": {
                "parameters": {
                    "Types": {
                        "kind": "filterValues",
                        "column": account_type_field(),
                        "onEmpty": "elide"
                    },
                    "Scale": { "kind": "scalar", "default": 3 }
                }
            },
            "orderBy": [{ "alias": "Sales" }]
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(!out.contains("Selected"));
    assert!(!out.contains("@Scale"));
    assert_eq!(2, out.matches("CALCULATE([Net sales EUR] ) * 3").count());
    assert!(out.contains("TOPN(5, CALCULATETABLE(Invoices, KEEPFILTERS("));
    assert!(out.ends_with("ORDER BY [Sales] ASC"));
}

#[test]
fn retained_rank_and_order_replay_scalar_binding() {
    let query = concat!(
        "EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, \"X\", 1), [X], ASC, [Invoiced EUR] * @Scale, DESC)\n",
        "ORDER BY [X] ASC, [Invoiced EUR] * @Scale DESC"
    );
    let mut req = account_request();
    req["config"] = json!({ "parameters": { "Scale": { "kind": "scalar", "default": 2 } } });
    req["orderBy"] = json!([{ "alias": "X" }]);
    let result = success(query, &req, None);
    assert_eq!(
        2,
        result["dax"]
            .as_str()
            .unwrap()
            .matches("CALCULATE([Invoiced EUR] * 2, KEEPFILTERS(")
            .count()
    );
}

#[test]
fn summarize_retains_computed_grouping_column() {
    let query = r#"EVALUATE SUMMARIZE(ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]), 'Account'[Key], [A], "B", [Invoiced EUR])"#;
    assert_eq!(
        "dualQuery",
        success(
            query,
            &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
            None
        )["appliedStrategy"]["highlightMode"]
    );
}

#[test]
fn inner_projection_scalar_is_not_a_grain_dependency() {
    let query = concat!(
        "EVALUATE VAR v = [Net sales EUR]\n",
        "RETURN ADDCOLUMNS(ADDCOLUMNS(VALUES('Trend Date'[Month Start]), \"A\", v), \"B\", [Invoiced EUR])"
    );
    let result = success(
        query,
        &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    );
    assert!(
        result["highlightDax"]
            .as_str()
            .unwrap()
            .contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(")
    );
}

#[test]
fn parenthesized_return_validates_unknown_table() {
    for expression in [
        "(VAR x = 1 RETURN (UnknownTable))",
        "CALCULATETABLE((UnknownTable))",
        "CALCULATETABLE((VAR x = 1 RETURN (UnknownTable)))",
    ] {
        let analysis = run_analyze(
            &format!("EVALUATE {expression}"),
            None,
            Some(&schema_value()),
        );
        assert!(has_diag(&analysis, "DAXR1002_UNKNOWN_REFERENCE"));
    }
}

#[test]
fn membership_and_contains_accept_scalar_values() {
    let config = json!({ "parameters": { "A": { "kind": "scalar", "default": 2 } } });
    let query = r#"EVALUATE ROW("X", @A IN { 1, 2 }, "Y", CONTAINS(Invoices, 'Invoices'[Customer Key], @A))"#;
    assert_eq!(
        query.replace("@A", "2"),
        success(query, &json!({ "config": config }), None)["dax"]
    );
}

#[test]
fn projected_window_key_keeps_baseline_start() {
    for (declarations, source) in [
        ("", "GENERATESERIES(0, 23)"),
        ("VAR offsets = GENERATESERIES(0, 23)", "offsets"),
        (
            "VAR offsets = GENERATESERIES(0, 23) VAR seriesAlias = (offsets)",
            "seriesAlias",
        ),
        (
            "VAR offsets = GENERATESERIES(0, 23)",
            "(VAR x = 1 RETURN offsets)",
        ),
    ] {
        let query = format!(
            "EVALUATE VAR WindowStart = [Trend start month]\n{declarations}\nVAR Months = SELECTCOLUMNS({source}, \"Key\", EDATE(WindowStart, [Value]))\nRETURN ADDCOLUMNS(Months, \"Sales\", [Net sales EUR])"
        );
        let dax = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        )["highlightDax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains("VAR WindowStart = [Trend start month]"));
        assert!(dax.contains(r#"RETURN CALCULATETABLE(ADDCOLUMNS(Months, "Sales", [Net sales EUR]), KEEPFILTERS(__ix_hl1))"#));
    }
}

#[test]
fn window_count_and_rank_keep_baseline_measures() {
    let query = concat!(
        "EVALUATE VAR MaxDate = [Trend end month]\n",
        "VAR LimitRows = [Invoice line count]\n",
        "VAR WindowDates = TOPN(LimitRows, VALUES('Trend Date'[Month Start]), ABS('Trend Date'[Month Start] - MaxDate), ASC)\n",
        "RETURN SUMMARIZECOLUMNS('Trend Date'[Month Start], WindowDates, \"Sales\", [Net sales EUR])"
    );
    let dax = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("VAR MaxDate = [Trend end month]"));
    assert!(dax.contains("VAR LimitRows = [Invoice line count]"));
    assert!(dax.contains(r#"WindowDates, KEEPFILTERS(__ix_hl1), "Sales""#));
}

#[test]
fn table_alias_does_not_turn_projection_measure_into_grain() {
    let query = concat!(
        "EVALUATE VAR v = [Net sales EUR]\n",
        "VAR t = ADDCOLUMNS(VALUES('Trend Date'[Month Start]), \"A\", v)\n",
        "VAR u = t\n",
        "RETURN ADDCOLUMNS(u, \"B\", [Invoiced EUR])"
    );
    let dax = success(
        query,
        &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))"));
    assert!(dax.contains(
        r#"RETURN CALCULATETABLE(ADDCOLUMNS(u, "B", [Invoiced EUR]), KEEPFILTERS(__ix_hl1))"#
    ));
}

#[test]
fn precomputed_table_receives_filter_before_grouping() {
    for output in [
        r#"SUMMARIZE(t, 'Account'[Key], [A], "B", [Invoiced EUR])"#,
        r#"ADDCOLUMNS(DISTINCT(t), "B", [Invoiced EUR])"#,
        "DISTINCT(t)",
    ] {
        let query = format!(
            "EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]) RETURN {output}"
        );
        let dax = success(&query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains("VAR t = CALCULATETABLE(ADDCOLUMNS("));
        assert!(dax.contains(r#""A", [Net sales EUR]), KEEPFILTERS(__ix_f1))"#));
        if output != "DISTINCT(t)" {
            assert!(dax.contains(&format!(
                "RETURN CALCULATETABLE({output}, KEEPFILTERS(__ix_f1))"
            )));
        }
    }
}

#[test]
fn left_join_column_cannot_become_highlight_key() {
    for join in ["NATURALLEFTOUTERJOIN", "NATURALINNERJOIN"] {
        let query = format!(
            r#"EVALUATE {join}(ADDCOLUMNS(VALUES('Account'[Key]), "__hl_B", 1), ADDCOLUMNS(VALUES('Account'[Key]), "B", [Invoiced EUR]))"#
        );
        let result = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
            None,
        );
        assert_eq!("dualQuery", result["appliedStrategy"]["highlightMode"]);
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains(r#""B", [Invoiced EUR]), KEEPFILTERS(__ix_hl1)"#)
        );
        assert!(
            run_rewrite(
                &query,
                &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
                Some(&schema_value())
            )["dax"]
                .is_null()
        );
    }
}

#[test]
fn replaced_order_cannot_discard_only_filter_site() {
    let query = "EVALUATE VALUES('Trend Date'[Month Start]) ORDER BY [Net sales EUR] DESC";
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
    let result = run_rewrite(query, &req, Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));

    let retained = concat!(
        "EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, [Net sales EUR], DESC)\n",
        "ORDER BY 'Trend Date'[Month Start] ASC, [Net sales EUR] DESC"
    );
    let ranked = success(retained, &req, None);
    assert_eq!(2, ranked["appliedStrategy"]["injectedSites"]);
    assert_eq!(
        2,
        ranked["dax"]
            .as_str()
            .unwrap()
            .matches("CALCULATE([Net sales EUR], KEEPFILTERS(")
            .count()
    );
}

#[test]
fn parenthesized_missing_items_source_is_filtered_and_tracked() {
    let query = concat!(
        "EVALUATE ADDCOLUMNS(ADDMISSINGITEMS('Trend Date'[Month Start],\n",
        "    (SUMMARIZECOLUMNS('Trend Date'[Month Start], \"A\", [Net sales EUR])), 'Trend Date'[Month Start]), \"B\", [Invoiced EUR])"
    );
    let result = success(
        query,
        &json!({ "highlightOutputs": [{"name":"B"}], "highlights": account_filters() }),
        None,
    );
    assert_eq!("dualQuery", result["appliedStrategy"]["highlightMode"]);
    assert!(
        result["highlightDax"]
            .as_str()
            .unwrap()
            .contains(r#"(SUMMARIZECOLUMNS('Trend Date'[Month Start], KEEPFILTERS(__ix_hl1), "A""#)
    );
}

#[test]
fn authored_filter_tables_remain_pairable() {
    for filter in [
        "KEEPFILTERS(ALL('Account'[Account Type]))",
        r#"TREATAS({"Key Account"}, 'Account'[Account Type])"#,
        "FILTER(ALL('Account'), 'Account'[Key] > 0)",
        "TREATAS(@Types, 'Account'[Account Type])",
    ] {
        let config = if filter.contains('@') {
            Some(json!({
                "parameters": {
                    "Types": {
                        "kind": "filterValues",
                        "column": account_type_field(),
                        "default": ["Key Account"]
                    }
                }
            }))
        } else {
            None
        };
        for projection in ["ROW(", "SUMMARIZECOLUMNS('Trend Date'[Year Month], "] {
            let query = format!(
                r#"EVALUATE VAR Selected = {filter} RETURN {projection}"Sales", CALCULATE([Net sales EUR], Selected))"#
            );
            assert_eq!(
                true,
                run_analyze(&query, config.as_ref(), Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
            );
            let mut req = json!({ "filters": [date_filter()], "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters() });
            if let Some(cfg) = &config {
                req["config"] = cfg.clone();
            }
            let result = success(&query, &req, None);
            assert_eq!("singleQuery", result["appliedStrategy"]["highlightMode"]);
            let out = result["dax"].as_str().unwrap();
            assert!(out.contains(r#""__hl_Sales""#));
            assert!(!out.contains("VAR Selected = CALCULATETABLE("));
        }
    }
}

#[test]
fn dependency_hints_control_table_injection() {
    let query = concat!(
        "EVALUATE\n",
        "-- @dax-interact: ignore-filters\n",
        "VAR t = CALCULATETABLE(Invoices)\n",
        "RETURN ROW(\"N\", COUNTROWS(t))"
    );
    let ignored = success(query, &account_request(), None);
    assert!(
        ignored["dax"]
            .as_str()
            .unwrap()
            .contains("VAR t = CALCULATETABLE(Invoices)")
    );
    let forced = success(
        &query.replace("ignore-filters", "filter-target"),
        &account_request(),
        None,
    );
    let f_dax = forced["dax"].as_str().unwrap();
    assert!(f_dax.contains("VAR t = CALCULATETABLE(Invoices, KEEPFILTERS("));
    assert!(f_dax.contains("RETURN ROW("));
}

#[test]
fn scalar_dependency_does_not_cap_or_reorder_output() {
    let query = concat!(
        "EVALUATE VAR t = TOPN(1, Invoices, 'Invoices'[Billing Date], DESC)\n",
        "RETURN ROW(\"N\", COUNTROWS(t), \"X\", 1)"
    );
    let sort = json!({ "orderBy": [{ "alias": "X" }] });
    let result = success(query, &sort, None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("TOPN(1, Invoices, 'Invoices'[Billing Date], DESC)"));
    assert!(out.ends_with("ORDER BY [X] ASC"));
    let mut page_req = sort.clone();
    page_req["startAt"] = json!({ "values": [1], "stateHash": result["stateHash"] });
    assert!(
        success(query, &page_req, None)["dax"]
            .as_str()
            .unwrap()
            .ends_with("START AT 1")
    );
    let mut ranked_req = sort.clone();
    ranked_req["filters"] = account_filters();
    assert!(
        success(
            &query.replace("'Invoices'[Billing Date]", "[Invoiced EUR]"),
            &ranked_req,
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATE([Invoiced EUR], KEEPFILTERS(")
    );
}

#[test]
fn unary_scalar_references_remain_visible() {
    for expression in ["-v", "+v", "NOT v"] {
        let query = format!(
            r#"EVALUATE VAR v = [Net sales EUR] VAR w = {expression} RETURN ROW("A", w, "B", [Invoiced EUR])"#
        );
        let analysis = run_analyze(&query, None, Some(&schema_value()));
        assert!(
            analysis["variables"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "w" && v["classification"] == "evaluation")
        );
        assert_eq!(true, analysis["capabilities"]["singleQueryHighlight"]);
        assert_eq!(
            "dualQuery",
            success(
                &query,
                &json!({ "highlightOutputs": [{"name":"A"}], "highlights": account_filters() }),
                None
            )["appliedStrategy"]["highlightMode"]
        );
    }
}

#[test]
fn parenthesized_tables_have_same_filter_placement() {
    let query = r#"EVALUATE VAR t = (CALCULATETABLE(Invoices)) RETURN ROW("N", COUNTROWS(t))"#;
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR t = (CALCULATETABLE(Invoices, KEEPFILTERS(")
    );
    assert!(
        success(
            "EVALUATE (CALCULATETABLE(Invoices))",
            &account_request(),
            None
        )["dax"]
            .as_str()
            .unwrap()
            .contains("EVALUATE (CALCULATETABLE(Invoices, KEEPFILTERS(")
    );
}

#[test]
fn computed_input_alias_prevents_partial_highlight() {
    for input in [
        r#"DISTINCT(UNION(ROW("Computed", [Net sales EUR]), ROW("Computed", [Invoiced EUR])))"#,
        r#"ADDCOLUMNS(VALUES('Account'[Key]), "Computed", [Net sales EUR])"#,
        r#"SUMMARIZECOLUMNS('Account'[Key], "Computed", [Net sales EUR])"#,
        r#"SELECTCOLUMNS(Invoices, "Computed", [Net sales EUR])"#,
    ] {
        let query = format!(
            r#"EVALUATE SELECTCOLUMNS({input}, "Sales", [Computed], "Invoiced", [Invoiced EUR])"#
        );
        let unknown = input.contains("UNION");
        assert_eq!(
            !unknown,
            run_analyze(&query, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
        );
        let mut request =
            json!({ "highlightOutputs": [{"name":"Invoiced"}], "highlights": account_filters() });
        if !unknown {
            request["highlightOutputs"] = json!([{"name":"Sales"},{"name":"Invoiced"}]);
        }
        let result = success(&query, &request, None);
        assert_eq!("dualQuery", result["appliedStrategy"]["highlightMode"]);
        assert!(!result["dax"].as_str().unwrap().contains("__hl_"));
    }
}

#[test]
fn specific_slot_precedes_empty_columns_catch_all() {
    let query = "EVALUATE CALCULATETABLE(Invoices, @Rest, @Types)";
    let result = success(
        query,
        &json!({
            "filters": [account_filters()[0], date_filter()],
            "config": {
                "parameters": {
                    "Rest": { "kind": "filterSlot", "columns": [] },
                    "Types": {
                        "kind": "filterSlot",
                        "column": account_type_field(),
                        "onEmpty": "error"
                    }
                }
            }
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.find("'Trend Date'").unwrap() < out.find("'Account'").unwrap());
}

#[test]
fn upstream_rank_resolves_input_names() {
    for (define, table, name) in [
        (
            "",
            r#"NATURALLEFTOUTERJOIN(ADDCOLUMNS(VALUES('Account'[Key]), "S", 1), VALUES('Account'[Key]))"#,
            "S",
        ),
        (
            "",
            r#"NATURALINNERJOIN(VALUES('Account'[Key]), ADDCOLUMNS(VALUES('Account'[Key]), "S", 1))"#,
            "S",
        ),
        (
            "",
            r#"SUMMARIZECOLUMNS('Account'[Key], "S", [Net sales EUR])"#,
            "S",
        ),
        ("", r#"ADDCOLUMNS(Invoices, "S", [Net sales EUR])"#, "S"),
        ("", r#"SELECTCOLUMNS(Invoices, "S", [Net sales EUR])"#, "S"),
        ("", "Invoices", "Billing Date"),
        (
            "DEFINE MEASURE 'Invoices'[Local Sales] = [Net sales EUR] ",
            "Invoices",
            "Local Sales",
        ),
    ] {
        let query = format!(
            r#"{define}EVALUATE SELECTCOLUMNS(TOPN(5, {table}, [{name}], DESC), "Sales", [{name}])"#
        );
        let result = success(&query, &json!({ "orderBy": [{ "alias": "Sales" }] }), None);
        let out = result["dax"].as_str().unwrap();
        assert!(out.contains(&format!("TOPN(5, {table}, [{name}], ASC)")));
        assert!(out.ends_with("ORDER BY [Sales] ASC"));
    }
}

#[test]
fn retained_rank_only_wraps_real_measures() {
    for (rank, measure) in [("[Invoiced EUR]", true), ("[Net sales EUR] * 2", false)] {
        let query = format!(
            "EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, \"X\", 'Invoices'[Billing Date], \"Net sales EUR\", [Net sales EUR]), [X], ASC, {rank}, DESC) ORDER BY [X] ASC, {rank} DESC"
        );
        let mut with_order = account_request();
        with_order["orderBy"] = json!([{ "alias": "X", "direction": "desc" }]);
        for request in [account_request(), with_order] {
            let result = success(&query, &request, None);
            let out = result["dax"].as_str().unwrap();
            if measure {
                assert!(out.contains(&format!("CALCULATE({rank}, KEEPFILTERS(")));
            } else {
                assert!(out.contains(&format!(", {rank}, DESC)")));
            }
        }
    }
}

#[test]
fn duplicate_resolved_sort_keys_use_first_direction() {
    let query = "EVALUATE TOPN(5, SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start]), 'Trend Date'[Year Month], ASC)";
    let result = success(
        query,
        &json!({
            "orderBy": [
                { "column": month_field() },
                { "column": { "table": "Trend Date", "column": "Month Start" }, "direction": "desc" }
            ]
        }),
        None,
    );
    assert!(
        result["dax"].as_str().unwrap().ends_with(
            "), 'Trend Date'[Month Start], ASC)\nORDER BY 'Trend Date'[Month Start] ASC"
        )
    );
}

#[test]
fn scalar_binding_cannot_feed_table_or_column_consumers() {
    let config = json!({ "parameters": { "A": { "kind": "scalar", "default": 42 } } });
    for expression in [
        "VAR v = @A RETURN v",
        r#"VAR v = @A RETURN ROW("N", COUNTROWS(v))"#,
        r#"VAR v = @A RETURN ROW("N", SUM(v))"#,
        r#"ROW("N", SUM(@A))"#,
        r#"ROW("N", STDEVX.P(@A, [Net sales EUR]))"#,
        r#"ROW("N", PERCENTILEX.EXC(@A, [Net sales EUR], 0.5))"#,
        r#"ROW("N", DISTINCTCOUNTNOBLANK(@A))"#,
    ] {
        let result = run_rewrite(
            &format!("EVALUATE {expression}"),
            &json!({ "config": config }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null(), "{expression}");
        assert!(has_diag(&result, "DAXR2021_BINDING"), "{expression}");
    }
}

#[test]
fn scalar_binding_can_supply_summarize_extension() {
    let config = json!({ "parameters": { "A": { "kind": "scalar", "default": 42 } } });
    let query = r#"EVALUATE SUMMARIZE(Invoices, 'Invoices'[Customer Key], "Threshold", @A)"#;
    assert_eq!(
        query.replace("@A", "42"),
        success(query, &json!({ "config": config }), None)["dax"]
    );
    let via_var = r#"EVALUATE VAR v = @A RETURN ROW("X", MAX(v, 0))"#;
    assert_eq!(
        via_var.replace("@A", "42"),
        success(via_var, &json!({ "config": config }), None)["dax"]
    );
}
