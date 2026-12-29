mod common;

use common::*;
use serde_json::json;

const PERIOD: &str = r#"DEFINE VAR PeriodRows = TREATAS({"2026-01"}, 'Trend Date'[Year Month])"#;
const VALUES: &str = r#"VAR ym = INT([Net sales EUR] / 100)
VAR caption = VAR startDay = DATE(INT(ym / 100), MOD(ym, 100), 1)
              RETURN FORMAT(EOMONTH(startDay, -1), "mmm yyyy")
RETURN ROW("Previous", caption, "Amount", [Net sales EUR])"#;
const SUMMARY: &str =
    r#"SUMMARIZECOLUMNS(PeriodRows, "Current", IGNORE('Invoices'[Invoiced EUR]))"#;

#[test]
fn card_locals_inherit_their_calculation_without_rewriting_the_scalar_program() {
    let card = format!("CALCULATETABLE({VALUES}, PeriodRows)");
    for (root, expected) in [
        (card.clone(), vec!["Previous", "Amount"]),
        (
            format!("CROSSJOIN({SUMMARY}, {card})"),
            vec!["Current", "Previous", "Amount"],
        ),
    ] {
        let query = format!("{PERIOD}\nEVALUATE {root}\nORDER BY [Amount] DESC");
        let schema = schema_value();
        for model in [None, Some(&schema)] {
            let analysis = run_analyze(&query, None, model);
            assert_eq!(analysis["capabilities"]["crossFilter"], true, "{analysis}");
            assert_eq!(analysis["outputColumnsComplete"], true);
            let columns = analysis["outputColumns"].as_array().unwrap();
            assert_eq!(columns.len(), expected.len());
            for (i, name) in expected.iter().enumerate() {
                assert_eq!(columns[i]["name"], *name);
                assert_eq!(columns[i]["ordinal"], i);
            }
            let result = run_rewrite(&query, &account_request(), model);
            let dax = result["dax"].as_str().expect("automatic placement");
            parse_query_ok(dax);
            assert!(
                dax.contains(&format!(
                    "CALCULATETABLE({VALUES}, PeriodRows, KEEPFILTERS("
                )),
                "{dax}"
            );
            assert!(dax.ends_with("ORDER BY [Amount] DESC"));
            if root == card {
                assert_eq!(result["appliedStrategy"]["injectedSites"], 1);
            } else {
                assert_eq!(result["appliedStrategy"]["injectedSites"], 2);
                assert!(dax.contains(
                    &SUMMARY.replace("PeriodRows,", "PeriodRows, KEEPFILTERS(__ix_f1),")
                ));
                assert!(dax.contains("PeriodRows, KEEPFILTERS(__ix_f1)))"));
            }
        }
    }
}

#[test]
fn dual_baseline_keeps_global_and_target_filters_but_neither_kind_of_highlight() {
    let query = r#"DEFINE
        VAR SalesCards = ROW("Sales", [Net sales EUR])
        VAR OrderCards = ROW("Invoices", [Invoiced EUR])
        EVALUATE CROSSJOIN(SalesCards, OrderCards)"#;
    let schema = schema_value();
    let filters = json!({
        "config":{"targets":{"sales":[{"tableVar":"SalesCards"}],"orders":[{"tableVar":"OrderCards"}]}},
        "filters":[date_filter()],
        "targets":{"sales":{"filters":account_filters()}}
    });
    let baseline = success(query, &filters, Some(&schema));
    let dax = baseline["dax"].as_str().unwrap();
    assert!(dax.contains("2026-01") && dax.contains("Key Account"));
    let mut highlight = account_filters();
    highlight[0]["values"] = json!(["Retail"]);
    for scoped in [false, true] {
        let mut request = filters.clone();
        request["highlightMode"] = json!("dualQuery");
        let effect = if scoped {
            &mut request["targets"]["orders"]
        } else {
            &mut request
        };
        effect["highlights"] = highlight.clone();
        effect["highlightOutputs"] = json!([{"name":"Invoices"}]);
        let result = success(query, &request, Some(&schema));
        assert_eq!(result["dax"], dax);
        let subset = result["highlightDax"].as_str().unwrap();
        assert!(
            subset.contains("Retail")
                && subset.contains("Key Account")
                && subset.contains("2026-01")
        );
        assert_eq!(
            subset.matches("KEEPFILTERS(__ix_hl1)").count(),
            if scoped { 1 } else { 2 }
        );
        request["highlightMode"] = json!("highlightOnly");
        assert_eq!(success(query, &request, Some(&schema))["dax"], subset);
    }
}

