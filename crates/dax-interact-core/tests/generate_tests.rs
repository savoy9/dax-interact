mod common;

use common::*;
use serde_json::{Value, json};

fn check_and_rewrite<const N: usize>(query: &str, requests: [Value; N]) -> [String; N] {
    let schema = schema_value();
    let analysis = run_analyze(query, None, Some(&schema));
    assert_eq!("Canonical", analysis["tier"], "{query}\n{analysis}");
    assert_eq!(true, analysis["capabilities"]["crossFilter"]);
    assert_eq!(false, analysis["capabilities"]["singleQueryHighlight"]);
    requests.map(|request| {
        let result = success(query, &request, Some(&schema));
        assert_eq!("ok", result["status"], "{result}");
        result["dax"].as_str().unwrap().to_owned()
    })
}

fn trend_rewrites(query: &str) -> [String; 2] {
    check_and_rewrite(
        query,
        [account_request(), json!({"filters":[date_filter()]})],
    )
}

const ACCOUNT: &str = r#"TREATAS({ "Key Account" }, 'Account'[Account Type])"#;
const MONTH: &str = r#"TREATAS({ "2026-01" }, 'Trend Date'[Year Month])"#;

fn assert_filtered_iterator(iterator: &str, filter: &str, dax: &str) {
    assert_eq!(
        format!("EVALUATE CALCULATETABLE({iterator}, KEEPFILTERS({filter}))"),
        dax
    );
}

#[test]
fn spaceparts_trend_generate_row_filters_bounds_grain_and_measures() {
    let query = concat!(
        "EVALUATE\n",
        "VAR WindowStart = [Trend start month]\n",
        "VAR WindowEnd = [Trend end month]\n",
        "VAR Grain = SUMMARIZE(FILTER(ALL('Trend Date'), 'Trend Date'[Month Start] >= WindowStart && 'Trend Date'[Month Start] <= WindowEnd), 'Trend Date'[Year Month], 'Trend Date'[Month Start])\n",
        "RETURN GENERATE(Grain, ROW(\n",
        "    \"Sales\", [Trend Net sales EUR], \"Budget\", [Trend Budget EUR], \"ReturnsPct\", [Trend Returns & warranty %], \"OTD\", [Trend On-time delivery %]\n",
        "))\nORDER BY 'Trend Date'[Month Start] ASC"
    );
    let [slicer, cross_filter] = trend_rewrites(query);
    assert!(slicer.contains("VAR Grain = SUMMARIZE("), "{slicer}");
    assert!(
        cross_filter.contains("VAR Grain = CALCULATETABLE(SUMMARIZE("),
        "{cross_filter}"
    );
    let (_, tail) = query.split_once("RETURN ").unwrap();
    let (iterator, order) = tail.split_once("\nORDER BY").unwrap();
    for (dax, filter, sites) in [(slicer, ACCOUNT, 3), (cross_filter, MONTH, 4)] {
        assert!(dax.contains(&format!("VAR __ix_f1 = {filter}")), "{dax}");
        assert_eq!(sites, dax.matches("KEEPFILTERS(__ix_f1)").count(), "{dax}");
        assert!(
            dax.contains("VAR WindowStart = CALCULATE([Trend start month], KEEPFILTERS(__ix_f1))")
        );
        assert!(dax.contains("VAR WindowEnd = CALCULATE([Trend end month], KEEPFILTERS(__ix_f1))"));
        assert!(dax.contains("SUMMARIZE(FILTER(ALL('Trend Date'),"), "{dax}");
        assert!(
            dax.ends_with(&format!(
                "RETURN CALCULATETABLE({iterator}, KEEPFILTERS(__ix_f1))\nORDER BY{order}"
            )),
            "{dax}"
        );
    }
}

#[test]
fn generate_keeps_row_and_local_evaluations_inside_the_iterator() {
    for op in ["GENERATE", "GENERATEALL"] {
        for inner in [
            r#"ROW("N", [Net sales EUR])"#,
            r#"VAR n = [Net sales EUR] RETURN ROW("N", n, "Twice", n * 2)"#,
        ] {
            let iterator = format!("{op}(VALUES('Trend Date'[Year Month]), {inner})");
            let [slicer, cross_filter] = trend_rewrites(&format!("EVALUATE {iterator}"));
            assert_filtered_iterator(&iterator, ACCOUNT, &slicer);
            assert_filtered_iterator(&iterator, MONTH, &cross_filter);
        }
    }
}

