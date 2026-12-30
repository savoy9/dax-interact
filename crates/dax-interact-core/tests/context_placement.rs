mod common;

use common::*;
use serde_json::{Value, json};

fn filtered(query: &str, request: &Value) -> String {
    success(query, request, None)["dax"]
        .as_str()
        .unwrap()
        .into()
}

fn key_order() -> Value {
    let mut request = account_request();
    request["orderBy"] = json!([{"column":{"table":"Account","column":"Key"}}]);
    request
}

#[test]
fn bound_join_filters_context_reading_operands() {
    let proj = r#"SELECTCOLUMNS(VALUES('Trend Date'[Month Start]), "D", 'Trend Date'[Month Start], "Flag", ISFILTERED('Account'[Account Type]))"#;
    let keys =
        r#"SELECTCOLUMNS(VALUES('Trend Date'[Month Start]), "D", 'Trend Date'[Month Start])"#;
    for (left, right) in [(proj, keys), (keys, proj)] {
        let q = format!(
            r#"EVALUATE VAR g = FILTER(NATURALINNERJOIN({left}, {right}), [Flag]) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#
        );
        let dax = filtered(&q, &account_request());
        assert!(
            dax.contains(&format!("CALCULATETABLE({proj}, KEEPFILTERS(")),
            "{dax}"
        );
        assert!(!dax.contains(&format!("CALCULATETABLE({keys},")), "{dax}");
    }
}

#[test]
fn bound_reset_expands_to_lookup_tables() {
    let q = r#"EVALUATE VAR g = FILTER(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Invoices')), TRUE()) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#;
    let dax = filtered(q, &account_request());
    assert!(
        dax.contains("REMOVEFILTERS('Invoices')), KEEPFILTERS("),
        "{dax}"
    );
}