#[test]
fn paired_card_width_follows_the_packet_to_every_consumer() {
    let dax = r#"DEFINE VAR Cards = CROSSJOIN(ROW("A", [Net sales EUR]), ROW("B", [Invoiced EUR]))
        EVALUATE Cards ORDER BY [A]"#;
    let schema = schema_value();
    let mut request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"A"}]});
    let unsafe_order = dax.replace("[A]", r#"COUNTROWS(UNION(Cards, ROW("A",1,"B",2)))"#);
    let fallback = success(&unsafe_order, &request, Some(&schema));
    assert_eq!(fallback["appliedStrategy"]["highlightMode"], "dualQuery");
    assert_eq!(fallback["dax"], unsafe_order);
    request["highlightMode"] = json!("singleQuery");
    let refused = run_rewrite(&unsafe_order, &request, Some(&schema));
    assert_eq!(refused["status"], "refused");
    assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    for query in [dax.to_owned(), dax.replace("[A]", "COUNTROWS(Cards)")] {
        let result = success(&query, &request, Some(&schema));
        assert!(result["dax"].as_str().unwrap().contains("__hl_A"));
    }
}

#[test]
fn shared_card_sumx_reads_the_named_baseline_not_the_added_pair() {
    let dax = r#"DEFINE VAR Cards = SUMMARIZECOLUMNS("V", [Net sales EUR])
        EVALUATE CROSSJOIN(Cards, ROW("Other", SUMX(Cards, [V])))"#;
    let request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"V"}],"highlightMode":"singleQuery"});
    let result = success(dax, &request, Some(&schema_value()));
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#""__hl_V", IGNORE(CALCULATE([Net sales EUR],"#));
    assert!(out.contains("SUMX(Cards, [V])"));
}

#[test]
fn card_pairs_do_not_widen_tables_consumed_as_filters() {
    let dax = r#"DEFINE VAR Cards = ROW("Sales", [Net sales EUR])
        EVALUATE CROSSJOIN(Cards, CALCULATETABLE(ROW("Other", [Invoiced EUR]), TREATAS(Cards, 'Account'[Key])))"#;
    let schema = schema_value();
    let mut request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
    for query in [
        dax.to_owned(),
        dax.replace(
            "EVALUATE CROSSJOIN(Cards,",
            "VAR AliasCards = Cards EVALUATE CROSSJOIN(AliasCards,",
        ),
    ] {
        request["highlightMode"] = json!("auto");
        let result = success(&query, &request, Some(&schema));
        assert_eq!(
            result["appliedStrategy"]["highlightMode"], "dualQuery",
            "{result}"
        );
        assert_eq!(result["dax"], query);
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains("TREATAS(Cards, 'Account'[Key])")
        );
        request["highlightMode"] = json!("singleQuery");
        let refused = run_rewrite(&query, &request, Some(&schema));
        assert!(has_diag(
            &refused,
            "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
        ));
        assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    }
    request["highlightOutputs"] = json!([{"name":"Other"}]);
    assert!(
        success(dax, &request, Some(&schema))["dax"]
            .as_str()
            .unwrap()
            .contains("__hl_Other")
    );
}