#[test]
fn generate_preserves_untransitioned_inner_expressions() {
    for op in ["GENERATE", "GENERATEALL"] {
        for inner in [
            r#"ROW("N", COUNTROWS('Account'))"#,
            r#"VAR n = COUNTROWS('Account') RETURN ROW("N", n)"#,
            r#"ROW("N", COUNTROWS('Account'), "PerKey", CALCULATE(COUNTROWS('Account')))"#,
            "VALUES('Account'[Account Type])",
            "VAR types = VALUES('Account'[Account Type]) RETURN types",
        ] {
            let iterator = format!("{op}(VALUES('Account'[Key]), {inner})");
            let selection = json!({"filters":[{"kind":"set", "column":account_type_field(), "values":["A","B"]}]});
            let [dax] = check_and_rewrite(&format!("EVALUATE {iterator}"), [selection]);
            assert_eq!(
                format!(
                    "DEFINE\nVAR __ix_f1 = TREATAS({{ \"A\", \"B\" }}, 'Account'[Account Type])\nEVALUATE CALCULATETABLE({iterator}, KEEPFILTERS(__ix_f1))"
                ),
                dax
            );
        }
    }
}

#[test]
fn generate_filters_an_earlier_table_used_only_by_an_inner_local() {
    for op in ["GENERATE", "GENERATEALL"] {
        let iterator = format!(
            r#"{op}(VALUES('Account'[Key]), VAR n = COUNTROWS(typesG) RETURN ROW("N", n))"#
        );
        let types = "VALUES('Account'[Account Type])";
        let query = format!("EVALUATE VAR typesG = {types} RETURN {iterator}");
        let [dax] = check_and_rewrite(&query, [account_request()]);
        assert_eq!(
            format!(
                "DEFINE\nVAR __ix_f1 = {ACCOUNT}\nEVALUATE VAR typesG = CALCULATETABLE({types}, KEEPFILTERS(__ix_f1)) RETURN CALCULATETABLE({iterator}, KEEPFILTERS(__ix_f1))"
            ),
            dax
        );
    }
}

#[test]
fn generate_preserves_empty_and_many_row_inner_tables() {
    for op in ["GENERATE", "GENERATEALL"] {
        for predicate in ["FALSE()", "TRUE()"] {
            let iterator = format!(
                "{op}(VALUES('Trend Date'[Year Month]), FILTER(VALUES('Account'[Key]), {predicate}))"
            );
            let [slicer, cross_filter] = trend_rewrites(&format!("EVALUATE {iterator}"));
            assert_filtered_iterator(&iterator, ACCOUNT, &slicer);
            assert_filtered_iterator(&iterator, MONTH, &cross_filter);
        }
    }
}

#[test]
fn generate_filters_both_topn_rankings_before_selection() {
    // Global: B (110) / B1 (90). East: A (40) / A2 (40). Verify placement, not live results.
    let scores = concat!(
        "DEFINE MEASURE 'Invoices'[Score] =\n",
        "VAR eastOnly = SELECTEDVALUE('Regions'[System]) = \"east\"\n",
        "RETURN SUMX(VALUES('Products'[Product Name]), SWITCH('Products'[Product Name], ",
        "\"A1\", IF(eastOnly, 0, 60), \"A2\", 40, \"B1\", IF(eastOnly, 0, 90), \"B2\", 20))\n"
    );
    let ranks = concat!(
        "GENERATE(",
        "TOPN(1, VALUES('Product Type'[Type]), [Score], DESC), ",
        "TOPN(1, VALUES('Products'[Product Name]), [Score], DESC))"
    );
    let request = json!({"filters": [{"kind":"set", "column":{"table":"Regions","column":"System"}, "values":["east"]}]});
    let [dax] = check_and_rewrite(&format!("{scores}EVALUATE {ranks}"), [request]);
    assert_filtered_iterator(
        ranks,
        r#"TREATAS({ "east" }, 'Regions'[System])"#,
        dax.strip_prefix(scores).unwrap(),
    );
}