#[test]
fn bound_predicate_preserves_highlight_grain() {
    let q = r#"EVALUATE VAR g = FILTER(VALUES('Trend Date'[Month Start]), [Net sales EUR] > 100) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#;
    for mode in ["dualQuery", "highlightOnly", "singleQuery"] {
        let result = success(
            q,
            &json!({"highlightMode":mode,"highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]}),
            None,
        );
        let dax = result["highlightDax"]
            .as_str()
            .unwrap_or_else(|| result["dax"].as_str().unwrap());
        assert!(
            dax.contains(
                "VAR g = FILTER(VALUES('Trend Date'[Month Start]), [Net sales EUR] > 100) RETURN"
            ),
            "{dax}"
        );
        if mode == "singleQuery" {
            assert!(
                dax.contains("\"__hl_Sales\", CALCULATE([Net sales EUR], KEEPFILTERS("),
                "{dax}"
            );
        } else {
            assert!(
                dax.contains(
                    "RETURN CALCULATETABLE(ADDCOLUMNS(g, \"Sales\", [Net sales EUR]), KEEPFILTERS("
                ),
                "{dax}"
            );
        }
    }
    assert!(filtered(q, &account_request()).contains("VAR g = CALCULATETABLE(FILTER("));
}

#[test]
fn highlighted_predicate_keeps_its_projected_input() {
    let grain =
        r#"FILTER(ADDCOLUMNS(VALUES('Trend Date'[Month Start]), "S", [Net sales EUR]), [S] > 100)"#;
    let q = format!(r#"EVALUATE VAR g = {grain} RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#);
    let request = json!({"highlightMode":"dualQuery","highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
    let result = success(&q, &request, None);
    let dax = result["highlightDax"].as_str().unwrap();
    assert!(
        dax.contains(grain) && dax.contains("RETURN CALCULATETABLE(ADDCOLUMNS(g,"),
        "{dax}"
    );
    assert!(filtered(&q, &account_request()).contains("FILTER(CALCULATETABLE(ADDCOLUMNS("));
    let bound = r#"EVALUATE VAR t = ADDCOLUMNS(VALUES('Trend Date'[Month Start]), "S", [Net sales EUR]) VAR g = FILTER(t, [S] > 100) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#;
    let result = success(bound, &request, None);
    let dax = result["highlightDax"].as_str().unwrap();
    assert!(
        dax.contains("VAR t = ADDCOLUMNS(") && dax.contains("RETURN CALCULATETABLE(ADDCOLUMNS(g,"),
        "{dax}"
    );
}

#[test]
fn bound_all_intersects_before_projecting_multiple_columns() {
    let q = r#"EVALUATE VAR g = FILTER(ALL('Account'[Key]), 'Account'[Key] > 0) RETURN SELECTCOLUMNS(g, "K", 'Account'[Key], "Copy", 'Account'[Key])"#;
    let request = json!({"filters":[{"kind":"set","column":{"table":"Account","column":"Key"},"values":[1]}]});
    let dax = filtered(q, &request);
    assert!(dax.contains("INTERSECT(ALL('Account'[Key]),"), "{dax}");
    let wrapped = q.replace("\"Copy\", 'Account'[Key]", "\"Copy\", ('Account'[Key])");
    assert!(filtered(&wrapped, &request).contains("INTERSECT(ALL('Account'[Key]),"));
}

#[test]
fn enumerated_aliases_cannot_collide_with_extensions() {
    let q = r#"EVALUATE VAR g = FILTER(ALL('Account'[Key]), 'Account'[Key] > 0) RETURN ADDCOLUMNS(SELECTCOLUMNS(g, "K", 'Account'[Key], "Copy", 'Account'[Key]), "copy", 1)"#;
    let request = json!({"filters":[{"kind":"set","column":{"table":"Account","column":"Key"},"values":[1]}]});
    let result = run_rewrite(q, &request, Some(&schema_value()));
    assert!(
        has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET") && result["dax"].is_null(),
        "{result}"
    );
    assert!(filtered(&q.replace("\"copy\"", "\"Other\""), &request).contains("INTERSECT(ALL("));
}

#[test]
fn partial_tuple_reset_cannot_overwrite_the_other_field() {
    let q = r#"EVALUATE VAR g = FILTER(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account'[Key]), 'Account'[Account Type] = "A"), TRUE()) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#;
    let request = json!({"filters":[{"kind":"set","operator":"tupleSet","columns":[{"table":"Account","column":"Key"},account_type_field()],"values":[[1,"B"]]}]});
    let dax = filtered(q, &request);
    assert!(dax.contains(r#"'Account'[Account Type] = "A", KEEPFILTERS(SUMMARIZE(__ix_f1, 'Account'[Account Type]))), KEEPFILTERS(__ix_f1)"#),"{dax}");
    let full = filtered(
        &q.replace("REMOVEFILTERS('Account'[Key])", "REMOVEFILTERS('Account')"),
        &request,
    );
    assert!(!full.contains("SUMMARIZE("), "{full}");
    let unaffected = filtered(
        &q.replace("REMOVEFILTERS('Account'[Key])", "REMOVEFILTERS('Products')"),
        &request,
    );
    assert!(
        unaffected.contains(r#"'Account'[Account Type] = "A", KEEPFILTERS(__ix_f1)"#),
        "{unaffected}"
    );
}

#[test]
fn partial_tuple_reaches_nested_calculation_without_restoring_the_reset_key() {
    let request = json!({"filters":[{"kind":"set","operator":"tupleSet","columns":[{"table":"Account","column":"Key"},account_type_field()],"values":[[1,"B"]]}]});
    let nested = r#"CALCULATETABLE(CALCULATETABLE(VALUES('Account'[Key]), 'Account'[Account Type] = "A"), REMOVEFILTERS('Account'[Key]))"#;
    let grouped = filtered(&format!("EVALUATE {nested}"), &request);
    assert!(
        grouped.contains(r#"'Account'[Account Type] = "A", KEEPFILTERS(__ix_f1)"#),
        "{grouped}"
    );
    let q = format!(
        r#"EVALUATE VAR g = FILTER({nested}, TRUE()) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#
    );
    let dax = filtered(&q, &request);
    assert!(dax.contains(r#"'Account'[Account Type] = "A", KEEPFILTERS(SUMMARIZE(__ix_f1, 'Account'[Account Type])))"#), "{dax}");
    let reset = filtered(
        &q.replace(
            r#"'Account'[Account Type] = "A""#,
            "REMOVEFILTERS('Account'[Account Type])",
        ),
        &request,
    );
    assert!(
        !reset.contains("REMOVEFILTERS('Account'[Account Type]), KEEPFILTERS("),
        "{reset}"
    );
    let mixed = filtered(
        r#"EVALUATE CALCULATETABLE(ADDCOLUMNS(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account'[Account Type])), "Sales", [Net sales EUR]), REMOVEFILTERS('Account'[Key]))"#,
        &request,
    );
    assert!(
        mixed.contains("REMOVEFILTERS('Account'[Account Type])),"),
        "{mixed}"
    );
}

#[test]
fn dynamic_rank_honors_enclosing_reset() {
    let q = r#"EVALUATE VAR g = FILTER(VALUES('Account'[Key]), TRUE()) RETURN CALCULATETABLE(ADDCOLUMNS(TOPN(1, g, [Net sales EUR], DESC), "Sales", [Net sales EUR]), REMOVEFILTERS('Product Type'))"#;
    let request = json!({"filters":[{"kind":"set","column":{"table":"Product Type","column":"Type"},"values":["A"]}],"orderBy":[{"alias":"Sales","direction":"desc"}]});
    let dax = filtered(q, &request);
    assert!(dax.contains("TOPN(1, g, [Net sales EUR], DESC)"), "{dax}");
}

#[test]
fn retained_rank_replays_outer_reset_placement() {
    let q = "EVALUATE VAR g = FILTER(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')), TRUE()) VAR n = COUNTROWS(g) RETURN TOPN(5, SUMMARIZECOLUMNS('Account'[Key]), 'Account'[Key], ASC, n, DESC) ORDER BY 'Account'[Key] ASC, n DESC";
    let dax = filtered(q, &key_order());
    assert!(
        dax.contains("REMOVEFILTERS('Account')), KEEPFILTERS("),
        "{dax}"
    );
    let mut mixed = key_order();
    mixed["filters"] = json!([account_filters()[0],{"kind":"set","column":{"table":"Account","column":"Key"},"values":[1]}]);
    let dax = filtered(
        &q.replace("REMOVEFILTERS('Account')", "REMOVEFILTERS('Account'[Key])"),
        &mixed,
    );
    assert!(
        dax.contains("REMOVEFILTERS('Account'[Key]), KEEPFILTERS(__ix_f1)), KEEPFILTERS(__ix_f2))"),
        "{dax}"
    );
}

#[test]
fn bound_distinct_column_is_not_a_table_target() {
    let q = r#"EVALUATE VAR g = FILTER(DISTINCT('Account'[Key]), TRUE()) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#;
    let dax = filtered(q, &account_request());
    assert!(
        dax.contains("CALCULATETABLE(DISTINCT('Account'[Key]), KEEPFILTERS("),
        "{dax}"
    );
}

#[test]
fn generate_wrappers_keep_summary_under_reset() {
    for op in ["GENERATE", "GENERATEALL"] {
        let summary = "CALCULATETABLE(SUMMARIZECOLUMNS('Account'[Key]), REMOVEFILTERS('Account'))";
        for inner in [
            format!("DISTINCT({summary})"),
            format!(r#"ADDCOLUMNS({summary}, "N", 1)"#),
        ] {
            let q = format!("EVALUATE {op}(VALUES('Trend Date'[Year Month]), {inner})");
            let dax = filtered(&q, &account_request());
            assert!(
                dax.contains(summary) && dax.contains("KEEPFILTERS("),
                "{dax}"
            );
            let mut request = account_request();
            request["filters"][0]["mode"] = json!("nonVisual");
            let grouped = filtered(&q, &request);
            assert!(
                grouped.contains("SUMMARIZECOLUMNS('Account'[Key], NONVISUAL("),
                "{grouped}"
            );
        }
    }
}

#[test]
fn scalar_bound_generate_does_not_change_shared_keys() {
    for op in ["GENERATE", "GENERATEALL"] {
        let q = format!(
            r#"EVALUATE VAR keysG = CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')) VAR pairs = {op}(keysG, VALUES('Trend Date'[Year Month])) RETURN ADDCOLUMNS(keysG, "S", [Net sales EUR], "Pairs", COUNTROWS(pairs))"#
        );
        let dax = filtered(&q, &account_request());
        assert!(
            dax.contains("REMOVEFILTERS('Account'), KEEPFILTERS("),
            "{dax}"
        );
    }
}

#[test]
fn earlier_topn_consumer_does_not_hide_iterator_input() {
    for op in ["GENERATE", "GENERATEALL"] {
        let q = format!(
            r#"EVALUATE VAR keysG = SELECTCOLUMNS(VALUES('Products'[Key]), "K", 'Products'[Key], "Flag", ISFILTERED('Account'[Account Type])) RETURN TOPN(COUNTROWS(keysG), {op}(keysG, ROW("N", 1)), [K], ASC)"#
        );
        let dax = filtered(&q, &account_request());
        assert!(
            dax.contains("VAR keysG = CALCULATETABLE(SELECTCOLUMNS("),
            "{dax}"
        );
        for count in ["5", "5 + 0 * COUNTROWS(k)"] {
            let q = format!(
                r#"EVALUATE VAR k = CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account')) RETURN TOPN({count}, {op}(k, ROW("N", 1)), 'Account'[Key], ASC)"#
            );
            let dax = filtered(&q, &account_request());
            assert!(
                dax.contains("REMOVEFILTERS('Account')), KEEPFILTERS("),
                "{dax}"
            );
        }
    }
}

#[test]
fn inline_rank_guards_cover_candidate_dependencies_and_forced_scopes() {
    let request = json!({"highlightMode":"highlightOnly","highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
    for left in [
        "TOPN(1, FILTER(VALUES('Trend Date'[Month Start]), [Net sales EUR] > 100), 'Trend Date'[Month Start], ASC)",
        "TOPN(1, GENERATESERIES(1, [Invoice line count]), [Value], DESC)",
        "TOPN(1, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC)",
    ] {
        for hint in ["-- @dax-interact: filter-target\n", ""] {
            let q = format!("EVALUATE\n{hint}GENERATE({left}, ROW(\"Sales\", [Net sales EUR]))");
            let result = run_rewrite(&q, &request, Some(&schema_value()));
            assert!(
                has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET") && result["dax"].is_null(),
                "{q}: {result}"
            );
            assert!(filtered(&q, &account_request()).contains("CALCULATETABLE(GENERATE("));
        }
    }
    let q = r#"EVALUATE GENERATE(TOPN(1, FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] > DATE(2025,1,1)), 'Trend Date'[Month Start], ASC), ROW("Sales", [Net sales EUR]))"#;
    success(q, &request, None);
    let scalar = "EVALUATE\n-- @dax-interact: filter-target\nGENERATE(VALUES('Trend Date'[Month Start]), ROW(\"Sales\", COUNTROWS(TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC))))";
    success(scalar, &request, None);
}

#[test]
fn generated_subset_cannot_rerank_the_baseline() {
    for op in ["GENERATE", "GENERATEALL"] {
        let ranked = "TOPN(1, VALUES('Product Type'[Type]), [Net sales EUR], DESC)";
        let ranked_projection = r#"TOPN(1, ADDCOLUMNS(VALUES('Products'[Product Name]), "Sales", [Net sales EUR]), [Sales], DESC)"#;
        let row = r#"ROW("Sales", [Net sales EUR])"#;
        let keys = "VALUES('Trend Date'[Month Start])";
        for mode in ["dualQuery", "highlightOnly", "auto"] {
            let request = json!({"highlightMode":mode,"baselineCached":true,"highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
            for (left, right) in [
                (ranked, ranked_projection),
                (ranked, row),
                (keys, ranked_projection),
            ] {
                let q = format!("EVALUATE {op}({left}, {right})");
                let result = run_rewrite(&q, &request, Some(&schema_value()));
                assert!(
                    has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET")
                        && result["dax"].is_null()
                        && result["highlightDax"].is_null(),
                    "{result}"
                );
                assert!(
                    filtered(&q, &account_request()).contains(&format!("CALCULATETABLE({op}("))
                );
            }
            for left in [
                keys,
                "TOPN(1, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC)",
                r#"TOPN(1, ADDCOLUMNS(VALUES('Trend Date'[Month Start]), "Unranked", SUM('Invoices'[Net Invoice Value])), 'Trend Date'[Month Start], ASC)"#,
            ] {
                let q = format!("EVALUATE {op}({left}, {row})");
                success(&q, &request, None);
            }
            let bound = format!(
                "EVALUATE\n-- @dax-interact: ignore-filters\nVAR winners = {ranked} RETURN {op}(winners, {row})"
            );
            let result = success(&bound, &request, None);
            let subset = result["highlightDax"]
                .as_str()
                .unwrap_or_else(|| result["dax"].as_str().unwrap());
            assert!(
                subset.contains(&format!(
                    "VAR winners = {ranked} RETURN CALCULATETABLE({op}("
                )),
                "{subset}"
            );
        }
    }
}

#[test]
fn window_grain_intersects_the_selected_month() {
    let q = r#"EVALUATE VAR g = SUMMARIZE(FILTER(ALL('Trend Date'), 'Trend Date'[Month Start] >= DATE(2025,1,1)), 'Trend Date'[Year Month]) RETURN GENERATE(g, ROW("Sales", [Net sales EUR]))"#;
    let dax = filtered(q, &json!({"filters":[date_filter()]}));
    assert!(
        dax.contains(
            "FILTER(CALCULATETABLE('Trend Date', ALL('Trend Date'), KEEPFILTERS(__ix_f1)),"
        ),
        "{dax}"
    );
    assert!(filtered(q, &account_request()).contains("FILTER(ALL('Trend Date'),"));
    let window = q
        .split_once("g = ")
        .unwrap()
        .1
        .split_once(" RETURN")
        .unwrap()
        .0;
    for query in [
        q.replace("ALL('Trend Date')", "(ALL('Trend Date'))"),
        format!(r#"EVALUATE GENERATE({window}, ROW("Sales", [Net sales EUR]))"#),
    ] {
        let dax = filtered(&query, &json!({"filters":[date_filter()]}));
        assert!(
            dax.contains("CALCULATETABLE('Trend Date', ALL('Trend Date'), KEEPFILTERS("),
            "{dax}"
        );
    }
}

#[test]
fn forced_prebound_topn_is_the_only_target() {
    for op in ["GENERATE", "GENERATEALL"] {
        let q = format!(
            "EVALUATE\n-- @dax-interact: filter-target\nVAR winners = TOPN(1, VALUES('Account'[Key]), COUNTROWS('Invoices'), DESC) RETURN {op}(winners, ROW(\"N\", COUNTROWS('Account')))"
        );
        let dax = filtered(&q, &account_request());
        assert!(
            dax.contains("VAR winners = CALCULATETABLE(TOPN(")
                && dax.contains(&format!("RETURN {op}(")),
            "{dax}"
        );
    }
}

fn grouped(n: &str) -> String {
    let q = format!(
        r#"EVALUATE CALCULATETABLE({n} RETURN SUMMARIZECOLUMNS('Account'[Key], "N", n), REMOVEFILTERS('Account'))"#
    );
    filtered(&q, &account_request())
}

#[test]
fn literal_count_keeps_grouping() {
    for binding in [
        "VAR t = {1,2} VAR n = COUNTROWS(t)",
        r#"VAR n = COUNTROWS(DATATABLE("K", INTEGER, {{1},{2}}))"#,
    ] {
        let dax = grouped(binding);
        assert!(
            dax.contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS("),
            "{dax}"
        );
    }
}

#[test]
fn literal_iterator_keeps_grouping() {
    for binding in ["VAR n = SUMX({1,2}, 1)", "VAR t = {1,2} VAR n = SUMX(t, 1)"] {
        let dax = grouped(binding);
        assert!(
            dax.contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS("),
            "{dax}"
        );
    }
    for expr in [
        "SUMX({1,2}, [Value])",
        "SUMX(DATATABLE(\"K\", INTEGER, {{1},{2}}), [K])",
    ] {
        let q = format!(
            "EVALUATE CALCULATETABLE(VAR n = {expr} RETURN SUMMARIZECOLUMNS('Account'[Key], \"N\", n), REMOVEFILTERS('Account'))"
        );
        let result = run_rewrite(&q, &account_request(), None);
        let dax = result["dax"].as_str().unwrap();
        assert!(
            dax.contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS("),
            "{dax}"
        );
    }
    for binding in [
        "VAR n = SUMX({1,2}, [Net sales EUR])",
        "VAR n = SUMX({1,2}, IF(ISFILTERED('Account'[Account Type]),1,0))",
        "VAR n = COUNTROWS('Account')",
    ] {
        let dax = grouped(binding);
        assert!(
            dax.contains("REMOVEFILTERS('Account')), KEEPFILTERS("),
            "{dax}"
        );
    }
}

fn syntax_key(input: &str) {
    let q = format!("EVALUATE CALCULATETABLE({input}, REMOVEFILTERS('Account'))");
    let result = run_rewrite(&q, &account_request(), None);
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains("REMOVEFILTERS('Account'), KEEPFILTERS("),
        "{result}"
    );
}

#[test]
fn projection_recognizes_column_inputs() {
    for op in ["VALUES", "DISTINCT"] {
        for column in ["[Key]", "'Account'[Key]"] {
            syntax_key(&format!(
                r#"SELECTCOLUMNS({op}('Account'[Key]), "K", {column})"#
            ));
        }
    }
}

#[test]
fn ranking_recognizes_column_inputs() {
    for op in ["VALUES", "DISTINCT"] {
        for column in ["[Key]", "'Account'[Key]"] {
            syntax_key(&format!("TOPN(5, {op}('Account'[Key]), {column}, ASC)"));
        }
    }
}

#[test]
fn inline_series_bounds_respect_reset() {
    for input in [
        "GENERATESERIES(1, [Invoice line count])",
        "CALENDAR([Trend start month], [Trend end month])",
    ] {
        let q = format!("EVALUATE CALCULATETABLE({input}, REMOVEFILTERS('Account'))");
        let dax = filtered(&q, &account_request());
        assert!(
            dax.contains("REMOVEFILTERS('Account')), KEEPFILTERS("),
            "{dax}"
        );
    }
}

#[test]
fn generated_constructor_scalars_respect_reset() {
    for op in ["GENERATE", "GENERATEALL"] {
        let q = format!(
            "EVALUATE CALCULATETABLE({op}(VALUES('Account'[Key]), {{[Net sales EUR]}}), REMOVEFILTERS('Account'))"
        );
        let dax = filtered(&q, &account_request());
        assert!(
            dax.contains("REMOVEFILTERS('Account')), KEEPFILTERS("),
            "{dax}"
        );
    }
}

#[test]
fn replaced_projected_rank_no_longer_changes_grouping() {
    let q = r#"EVALUATE CALCULATETABLE(VAR t = ROW("S", [Net sales EUR]) RETURN TOPN(5, SUMMARIZECOLUMNS('Account'[Key]), SUMX(t, [S]), DESC), REMOVEFILTERS('Account'))"#;
    let dax = filtered(q, &key_order());
    assert!(
        dax.contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS("),
        "{dax}"
    );
    let original = filtered(q, &account_request());
    assert!(
        original.contains("REMOVEFILTERS('Account')), KEEPFILTERS("),
        "{original}"
    );
}