#[test]
fn card_highlight_selection_respects_ignored_operands() {
    let schema = schema_value();
    let mut request = json!({"highlights":account_filters()});
    let row = r#"ROW("Fixed", [Net sales EUR])"#;
    for (operand, input) in [
        (row, "FixedCards"),
        (
            r#"CALCULATETABLE(ROW("Fixed", [Net sales EUR]), TREATAS({1}, 'Account'[Key]))"#,
            "FixedCards",
        ),
        (
            row,
            "CALCULATETABLE(FixedCards, TREATAS({1}, 'Account'[Key]))",
        ),
    ] {
        let dax = format!(
            "DEFINE -- @dax-interact: ignore-filters\n VAR FixedCards = {operand} EVALUATE CROSSJOIN({input}, ROW(\"Other\", [Invoiced EUR]))"
        );
        request["highlightOutputs"] = json!([{"name":"Fixed"}]);
        for mode in ["auto", "singleQuery", "dualQuery", "highlightOnly"] {
            request["highlightMode"] = json!(mode);
            let result = run_rewrite(&dax, &request, Some(&schema));
            assert_eq!(result["status"], "refused", "{result}");
            assert!(result["dax"].is_null() && result["highlightDax"].is_null());
        }
        request["highlightMode"] = json!("singleQuery");
        request["highlightOutputs"] = json!([{"name":"Other"}]);
        let result = success(&dax, &request, Some(&schema));
        let out = result["dax"].as_str().unwrap();
        assert!(out.contains(operand) && out.contains("__hl_Other"));
    }
}

#[test]
fn separate_card_highlights_cannot_lose_other_values_to_blank_suppression() {
    let query = r#"EVALUATE CROSSJOIN(
        SUMMARIZECOLUMNS("Sales", [Net sales EUR]),
        ROW("Invoices", [Invoiced EUR]))"#;
    let schema = schema_value();
    let request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Invoices"}],"highlightMode":"dualQuery"});
    let refused = run_rewrite(query, &request, Some(&schema));
    assert_eq!(refused["status"], "refused", "{refused}");
    assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    let retained = query.replace("[Net sales EUR]", "IGNORE([Net sales EUR])");
    let result = success(&retained, &request, Some(&schema));
    assert_eq!(result["dax"], retained);
    assert!(result["highlightDax"].is_string());
}