#[test]
fn generate_preserves_untransitioned_ranks_in_earlier_topn() {
    let top = "TOPN(1, VALUES('Account'[Key]), COUNTROWS('Invoices'), DESC)";
    for op in ["GENERATE", "GENERATEALL"] {
        let iterator = format!(r#"{op}(winners, ROW("N", 1))"#);
        let query = format!("EVALUATE VAR winners = {top} RETURN {iterator}");
        let [dax] = check_and_rewrite(&query, [account_request()]);
        assert_eq!(
            format!(
                "EVALUATE VAR winners = CALCULATETABLE({top}, KEEPFILTERS({ACCOUNT})) RETURN {iterator}"
            ),
            dax
        );
    }
}

#[test]
fn generate_keeps_nonvisual_targets_in_both_summaries() {
    let mut request = account_request();
    request["filters"][0]["mode"] = json!("nonVisual");
    let query = "EVALUATE VAR keysG = SUMMARIZECOLUMNS('Account'[Key]) RETURN GENERATE(keysG, SUMMARIZECOLUMNS('Account'[Account Type]))";
    let [dax] = check_and_rewrite(query, [request]);
    assert_eq!(2, dax.matches("NONVISUAL(").count(), "{dax}");
    assert!(
        dax.contains("SUMMARIZECOLUMNS('Account'[Key], NONVISUAL("),
        "{dax}"
    );
    assert!(
        dax.contains("SUMMARIZECOLUMNS('Account'[Account Type], NONVISUAL("),
        "{dax}"
    );
    assert!(!dax.contains("CALCULATETABLE("), "{dax}");
}

#[test]
fn scalar_generate_does_not_change_reset_placement_for_a_shared_input() {
    let schema = schema_value();
    for source in ["keysG", "GENERATE(keysG, VALUES('Trend Date'[Year Month]))"] {
        let query = format!(
            r#"EVALUATE VAR keysG = CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')) RETURN ADDCOLUMNS(keysG, "S", [Net sales EUR], "Pairs", COUNTROWS({source}))"#
        );
        let result = success(&query, &account_request(), Some(&schema));
        let dax = result["dax"].as_str().unwrap();
        assert!(dax.contains("VAR keysG = CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account'), KEEPFILTERS(__ix_f1))"), "{dax}");
    }
}

#[test]
fn generate_filters_shared_projections_regardless_of_operand_order() {
    let projection = r#"SELECTCOLUMNS(VALUES('Products'[Key]), "K", 'Products'[Key], "Flag", ISFILTERED('Account'[Account Type]))"#;
    let count = r#"ROW("N", COUNTROWS(keysG))"#;
    for op in ["GENERATE", "GENERATEALL"] {
        for rows in ["keysG", r#"ADDCOLUMNS(keysG, "Extra", 1)"#] {
            for (outer, inner) in [(count, rows), (rows, count)] {
                let iterator = format!("{op}({outer}, {inner})");
                let query = format!("EVALUATE VAR keysG = {projection} RETURN {iterator}");
                let [dax] = check_and_rewrite(&query, [account_request()]);
                assert_eq!(
                    format!(
                        "DEFINE\nVAR __ix_f1 = {ACCOUNT}\nEVALUATE VAR keysG = CALCULATETABLE({projection}, KEEPFILTERS(__ix_f1)) RETURN CALCULATETABLE({iterator}, KEEPFILTERS(__ix_f1))"
                    ),
                    dax
                );
            }
        }
    }
}

#[test]
fn generate_reuses_a_shared_table_and_preserves_local_resets() {
    let pairs = concat!(
        "GENERATE(SELECTCOLUMNS(keysG, \"K\", 'Account'[Key]), ",
        "VAR n = CALCULATE([Net sales EUR], REMOVEFILTERS('Account')) RETURN ROW(\"N\", n, \"Count\", COUNTROWS(keysG)))"
    );
    let total = r#"ADDCOLUMNS(pairs, "Total", [Net sales EUR])"#;
    let query =
        format!("EVALUATE VAR keysG = VALUES('Account'[Key]) VAR pairs = {pairs} RETURN {total}");
    let [dax] = check_and_rewrite(&query, [account_request()]);
    assert_eq!(
        1,
        dax.matches("CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(")
            .count(),
        "{dax}"
    );
    assert!(dax.ends_with(&format!("VAR pairs = CALCULATETABLE({pairs}, KEEPFILTERS(__ix_f1)) RETURN CALCULATETABLE({total}, KEEPFILTERS(__ix_f1))")), "{dax}");
}

#[test]
fn nested_generate_preserves_the_reset_and_the_outer_row_reference() {
    let query = concat!(
        "EVALUATE GENERATE(VALUES('Trend Date'[Year Month]), ",
        "GENERATEALL(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')), ",
        "ROW(\"Month\", 'Trend Date'[Year Month], \"Sales\", [Net sales EUR])))"
    );
    let [dax] = check_and_rewrite(query, [account_request()]);
    assert_filtered_iterator(query.strip_prefix("EVALUATE ").unwrap(), ACCOUNT, &dax);
}

#[test]
fn generate_refuses_unsupported_arguments_and_paired_highlights() {
    let schema = schema_value();
    for args in [
        r#"UNION(Invoices, Invoices), ROW("N", [Net sales EUR])"#,
        r#"ROW("N", [Net sales EUR]), UNION(Invoices, Invoices)"#,
        "VALUES('Account'[Key]),\n-- @dax-interact: ignore-filters\nVALUES('Account'[Account Type])",
    ] {
        let query = format!("EVALUATE GENERATE({args})");
        let analysis = run_analyze(&query, None, Some(&schema));
        assert_eq!(false, analysis["capabilities"]["crossFilter"]);
        let result = run_rewrite(&query, &account_request(), Some(&schema));
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
    let result = run_rewrite(
        r#"EVALUATE GENERATEALL(VALUES('Account'[Key]), ROW("N", [Net sales EUR]))"#,
        &json!({"highlightOutputs": [{"name":"N"}], "highlights": account_filters(), "highlightMode":"singleQuery"}),
        Some(&schema),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag(
        &result,
        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
    ));
}
