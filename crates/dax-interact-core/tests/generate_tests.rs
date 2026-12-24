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
    for dax in [slicer, cross_filter] {
        assert!(
            dax.contains("VAR WindowStart = CALCULATE([Trend start month], KEEPFILTERS(__ix_f1))")
        );
        assert!(dax.contains("VAR WindowEnd = CALCULATE([Trend end month], KEEPFILTERS(__ix_f1))"));
        assert!(dax.contains("SUMMARIZE(FILTER(ALL('Trend Date'),"), "{dax}");
        assert!(
            dax.contains("RETURN GENERATE(Grain, CALCULATETABLE(ROW("),
            "{dax}"
        );
        assert!(dax.ends_with("), KEEPFILTERS(__ix_f1)))\nORDER BY 'Trend Date'[Month Start] ASC"));
    }
}

#[test]
fn generate_keeps_row_and_local_evaluations_inside_the_iterator() {
    for op in ["GENERATE", "GENERATEALL"] {
        for (inner, expected) in [
            (
                r#"ROW("N", [Net sales EUR])"#,
                r#"CALCULATETABLE(ROW("N", [Net sales EUR]), KEEPFILTERS("#,
            ),
            (
                r#"VAR n = [Net sales EUR] RETURN ROW("N", n, "Twice", n * 2)"#,
                "VAR n = CALCULATE([Net sales EUR], KEEPFILTERS(",
            ),
        ] {
            let query = format!("EVALUATE {op}(VALUES('Trend Date'[Year Month]), {inner})");
            let [slicer, cross_filter] = trend_rewrites(&query);
            for (dax, grain, sites) in [
                (slicer, "VALUES('Trend Date'[Year Month])", 1),
                (
                    cross_filter,
                    "CALCULATETABLE(VALUES('Trend Date'[Year Month]), KEEPFILTERS(__ix_f1))",
                    2,
                ),
            ] {
                assert!(
                    dax.contains(&format!("EVALUATE {op}({grain}, {expected}")),
                    "{dax}"
                );
                assert_eq!(sites, dax.matches("KEEPFILTERS(").count(), "{dax}");
                if inner.starts_with("VAR") {
                    assert!(dax.ends_with(r#"RETURN ROW("N", n, "Twice", n * 2))"#));
                }
            }
        }
    }
}

#[test]
fn generate_preserves_empty_and_many_row_inner_tables() {
    for op in ["GENERATE", "GENERATEALL"] {
        for predicate in ["FALSE()", "TRUE()"] {
            let query = format!(
                "EVALUATE {op}(VALUES('Trend Date'[Year Month]), FILTER(VALUES('Account'[Key]), {predicate}))"
            );
            let [slicer, cross_filter] = trend_rewrites(&query);
            assert!(slicer.contains(&format!(
                "EVALUATE {op}(VALUES('Trend Date'[Year Month]), FILTER(CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS("
            )), "{slicer}");
            assert!(slicer.ends_with(&format!(", {predicate}))")));
            assert!(cross_filter.contains(&format!(
                "EVALUATE {op}(CALCULATETABLE(VALUES('Trend Date'[Year Month]), KEEPFILTERS("
            )));
            assert!(
                cross_filter.ends_with(&format!(", FILTER(VALUES('Account'[Key]), {predicate}))"))
            );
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
        "EVALUATE GENERATE(",
        "TOPN(1, VALUES('Product Type'[Type]), [Score], DESC), ",
        "TOPN(1, VALUES('Products'[Product Name]), [Score], DESC))"
    );
    let request = json!({"filters": [{"kind":"set", "column":{"table":"Regions","column":"System"}, "values":["east"]}]});
    let [dax] = check_and_rewrite(&format!("{scores}{ranks}"), [request]);
    assert!(
        dax.contains(r#"VAR __ix_f1 = TREATAS({ "east" }, 'Regions'[System])"#),
        "{dax}"
    );
    assert!(
        dax.ends_with(&ranks.replace("[Score]", "CALCULATE([Score], KEEPFILTERS(__ix_f1))")),
        "{dax}"
    );
}

#[test]
fn generate_reuses_a_shared_table_and_preserves_local_resets() {
    let query = concat!(
        "EVALUATE VAR keysG = VALUES('Account'[Key]) ",
        "VAR pairs = GENERATE(SELECTCOLUMNS(keysG, \"K\", 'Account'[Key]), ",
        "VAR n = CALCULATE([Net sales EUR], REMOVEFILTERS('Account')) RETURN ROW(\"N\", n, \"Count\", COUNTROWS(keysG))) ",
        "RETURN ADDCOLUMNS(pairs, \"Total\", [Net sales EUR])"
    );
    let [dax] = check_and_rewrite(query, [account_request()]);
    assert_eq!(
        1,
        dax.matches("CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(")
            .count(),
        "{dax}"
    );
    assert!(dax.contains("VAR pairs = GENERATE(SELECTCOLUMNS(keysG, \"K\", 'Account'[Key]), VAR n = CALCULATE(CALCULATE([Net sales EUR], REMOVEFILTERS('Account')), KEEPFILTERS(__ix_f1)) RETURN CALCULATETABLE(ROW("), "{dax}");
    assert!(dax.contains("COUNTROWS(keysG)"));
}

#[test]
fn nested_generate_preserves_the_reset_and_the_outer_row_reference() {
    let query = concat!(
        "EVALUATE GENERATE(VALUES('Trend Date'[Year Month]), ",
        "GENERATEALL(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')), ",
        "ROW(\"Month\", 'Trend Date'[Year Month], \"Sales\", [Net sales EUR])))"
    );
    let [dax] = check_and_rewrite(query, [account_request()]);
    assert!(dax.contains("GENERATEALL(CALCULATETABLE(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')), KEEPFILTERS(__ix_f1)), "), "{dax}");
    assert!(dax.ends_with("CALCULATETABLE(ROW(\"Month\", 'Trend Date'[Year Month], \"Sales\", [Net sales EUR]), KEEPFILTERS(__ix_f1))))"), "{dax}");
}

#[test]
fn generate_refuses_unsupported_arguments_and_paired_highlights() {
    let schema = schema_value();
    for args in [
        r#"UNION(Invoices, Invoices), ROW("N", [Net sales EUR])"#,
        r#"ROW("N", [Net sales EUR]), UNION(Invoices, Invoices)"#,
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
        &json!({"highlights": account_filters(), "highlightMode":"singleQuery"}),
        Some(&schema),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag(
        &result,
        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
    ));
}