#[test]
fn period_intersection_replacement_and_clear_are_distinct() {
    let query =
        format!("{PERIOD}\nEVALUATE CROSSJOIN({SUMMARY}, CALCULATETABLE({VALUES}, PeriodRows))");
    let mut other_month = date_filter();
    other_month["values"] = json!(["2026-02"]);
    let result = success(&query, &json!({"filters":[other_month]}), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(dax.contains(r#"VAR __ix_f1 = TREATAS({ "2026-02" }, 'Trend Date'[Year Month])"#));
    assert!(dax.contains(r#"VAR PeriodRows = TREATAS({"2026-01"}, 'Trend Date'[Year Month])"#));
    assert!(dax.contains("SUMMARIZECOLUMNS(KEEPFILTERS(PeriodRows), KEEPFILTERS(__ix_f1),"));
    assert!(dax.ends_with("PeriodRows, KEEPFILTERS(__ix_f1)))"));

    let mut cleared = date_filter();
    cleared["values"] = json!([]);
    assert_eq!(
        success(&query, &json!({"filters":[cleared]}), None)["dax"],
        query
    );
    other_month["mode"] = json!("replace");
    let replacement = json!({"filters":[other_month]});
    assert!(run_rewrite(&query, &replacement, Some(&schema_value()))["dax"].is_null());

    let config = json!({"parameters":{"Period":{"kind":"filterValues","column":month_field(),
        "default":["2026-01"],"onEmpty":"useDefault"}}});
    let bound = query.replace(r#"{"2026-01"}"#, "@Period");
    for (filter, selected) in [(other_month, "2026-02"), (cleared, "2026-01")] {
        let result = success(&bound, &json!({"filters":[filter],"config":config}), None);
        assert_eq!(
            result["dax"],
            bound.replace("@Period", &format!(r#"{{ "{selected}" }}"#))
        );
    }
}

#[test]
fn named_operands_share_earlier_evaluations_without_recomputing_them_at_use() {
    let query = format!(
        r#"{PERIOD}
VAR keysSeen = VALUES('Account'[Key])
VAR earlier = VAR v = [Net sales EUR] RETURN INT(v)
VAR totals = SUMMARIZECOLUMNS(PeriodRows, "Sales", [Invoiced EUR] + earlier, "Keys", COUNTROWS(keysSeen))
VAR comparisons = CALCULATETABLE(
    VAR localValue = [Net sales EUR] - earlier
    RETURN ROW("Change", localValue, "Other", COUNTROWS(keysSeen)), PeriodRows)
EVALUATE CROSSJOIN(totals, comparisons)"#
    );
    let result = success(&query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert_eq!(result["appliedStrategy"]["injectedSites"], 4, "{dax}");
    assert!(dax.contains(
        "VAR earlier = CALCULATE(VAR v = [Net sales EUR] RETURN INT(v), KEEPFILTERS(__ix_f1))"
    ));
    assert!(
        dax.contains("VAR keysSeen = CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1))")
    );
    assert!(dax.contains("SUMMARIZECOLUMNS(PeriodRows, KEEPFILTERS(__ix_f1),"));
    assert!(dax.contains("VAR localValue = [Net sales EUR] - earlier"));
    assert!(
        dax.ends_with("PeriodRows, KEEPFILTERS(__ix_f1))\nEVALUATE CROSSJOIN(totals, comparisons)")
    );
}

#[test]
fn card_filters_an_earlier_qualified_measure_at_its_definition() {
    for value in ["earlier", r#"FORMAT(earlier, "0")"#, "ROUND(earlier, 0)"] {
        let query = format!(
            r#"DEFINE VAR earlier = INT('Invoices'[Net sales EUR])
EVALUATE CROSSJOIN(ROW("Before", {value}), ROW("Now", [Net sales EUR]))"#
        );
        for model in [None, Some(&schema_value())] {
            let result = run_rewrite(&query, &account_request(), model);
            let dax = result["dax"].as_str().unwrap();
            assert!(
                dax.contains(
                    "VAR earlier = CALCULATE(INT('Invoices'[Net sales EUR]), KEEPFILTERS("
                ),
                "{dax}"
            );
        }
    }
}

#[test]
fn earlier_scalar_programs_can_feed_nested_date_arithmetic() {
    for (initializer, consumer) in [
        ("INT([Net sales EUR] / 100)", "MOD(earlier, 100)"),
        (
            "EOMONTH(MAX('Trend Date'[Month Start]), -1)",
            "YEAR(earlier)",
        ),
    ] {
        let query = format!(
            r#"DEFINE VAR earlier = {initializer}
EVALUATE CROSSJOIN(ROW("Current", [Net sales EUR]), ROW("Period", {consumer}))"#
        );
        for model in [None, Some(&schema_value())] {
            let result = run_rewrite(&query, &account_request(), model);
            let dax = result["dax"].as_str().unwrap();
            assert!(
                dax.contains(&format!(
                    "VAR earlier = CALCULATE({initializer}, KEEPFILTERS("
                )),
                "{dax}"
            );
            assert!(dax.contains(consumer));
        }
    }
}

#[test]
fn earlier_card_context_reads_are_not_just_column_references() {
    for function in ["ISCROSSFILTERED", "SELECTEDVALUE"] {
        let value = format!("{function}('Invoices'[Customer Key])");
        let query = format!(
            r#"DEFINE VAR earlier = {value}
EVALUATE CROSSJOIN(ROW("Now", {value}), ROW("Before", earlier))"#
        );
        let result = run_rewrite(&query, &account_request(), None);
        let dax = result["dax"].as_str().unwrap();
        assert!(
            dax.contains(&format!("VAR earlier = CALCULATE({value}, KEEPFILTERS(")),
            "{dax}"
        );
    }
}

#[test]
fn ambiguous_time_intelligence_inputs_never_receive_scalar_wrappers() {
    let day = "'Trend Date'[Month Start]";
    for (dates, shifted) in [
        (format!("DATESYTD({day})"), "DATEADD(earlier, -1, YEAR)"),
        (
            format!("DATESBETWEEN({day}, MIN({day}), MAX({day}))"),
            "SAMEPERIODLASTYEAR(earlier)",
        ),
    ] {
        let query = format!(
            r#"DEFINE VAR earlier = {dates}
EVALUATE CROSSJOIN(ROW("Now", [Net sales EUR]),
    ROW("Before", CALCULATE([Net sales EUR], {shifted})))"#
        );
        for model in [None, Some(&schema_value())] {
            let result = run_rewrite(&query, &account_request(), model);
            assert_eq!(result["status"], "refused", "{result}");
            assert!(result["dax"].is_null() && result["highlightDax"].is_null());
            assert!(
                diagnostics(&result)
                    .iter()
                    .any(|d| d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET")
            );
        }
    }
}

#[test]
fn syntax_only_card_filters_a_materialized_row_with_a_qualified_measure() {
    let query = r#"DEFINE VAR earlier = ROW("Val", 'Invoices'[Net sales EUR])
EVALUATE CROSSJOIN(ROW("Before", MAXX(earlier, [Val])), ROW("Now", [Net sales EUR]))"#;
    let result = run_rewrite(query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains(
            r#"VAR earlier = CALCULATETABLE(ROW("Val", 'Invoices'[Net sales EUR]), KEEPFILTERS("#
        ),
        "{dax}"
    );
}

#[test]
fn qualified_card_local_keeps_interaction_outside_the_authored_reset() {
    let calc = r#"CALCULATETABLE(VAR n = INT('Invoices'[Net sales EUR]) RETURN ROW("N", n), PeriodRows, REMOVEFILTERS('Account'))"#;
    let query = format!("{PERIOD}\nEVALUATE CROSSJOIN({SUMMARY}, {calc})");
    let result = run_rewrite(&query, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.ends_with(&format!("CALCULATETABLE({calc}, KEEPFILTERS(__ix_f1)))")),
        "{dax}"
    );
}

#[test]
fn an_external_table_consumer_cannot_be_treated_as_a_scalar_initializer() {
    let summary = r#"SUMMARIZECOLUMNS('Account'[Key], "Value", [Net sales EUR]), [Value]"#;
    for (input, consumer) in [
        (summary, "COUNTROWS(candidates)"),
        (summary, "TOCSV(candidates)"),
        (summary, "GEOMEANX(candidates, [Value])"),
        (summary, "COUNTROWS(WINDOW(1, ABS, 1, ABS, candidates))"),
        ("'Account', 'Account'[Key]", "COUNTROWS(candidates)"),
        (
            "'Account', 'Account'[Key]",
            "MAXX(candidates, 'Account'[Key])",
        ),
    ] {
        let query = format!(
            r#"{PERIOD}
VAR candidates = SAMPLE(1, {input}, DESC)
EVALUATE CROSSJOIN({SUMMARY}, CALCULATETABLE(
    VAR n = {consumer}
    RETURN ROW("Sampled", n), PeriodRows))"#
        );
        let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
        assert_eq!(result["status"], "refused", "{result}");
        assert!(result["dax"].is_null() && result["highlightDax"].is_null());
        assert!(diagnostics(&result).iter().any(|d| {
            d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET"
                && d["message"].as_str().unwrap().contains("candidates")
                && d["fixHint"].as_str().unwrap().contains("filterSlot")
        }));
    }
}

#[test]
fn a_sibling_selection_cannot_recompute_a_card_filter_argument() {
    let filter = "TREATAS({SELECTEDVALUE('Trend Date'[Year Month])}, 'Trend Date'[Year Month])";
    for operand in [
        format!(r#"SUMMARIZECOLUMNS({filter}, "Sales", [Net sales EUR])"#),
        format!(r#"CALCULATETABLE(ROW("Sales", [Net sales EUR]), KEEPFILTERS({filter}))"#),
    ] {
        let query = format!(r#"EVALUATE CROSSJOIN(ROW("Other", [Invoiced EUR]), {operand})"#);
        for model in [None, Some(&schema_value())] {
            let result = run_rewrite(&query, &json!({"filters":[date_filter()]}), model);
            assert_eq!(result["status"], "refused", "{result}");
            assert!(result["dax"].is_null() && result["highlightDax"].is_null());
            assert!(diagnostics(&result).iter().any(|d| {
                d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET"
                    && span_slice(&query, &d["span"]).contains(filter)
            }));
        }
    }
}

#[test]
fn inline_date_tables_do_not_inherit_sibling_selections() {
    for period in [
        "DATESYTD('Trend Date'[Month Start])",
        "DATEADD('Trend Date'[Month Start], -1, MONTH)",
    ] {
        let query = format!(r#"EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), {period})"#);
        for model in [None, Some(&schema_value())] {
            let result = run_rewrite(&query, &json!({"filters":[date_filter()]}), model);
            assert_eq!(result["status"], "refused", "{result}");
            assert!(
                result["dax"].is_null() && has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET")
            );
        }
    }
}

#[test]
fn static_blank_filter_and_delegated_topn_target_remain_supported() {
    let blank = r#"EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), TREATAS({BLANK()}, 'Account'[Key]))"#;
    let result = success(blank, &account_request(), None);
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains("TREATAS({BLANK()}")
    );
    let ranked = r#"EVALUATE CROSSJOIN(ROW("Sales", [Net sales EUR]),
-- @dax-interact: filter-target
TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC))"#;
    let result = success(ranked, &account_request(), None);
    let dax = result["dax"].as_str().unwrap();
    assert!(
        dax.contains("TOPN(1, CALCULATETABLE(VALUES('Account'[Key]),"),
        "{dax}"
    );
}

#[test]
fn unresolved_explicit_projection_cannot_redirect_filters_to_another_card() {
    let target = "-- @dax-interact: filter-target\n";
    let projection =
        format!(r#"{target}SELECTCOLUMNS(VALUES('Account'[Key]), "K", 'Account'[Key])"#);
    for hint in ["", target] {
        let row = format!(r#"{hint}ROW("Sales", [Net sales EUR])"#);
        for operands in [
            format!("{row}, {projection}"),
            format!("{projection}, {row}"),
        ] {
            let query = format!("EVALUATE CROSSJOIN({operands})");
            let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
            assert_eq!(result["status"], "refused", "{result}");
            assert!(
                result["dax"].is_null() && has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET")
            );
        }
    }
}

#[test]
fn explicit_placement_on_a_non_card_operand_precedes_card_inference() {
    for hint in ["ignore-filters", "filter-target"] {
        let input = "VALUES('Account'[Key])";
        let marked = format!("-- @dax-interact: {hint}\n");
        for (prefix, operand) in [
            (String::new(), format!("{marked}{input}")),
            (
                format!("DEFINE\n{marked}VAR keysSeen = {input}\n"),
                "keysSeen".to_owned(),
            ),
        ] {
            let query =
                format!(r#"{prefix}EVALUATE CROSSJOIN(ROW("Sales", [Net sales EUR]), {operand})"#);
            let result = success(&query, &account_request(), Some(&schema_value()));
            assert_eq!(result["appliedStrategy"]["injectedSites"], 1, "{result}");
            let dax = result["dax"].as_str().unwrap();
            assert_eq!(
                dax.contains(&format!("CALCULATETABLE({input},")),
                hint == "filter-target",
                "{dax}"
            );
            assert_eq!(
                dax.contains("CALCULATETABLE(ROW("),
                hint == "ignore-filters",
                "{dax}"
            );
        }
    }
}

#[test]
fn shared_operand_hints_take_effect_in_either_order() {
    let card = r#"ROW("Sales", [Net sales EUR], "Seen", COUNTROWS(keysSeen))"#;
    let forced = format!("-- @dax-interact: filter-target\n{card}");
    for (row, hint, source, sites) in [
        (card, "ignore-filters", "keysSeen", 1),
        (card, "filter-target", "keysSeen", 1),
        (&forced, "filter-target", "keysSeen", 2),
        (
            &forced,
            "filter-target",
            "TOPN(1, keysSeen, 'Account'[Key], ASC)",
            2,
        ),
    ] {
        let marked = format!("-- @dax-interact: {hint}\n{source}");
        for operands in [format!("{row}, {marked}"), format!("{marked}, {row}")] {
            let query = format!(
                "DEFINE VAR keysSeen = VALUES('Account'[Key])\nEVALUATE CROSSJOIN({operands})"
            );
            let result = success(&query, &account_request(), Some(&schema_value()));
            let dax = result["dax"].as_str().unwrap();
            assert_eq!(result["appliedStrategy"]["injectedSites"], sites, "{dax}");
            assert_eq!(
                dax.contains("VAR keysSeen = CALCULATETABLE("),
                hint == "filter-target",
                "{dax}"
            );
        }
    }
}

#[test]
fn delegated_target_cannot_override_an_excluded_input() {
    let ignore = "-- @dax-interact: ignore-filters\n";
    for (vars, input) in [
        (
            format!("DEFINE\n{ignore}VAR keysSeen = VALUES('Account'[Key])\n"),
            "keysSeen".to_owned(),
        ),
        (String::new(), format!("({ignore}(VALUES('Account'[Key])))")),
    ] {
        let query = format!(
            r#"{vars}EVALUATE CROSSJOIN(ROW("Sales", [Net sales EUR]),
-- @dax-interact: filter-target
TOPN(1, {input}, 'Account'[Key], ASC))"#
        );
        let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
        assert_eq!(result["status"], "refused", "{result}");
        assert!(result["dax"].is_null() && has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn explicit_card_targets_survive_topn_count_and_rank_dependencies() {
    let keys = "VAR keysSeen = VALUES('Account'[Key])";
    let card = r#"VAR cardData = ROW("N", COUNTROWS('Account'))"#;
    let hint = "-- @dax-interact: filter-target\n";
    for vars in [format!("{keys}\n{card}"), format!("{card}\n{keys}")] {
        for top in [
            "TOPN(MAXX(cardData, [N]), keysSeen, 'Account'[Key], ASC)",
            "TOPN(1, keysSeen, MAXX(cardData, [N]), ASC)",
        ] {
            for inputs in [
                format!("{hint}cardData, {hint}{top}"),
                format!("{hint}{top}, {hint}cardData"),
            ] {
                let query = format!("DEFINE\n{vars}\nEVALUATE CROSSJOIN({inputs})");
                for model in [None, Some(&schema_value())] {
                    let result = run_rewrite(&query, &account_request(), model);
                    let dax = result["dax"]
                        .as_str()
                        .unwrap_or_else(|| panic!("{query}: {result}"));
                    assert!(dax.contains("VAR cardData = CALCULATETABLE(ROW("), "{dax}");
                    assert!(
                        dax.contains("VAR keysSeen = CALCULATETABLE(VALUES("),
                        "{dax}"
                    );
                }
            }
        }
    }
}

#[test]
fn ambiguous_operand_is_identified_instead_of_filtering_only_one_side() {
    let operand = "EXCEPT(VALUES('Account'[Key]), VALUES('Customers'[Key]))";
    let query = format!(r#"EVALUATE CROSSJOIN(ROW("Sales", [Net sales EUR]), {operand})"#);
    let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
    assert_eq!(result["status"], "refused");
    assert!(result["dax"].is_null() && result["highlightDax"].is_null());
    assert!(diagnostics(&result).iter().any(|d| {
        d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET"
            && span_slice(&query, &d["span"]) == operand
            && d["fixHint"].as_str().unwrap().contains("filterSlot")
    }));
}
