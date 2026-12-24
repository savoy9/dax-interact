mod common;

use common::*;
use serde_json::json;

#[test]
fn non_evaluating_variable_does_not_make_output_ambiguous() {
    for (initializer, value) in [
        (
            "DATESINPERIOD('Trend Date'[Month Start], DATE(2026, 1, 1), -3, MONTH)",
            "CALCULATE([Net sales EUR], selection)",
        ),
        (
            "DATESYTD('Trend Date'[Month Start])",
            "CALCULATE([Net sales EUR], selection)",
        ),
        (
            "(DATESYTD('Trend Date'[Month Start]))",
            "CALCULATE([Net sales EUR], selection)",
        ),
        (
            "LOOKUPVALUE('Account'[Account Type], 'Account'[Key], 1)",
            "selection",
        ),
    ] {
        let query = format!(
            r#"EVALUATE VAR selection = {initializer} RETURN ROW("Value", {value}, "Sales", [Net sales EUR])"#
        );
        assert_eq!(
            "Canonical",
            run_analyze(&query, None, Some(&schema_value()))["tier"]
        );
        let dax = success(&query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains(&format!(
            "VAR selection = {initializer} RETURN CALCULATETABLE(ROW("
        )));
        assert!(dax.contains("KEEPFILTERS("));
    }
}

#[test]
fn context_dependent_calculate_filter_is_not_exempt() {
    for filter in [
        "ALLSELECTED('Account'[Account Type])",
        "ALLEXCEPT('Account', 'Account'[Key])",
        "KEEPFILTERS(ALLSELECTED('Account'[Account Type]))",
    ] {
        let query = format!(
            r#"EVALUATE VAR f = {filter} RETURN SUMMARIZECOLUMNS('Trend Date'[Month Start], "Sales", CALCULATE([Net sales EUR], f))"#
        );
        let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn returned_local_ranked_table_does_not_hide_its_context_sensitive_count() {
    for output in [
        "ranked",
        r#"ADDCOLUMNS(ranked, "Sales", [Net sales EUR])"#,
        "DISTINCT(ranked)",
        "SUMMARIZE(ranked, 'Account'[Key])",
        r#"ADDCOLUMNS(FILTER(ranked, 'Account'[Key] > 0), "Sales", [Net sales EUR])"#,
        "CALCULATETABLE(ranked)",
    ] {
        let query = format!(
            "EVALUATE ADDCOLUMNS(CALCULATETABLE(VAR ranked = TOPN(IF(HASONEVALUE('Account'[Account Type]), 1, 10),\n    VALUES('Account'[Key]), 'Account'[Key], ASC) RETURN {output}), \"Amount\", [Net sales EUR])"
        );
        for mode in ["dualQuery", "highlightOnly"] {
            let result = run_rewrite(
                &query,
                &json!({ "highlightOutputs": [{"name":"Amount"}], "highlights": account_filters(), "highlightMode": mode }),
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
}

#[test]
fn nested_filter_applies_context_to_precomputed_cutoff() {
    let query = concat!(
        "EVALUATE VAR result = VAR ranked = TOPN(5, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC)\n",
        "    VAR cutoff = [Net sales EUR] * 0.1\n",
        "    RETURN ADDCOLUMNS(FILTER(ranked, [Net sales EUR] > cutoff), \"Sales\", [Net sales EUR])\n",
        "RETURN result"
    );
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR cutoff = CALCULATE([Net sales EUR] * 0.1, KEEPFILTERS(__ix_f1))")
    );
    let hl = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hl.contains("VAR cutoff = [Net sales EUR] * 0.1"));
    assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));

    let unknown = query.replace(
        "[Net sales EUR] * 0.1",
        r#"LOOKUPVALUE('Account'[Key], 'Account'[Account Type], "Key Account")"#,
    );
    let result = run_rewrite(&unknown, &account_request(), Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn local_date_cutoff_is_filtered_but_not_highlighted() {
    let query = concat!(
        "EVALUATE VAR result = VAR cutoff = [Trend start month]\n",
        "    RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff), \"Sales\", [Net sales EUR])\n",
        "RETURN result"
    );
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR cutoff = CALCULATE([Trend start month], KEEPFILTERS(__ix_f1))")
    );
    let hl = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hl.contains("VAR cutoff = [Trend start month]"));
    assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));
}

#[test]
fn nested_filter_keeps_row_scoped_cutoff_in_row_context() {
    let query = concat!(
        "EVALUATE ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]),\n",
        "    VAR cutoff = [Net sales EUR] * 0.1 RETURN [Net sales EUR] > cutoff), \"Sales\", [Net sales EUR])"
    );
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("CALCULATETABLE(ADDCOLUMNS("));
    assert!(dax.contains("VAR cutoff = [Net sales EUR] * 0.1 RETURN [Net sales EUR] > cutoff"));
}

#[test]
fn pending_declaration_receives_keyword_hint() {
    for query in [
        "DEFINE -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] EVALUATE ROW(\"N\", n, \"S\", [Net sales EUR])",
        "evaluate -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] RETURN ROW(\"N\", n, \"S\", [Net sales EUR])",
        "EVALUATE VAR a = 1 RETURN -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] RETURN ROW(\"N\", n, \"S\", [Net sales EUR])",
        "EVALUATE CALCULATETABLE( -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] RETURN ROW(\"N\", n, \"S\", [Net sales EUR]))",
    ] {
        let dax = success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains("VAR n = [Net sales EUR]"), "{query}\n{dax}");
        assert!(dax.contains("KEEPFILTERS("), "{query}\n{dax}");
    }
}

#[test]
fn outer_local_projection_dependencies_receive_filters_before_evaluation() {
    let query = concat!(
        "EVALUATE VAR result = VAR types = VALUES('Account'[Account Type])\n",
        "    RETURN ROW(\"N\", COUNTROWS(types), \"Sales\", [Net sales EUR])\n",
        "RETURN result"
    );
    assert_eq!(
        true,
        run_analyze(query, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
    );
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains(
                "VAR types = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))"
            )
    );
    let scalar = query
        .replace("VALUES('Account'[Account Type])", "[Net sales EUR]")
        .replace("COUNTROWS(types)", "types");
    assert_eq!(
        true,
        run_analyze(&scalar, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
    );
    for dax in [query, &scalar] {
        let request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"N"}]});
        assert_eq!(
            success(dax, &request, None)["appliedStrategy"]["highlightMode"],
            "dualQuery"
        );
    }
    assert!(
        success(&scalar, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR types = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))")
    );
    let inline = r#"EVALUATE ROW("N", VAR types = VALUES('Account'[Account Type]) RETURN COUNTROWS(types), "Sales", [Net sales EUR])"#;
    assert_eq!(
        true,
        run_analyze(inline, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
    );
}

#[test]
fn live_count_dependency_survives_ignored_sibling() {
    for count in ["m + n", "n + m"] {
        let query = format!(
            "EVALUATE VAR result = VAR s = [Net sales EUR] /* @dax-interact: ignore-filters */ VAR n = s * 0\n    VAR m = s RETURN TOPN({count}, VALUES('Account'[Key]), 'Account'[Key], ASC)\nRETURN result"
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("VAR s = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))")
        );
    }
}

#[test]
fn inline_count_does_not_wrap_ignored_local_or_its_inputs() {
    let query = concat!(
        "EVALUATE VAR result = VAR types = VALUES('Account'[Account Type])\n",
        "    RETURN TOPN(VAR n = 1 /* @dax-interact: ignore-filters */ VAR k = COUNTROWS(types) RETURN n + k,\n",
        "        VALUES('Account'[Key]), 'Account'[Key], ASC)\n",
        "RETURN result"
    );
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("VAR types = VALUES('Account'[Account Type])"));
    assert!(dax.contains(
        "TOPN(VAR n = 1 /* @dax-interact: ignore-filters */ VAR k = COUNTROWS(types) RETURN n + k"
    ));
    assert!(dax.contains("CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS("));
}

#[test]
fn highlight_protects_cutoff_table_unless_shared_with_output() {
    let query = concat!(
        "EVALUATE VAR result = VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)\n",
        "    RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff), \"Sales\", [Net sales EUR])\n",
        "RETURN result"
    );
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains(
        "VAR types = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))"
    ));
    assert!(dax.contains("VAR cutoff = CALCULATE(COUNTROWS(types), KEEPFILTERS(__ix_f1))"));
    let req = json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" });
    let hl = success(query, &req, None)["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        hl.contains("VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)")
    );
    assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));
    let shared = run_rewrite(
        &query.replace("[Net sales EUR]", "[Net sales EUR] + COUNTROWS(types)"),
        &req,
        Some(&schema_value()),
    );
    assert!(shared["dax"].is_null());
    assert!(has_diag(&shared, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn single_cell_tables_retain_lineage() {
    for (expression, output) in [
        (
            "LASTDATE('Invoices'[Billing Date])",
            r#"ROW("Days", COUNTROWS(d))"#,
        ),
        (
            "FIRSTNONBLANK('Invoices'[Billing Date], [Net sales EUR])",
            r#"ROW("Days", COUNTROWS(d))"#,
        ),
        (
            "LASTNONBLANK('Trend Date'[Month Start], [Net sales EUR])",
            r#"ROW("Sales", CALCULATE([Net sales EUR], d))"#,
        ),
    ] {
        let dax = success(
            &format!("EVALUATE VAR d = {expression} RETURN {output}"),
            &account_request(),
            None,
        )["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains(&format!(
            "VAR d = CALCULATETABLE({expression}, KEEPFILTERS("
        )));
    }
}

#[test]
fn first_date_filter_remains_a_table() {
    let query = "DEFINE VAR fd = FIRSTDATE('Trend Date'[Month Start]) EVALUATE CALCULATETABLE(Invoices, fd)";
    let dax = success(query, &json!({ "filters": [date_filter()] }), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        dax.contains("VAR fd = CALCULATETABLE(FIRSTDATE('Trend Date'[Month Start]), KEEPFILTERS(")
    );
}

#[test]
fn projected_count_inherits_forced_top_target() {
    let query = concat!(
        "EVALUATE VAR n = IF(HASONEVALUE('Account'[Account Type]), 1, 5)\n",
        "-- @dax-interact: filter-target\n",
        "VAR top = TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)\n",
        "RETURN SELECTCOLUMNS(top, \"K\", 'Account'[Key], \"N\", n)"
    );
    for local in [false, true] {
        let q = if local {
            format!(
                "{} RETURN result",
                query.replace("EVALUATE ", "EVALUATE VAR result = ")
            )
        } else {
            query.to_owned()
        };
        let result = success(&q, &account_request(), None);
        assert_eq!(2, result["appliedStrategy"]["injectedSites"]);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains("VAR n = CALCULATE(IF(HASONEVALUE('Account'[Account Type]), 1, 5), KEEPFILTERS(__ix_f1))")
        );
    }
}

#[test]
fn projected_nested_count_is_registered_after_top_traversal() {
    let query = concat!(
        "EVALUATE VAR n = (VAR k = 1 RETURN IF(HASONEVALUE('Account'[Account Type]), k, 5))\n",
        "RETURN SELECTCOLUMNS(TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), \"K\", 'Account'[Key], \"N\", n)"
    );
    for local in [false, true] {
        let q = if local {
            format!(
                "{} RETURN result",
                query.replace("EVALUATE ", "EVALUATE VAR result = ")
            )
        } else {
            query.to_owned()
        };
        let result = success(&q, &account_request(), None);
        assert_eq!("ok", result["status"]);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains("VAR n = CALCULATE((VAR k = 1 RETURN IF(HASONEVALUE('Account'[Account Type]), k, 5)), KEEPFILTERS(__ix_f1))")
        );
    }
}

#[test]
fn earlier_row_scoped_scalar_does_not_acquire_context_transition() {
    for output in [
        "CALCULATETABLE(Invoices, FILTER(t, [X] > 100))",
        r#"ROW("Rows", COUNTROWS(t), "Sales", [Net sales EUR])"#,
    ] {
        let query = format!(
            "EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), \"X\", VAR total = SUM('Invoices'[Net Invoice Value]) RETURN total)\nRETURN {output}"
        );
        let dax = success(&query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains("VAR total = SUM('Invoices'[Net Invoice Value]) RETURN total"));
        assert!(dax.contains("KEEPFILTERS("));
    }
}

#[test]
fn forced_projection_sort_rewrites_the_input_cap_using_the_source_measure() {
    for input in [
        "TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC)",
        "FILTER(TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC), TRUE())",
        "VAR t = TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC) RETURN DISTINCT(CALCULATETABLE(t))",
    ] {
        let query = format!(
            "EVALUATE\n-- @dax-interact: filter-target\nADDCOLUMNS({input}, \"Sales\", [Net sales EUR])"
        );
        let sort = json!({ "orderBy": [{ "alias": "Sales", "direction": "asc" }] });
        let first = success(&query, &sort, None);
        let out = first["dax"].as_str().unwrap();
        assert!(out.contains("TOPN(5, VALUES('Account'[Key]), [Net sales EUR], ASC)"));
        assert!(out.ends_with("ORDER BY [Sales] ASC"));
        let mut page = sort.clone();
        page["startAt"] = json!({ "values": [5], "stateHash": first["stateHash"] });
        assert!(has_diag(
            &run_rewrite(&query, &page, Some(&schema_value())),
            "DAXR2032_CAPPED_CURSOR"
        ));
    }
}

#[test]
fn forced_sort_rejects_multiple_caps_but_not_predicate_windows() {
    let prefix = "EVALUATE\n-- @dax-interact: filter-target\n";
    let inner = "TOPN(10, VALUES('Account'[Key]), 'Account'[Key], DESC)";
    let sort = json!({ "orderBy": [{ "alias": "Sales" }] });
    let ambiguous = format!(
        r#"{prefix}ADDCOLUMNS(TOPN(5, {inner}, [Net sales EUR], DESC), "Sales", [Net sales EUR])"#
    );
    let result = run_rewrite(&ambiguous, &sort, Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2030_SORT"));
    let predicate = format!(
        r#"{prefix}ADDCOLUMNS(FILTER(VALUES('Account'[Key]), 'Account'[Key] IN {inner}), "Sales", [Net sales EUR])"#
    );
    assert!(
        success(&predicate, &sort, None)["dax"]
            .as_str()
            .unwrap()
            .contains(inner)
    );
}

#[test]
fn moved_rank_expression_requires_lexically_visible_local() {
    let query = concat!(
        "EVALUATE VAR result = VAR ranked = TOPN(5, VALUES('Account'[Key]), 'Account'[Key], DESC)\n",
        "    VAR factor = 2 RETURN ADDCOLUMNS(ranked, \"Sales\", [Net sales EUR] * factor)\n",
        "RETURN result"
    );
    let sort = json!({ "orderBy": [{ "alias": "Sales", "direction": "asc" }] });
    let result = run_rewrite(query, &sort, Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(diagnostics(&result).iter().any(|d| {
        d["code"] == "DAXR2030_SORT" && d["message"].as_str().unwrap_or("").contains("factor")
    }));
    let valid = query
        .replace("VAR factor = 2 RETURN", "RETURN")
        .replace("VAR ranked", "VAR factor = 2 VAR ranked");
    assert!(
        success(&valid, &sort, None)["dax"]
            .as_str()
            .unwrap()
            .contains("[Net sales EUR] * factor, ASC)")
    );
}

#[test]
fn forced_projection_protects_local_series_bounds() {
    for input in [
        "VAR maxN = [Invoice line count] RETURN GENERATESERIES(1, maxN)",
        "VAR maxD = [Trend end month] RETURN CALENDAR(DATE(2020, 1, 1), maxD)",
    ] {
        let query = format!(
            "EVALUATE\n-- @dax-interact: filter-target\nADDCOLUMNS({input}, \"Sales\", [Net sales EUR])"
        );
        let result = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn unsupported_context_reading_filter_scalar_is_refused() {
    for value in [
        "UPPER(SELECTEDVALUE('Account'[Account Type]))",
        "YEAR(LASTDATE('Invoices'[Billing Date]))",
    ] {
        let query = format!(
            "EVALUATE VAR cutoff = {value} RETURN DISTINCT(FILTER(VALUES('Account'[Key]), 'Account'[Key] > cutoff))"
        );
        let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn rank_local_table_does_not_acquire_context_transition() {
    let rank = "VAR t = VALUES('Invoices'[Billing Date]) RETURN IF(ISEMPTY(t), 1, 0)";
    let query = format!("EVALUATE TOPN(5, VALUES('Account'[Key]), {rank}, DESC)");
    let dax = success(&query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains(rank));
    assert!(dax.contains("KEEPFILTERS("));
}

#[test]
fn forced_projection_cannot_highlight_its_local_cutoff() {
    let query = concat!(
        "EVALUATE\n",
        "-- @dax-interact: filter-target\n",
        "ADDCOLUMNS(VAR cutoff = [Net sales EUR] * 0.1\n",
        "    RETURN FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff), \"Sales\", [Net sales EUR])"
    );
    let result = run_rewrite(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        Some(&schema_value()),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn row_local_tables_in_earlier_projection_do_not_acquire_context_transition() {
    for projection in [
        "VAR datesSeen = VALUES('Invoices'[Billing Date]) RETURN COUNTROWS(datesSeen)",
        r#"VAR rowTbl = ROW("V", SUM('Invoices'[Net Invoice Value])) RETURN COUNTROWS(rowTbl)"#,
    ] {
        let query = format!(
            "EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), \"X\", {projection})\nRETURN CALCULATETABLE(Invoices, FILTER(t, [X] > 100))"
        );
        let dax = success(&query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains(projection));
        assert!(dax.contains("KEEPFILTERS("));
    }
}

#[test]
fn filter_predicate_keeps_local_table_and_scalar_in_row_context() {
    let predicate = concat!(
        "VAR rowTotal = SUM('Invoices'[Net Invoice Value])\n",
        "VAR innerTbl = ADDCOLUMNS(VALUES('Invoices'[Billing Date]), \"V\", rowTotal)\n",
        "RETURN COUNTROWS(innerTbl) > 0"
    );
    let query = format!(
        r#"EVALUATE ADDCOLUMNS(FILTER(VALUES('Account'[Key]), {predicate}), "Sales", [Net sales EUR])"#
    );
    let dax = success(&query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains(predicate));
    assert!(dax.contains("KEEPFILTERS("));
    let req = json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" });
    assert!(
        success(&query, &req, None)["highlightDax"]
            .as_str()
            .unwrap()
            .contains(predicate)
    );
    let dates = "VAR staticDates = CALENDAR(DATE(2020, 1, 1), DATE(2020, 12, 31)) RETURN COUNTROWS(staticDates) > 0";
    assert!(
        success(&query.replace(predicate, dates), &req, None)["highlightDax"]
            .as_str()
            .unwrap()
            .contains(dates)
    );
}

#[test]
fn shared_calendar_bound_cannot_be_highlighted() {
    for value in ["[Trend end month]", "LASTDATE('Invoices'[Billing Date])"] {
        let query = format!(
            "EVALUATE VAR cutoff = {value}\nRETURN SELECTCOLUMNS(CALENDAR(DATE(2020, 1, 1), cutoff), \"End\", cutoff, \"Sales\", [Net sales EUR])"
        );
        let result = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn projection_and_top_preserve_evaluating_bounds() {
    for (value, output) in [
        (
            "[Trend end month]",
            r#"SELECTCOLUMNS(CALENDAR(DATE(2020, 1, 1), cutoff), "Sales", [Net sales EUR])"#,
        ),
        (
            "[Invoice line count]",
            r#"SELECTCOLUMNS(GENERATESERIES(1, cutoff), "Sales", [Net sales EUR])"#,
        ),
        (
            "[Trend end month]",
            r#"ADDCOLUMNS(TOPN(5, CALENDAR(DATE(2020, 1, 1), cutoff), [Net sales EUR], DESC), "Sales", [Net sales EUR])"#,
        ),
    ] {
        let query = format!("EVALUATE VAR cutoff = {value} RETURN {output}");
        let hl = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        )["highlightDax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(hl.contains(&format!("VAR cutoff = {value} RETURN")));
        assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));
    }
}

#[test]
fn table_grain_bounds_are_filtered_but_not_highlighted() {
    for (bound, input) in [
        (
            "FIRSTNONBLANK('Trend Date'[Month Start], [Net sales EUR])",
            "FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff)",
        ),
        (
            "LASTDATE('Invoices'[Billing Date])",
            "CALENDAR(DATE(2020, 1, 1), cutoff)",
        ),
        (
            "LASTDATE('Invoices'[Billing Date])",
            "GENERATESERIES(1, COUNTROWS(cutoff))",
        ),
    ] {
        let query = format!(
            r#"EVALUATE VAR cutoff = {bound} RETURN ADDCOLUMNS({input}, "Sales", [Net sales EUR])"#
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains(&format!(
                    "VAR cutoff = CALCULATETABLE({bound}, KEEPFILTERS("
                ))
        );
        let hl = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        )["highlightDax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(hl.contains(&format!("VAR cutoff = {bound} RETURN")));
        assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));
    }
}

#[test]
fn table_cutoff_shared_with_projection_refuses_highlight() {
    let query = concat!(
        "EVALUATE VAR cutoff = LASTDATE('Invoices'[Billing Date])\n",
        "RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff),\n",
        "    \"Sales\", [Net sales EUR] + COUNTROWS(cutoff))"
    );
    let result = run_rewrite(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        Some(&schema_value()),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn shared_membership_lists_do_not_expand_exponentially() {
    let levels: Vec<String> = (1..=16)
        .map(|i| format!("VAR sel{i} = {{1 IN sel{}, 2 IN sel{}}}", i - 1, i - 1))
        .collect();
    let query = format!(
        "DEFINE VAR sel0 = {{1, 2}}\n{}\nVAR f = FILTER(ALL('Account'[Key]), 'Account'[Key] IN sel16) EVALUATE CALCULATETABLE(Invoices, f)",
        levels.join("\n")
    );
    let prepared = run_prepare(&query, None, Some(&schema_value()));
    assert_eq!("Canonical", prepared["analysis"]["tier"]);
    assert!(prepared["metrics"]["prepareMs"].as_f64().unwrap() < 1000.0);
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    assert!(
        run_rewrite_prepared(handle, &account_request())["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(")
    );
    assert!(run_release(handle));
}

#[test]
fn context_reading_query_scalar_receives_highlight() {
    for expression in [
        r#"CONTAINS('Account', 'Account'[Account Type], "Other")"#,
        "ISEMPTY('Account')",
    ] {
        let query = format!(
            r#"EVALUATE VAR hasOther = {expression} RETURN ROW("Sales", IF(hasOther, [Net sales EUR], 0))"#
        );
        let result = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters() }),
            None,
        );
        assert_eq!("dualQuery", result["appliedStrategy"]["highlightMode"]);
        assert!(result["highlightDax"].as_str().unwrap().contains(&format!(
            "VAR hasOther = CALCULATE({expression}, KEEPFILTERS(__ix_hl1))"
        )));
    }
}

#[test]
fn ignored_local_count_cannot_inherit_enclosing_highlight() {
    for output in [
        "CALCULATETABLE(-- @dax-interact: ignore-filters\n VAR n = COUNTROWS(VALUES('Account'[Account Type])) RETURN ADDCOLUMNS(TOPN(n, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC), \"Sales\", [Net sales EUR]))",
        "ADDCOLUMNS(/* @dax-interact: ignore-filters */ VAR k = COUNTROWS(VALUES('Account'[Account Type])) RETURN TOPN(k, VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])",
        "\n-- @dax-interact: filter-target\nADDCOLUMNS(/* @dax-interact: ignore-filters */ VAR k = COUNTROWS(VALUES('Account'[Account Type])) RETURN TOPN(k, VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])",
    ] {
        for mode in ["dualQuery", "highlightOnly"] {
            let result = run_rewrite(
                &format!("EVALUATE {output}"),
                &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": mode }),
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
}

#[test]
fn enclosing_target_cannot_bypass_cutoff_protection() {
    for (hint, output) in [
        (
            "-- @dax-interact: filter-target\n",
            r#"ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff), "Sales", [Net sales EUR])"#,
        ),
        (
            "",
            r#"ADDCOLUMNS(DISTINCT(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff)), "Sales", [Net sales EUR])"#,
        ),
    ] {
        let query = format!(
            "EVALUATE\n{hint}CALCULATETABLE(VAR cutoff = [Net sales EUR] * 0.1 RETURN {output})"
        );
        let result = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn summarize_protects_local_filter_cutoff() {
    let query = concat!(
        "EVALUATE VAR result = VAR cutoff = [Net sales EUR] * 0.1\n",
        "    RETURN SUMMARIZE(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff),\n",
        "        'Trend Date'[Month Start], \"Sales\", [Net sales EUR])\n",
        "RETURN result"
    );
    let hl = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hl.contains("VAR cutoff = [Net sales EUR] * 0.1"));
    assert!(hl.contains("KEEPFILTERS(__ix_hl1)"));
}

#[test]
fn auxiliary_arguments_filter_precomputed_local_scalar() {
    for (value, output) in [
        (
            "MAX('Account'[Account Type])",
            "CALCULATETABLE(Invoices, FILTER(ALL('Account'[Account Type]), 'Account'[Account Type] IN { x }))",
        ),
        (
            "MAX('Account'[Account Type])",
            "CALCULATETABLE(Invoices, TREATAS({ x }, 'Account'[Account Type]))",
        ),
        (
            "[Net sales EUR]",
            "TOPN(5, VALUES('Account'[Key]), IF([Net sales EUR] > x, 1, 0), DESC)",
        ),
    ] {
        let query = format!("EVALUATE VAR result = VAR x = {value} RETURN {output} RETURN result");
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("VAR x = CALCULATE({value}, KEEPFILTERS(__ix_f1))"))
        );
    }
}

#[test]
fn computed_inner_column_disables_outer_pairing() {
    for (declaration, expression) in [
        ("", "HASONEVALUE('Account'[Account Type])"),
        ("VAR amount = [Net sales EUR] RETURN", "amount"),
    ] {
        let query = format!(
            "EVALUATE VAR result = {declaration} ADDCOLUMNS(\n    ADDCOLUMNS(VALUES('Account'[Key]), \"Flag\", {expression}), \"Sales\", [Net sales EUR])\nRETURN result"
        );
        assert_eq!(
            false,
            run_analyze(&query, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
        );
    }
}

#[test]
fn context_reading_outer_scalar_requires_separate_highlight_query() {
    let query = concat!(
        "EVALUATE VAR result = VAR oneType = HASONEVALUE('Account'[Account Type])\n",
        "    RETURN ROW(\"Sales\", IF(oneType, [Net sales EUR], 0))\n",
        "RETURN result"
    );
    assert_eq!(
        false,
        run_analyze(query, None, Some(&schema_value()))["capabilities"]["singleQueryHighlight"]
    );
    assert_eq!(
        "refused",
        run_rewrite(
            query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
            Some(&schema_value())
        )["status"]
    );
    let result = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "auto" }),
        None,
    );
    assert_eq!("dualQuery", result["appliedStrategy"]["highlightMode"]);
    assert!(result["highlightDax"].as_str().unwrap().contains(
        "VAR oneType = CALCULATE(HASONEVALUE('Account'[Account Type]), KEEPFILTERS(__ix_hl1))"
    ));
}

#[test]
fn enclosing_highlight_cannot_reapply_filters_to_ignored_inline_count() {
    let query = concat!(
        "EVALUATE ADDCOLUMNS(TOPN(VAR n = 1 /* @dax-interact: ignore-filters */ VAR k = COUNTROWS(VALUES('Account'[Account Type])) RETURN n + k,\n",
        "    VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])"
    );
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("VAR k = COUNTROWS(VALUES('Account'[Account Type]))")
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
            "Extract the TOPN count into a query-level VAR."
        ));
    }
}

#[test]
fn enclosing_calculate_table_preserves_inner_add_columns_grain() {
    for (variables, sales) in [
        (
            "VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)",
            "[Net sales EUR] + COUNTROWS(types)",
        ),
        (
            "VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)",
            "[Net sales EUR]",
        ),
        ("VAR cutoff = [Net sales EUR] * 0.1", "[Net sales EUR]"),
    ] {
        let query = format!(
            "EVALUATE CALCULATETABLE({variables}\n    RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff), \"Sales\", {sales}))"
        );
        let result = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            Some(&schema_value()),
        );
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("VAR cutoff = CALCULATE(")
        );
    }
}

#[test]
fn membership_accepts_bound_scalar_lists() {
    let query = concat!(
        "DEFINE VAR f = FILTER(ALL('Account'[Account Type]), 'Account'[Account Type] IN {@a, @b})\n",
        "EVALUATE CALCULATETABLE(Invoices, f)"
    );
    let mut req = account_request();
    req["config"] = json!({
        "parameters": {
            "a": { "kind": "scalar", "default": "Key Account" },
            "b": { "kind": "scalar", "default": "Other" }
        }
    });
    let dax = success(query, &req, None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains(r#"IN {"Key Account", "Other"}"#));
    assert!(dax.contains("KEEPFILTERS("));
}

#[test]
fn context_free_membership_accepts_variables_and_dates() {
    for (declaration, field, list) in [
        (
            r#"VAR sel = {"Key Account", "Other"}"#,
            "'Account'[Account Type]",
            "sel",
        ),
        ("", "'Invoices'[Billing Date]", "{DATE(2024, 1, 1)}"),
    ] {
        let query = format!(
            "DEFINE {declaration} VAR f = FILTER(ALL({field}), {field} IN {list}) EVALUATE CALCULATETABLE(Invoices, f)"
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("KEEPFILTERS(")
        );
    }
}

#[test]
fn literal_membership_remains_pure() {
    let query = concat!(
        "DEFINE VAR f = FILTER(ALL('Account'[Account Type]), 'Account'[Account Type] IN {\"Key Account\"})\n",
        "EVALUATE CALCULATETABLE(Invoices, f)"
    );
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(")
    );
}

#[test]
fn trailing_hint_does_not_ignore_the_next_declaration() {
    for newline in ["\n", "\r\n"] {
        let query = format!(
            "DEFINE VAR a = 1 -- @dax-interact: ignore-filters{newline}VAR b = [Net sales EUR]{newline}EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], \"S\", [Net sales EUR], \"B\", b)"
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("VAR b = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))")
        );
    }
}

#[test]
fn ignored_variable_protects_nested_tables() {
    for query in [
        "EVALUATE CALCULATETABLE(Invoices, -- @dax-interact: ignore-filters\n VAR f = VAR types = VALUES('Account'[Account Type]) RETURN TREATAS(types, 'Account'[Account Type]) RETURN f)",
        "EVALUATE VAR result = -- @dax-interact: ignore-filters\n VAR n = VAR types = VALUES('Account'[Account Type]) RETURN COUNTROWS(types) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC) RETURN result",
        "DEFINE VAR types = VALUES('Account'[Account Type]) /* @dax-interact: ignore-filters */ VAR f = TREATAS(types, 'Account'[Account Type]) EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], \"Sales\", CALCULATE([Net sales EUR], f))",
        "DEFINE VAR types = VALUES('Account'[Account Type]) /* @dax-interact: ignore-filters */ VAR n = COUNTROWS(types) EVALUATE ROW(\"N\", n, \"S\", [Net sales EUR])",
        "EVALUATE /* @dax-interact: ignore-filters */ VAR n = VAR types = VALUES('Account'[Account Type]) RETURN COUNTROWS(types) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)",
        "DEFINE /* @dax-interact: ignore-filters */ VAR f = VAR types = VALUES('Account'[Account Type]) RETURN TREATAS(types, 'Account'[Account Type]) EVALUATE CALCULATETABLE(Invoices, f)",
    ] {
        let dax = success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(dax.contains("VAR types = VALUES('Account'[Account Type])"));
        assert!(dax.contains("KEEPFILTERS("));
    }
}

#[test]
fn context_reading_filter_wrappers_are_not_pure() {
    for query in [
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), "Other" IN {SELECTEDVALUE('Account'[Account Type])}) EVALUATE CALCULATETABLE(Invoices, f)"#,
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), "Other" IN VALUES('Account'[Account Type])) EVALUATE CALCULATETABLE(Invoices, f)"#,
        r#"EVALUATE VAR result = VAR f = FILTER(ALL('Account'[Key]), CONTAINS('Account', 'Account'[Account Type], "Other")) RETURN ROW("Sales", CALCULATE([Net sales EUR], f)) RETURN result"#,
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), "Other" IN SELECTCOLUMNS('Account', "T", 'Account'[Account Type])) EVALUATE CALCULATETABLE(Invoices, f)"#,
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), "Other" IN {'Account'[Account Type]}) EVALUATE CALCULATETABLE(Invoices, f)"#,
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), 'Account'[Key] IN TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC)) EVALUATE ROW("Sales", CALCULATE([Net sales EUR], f))"#,
        "DEFINE VAR f = FILTER(ALL('Account'[Key]), NOT ISEMPTY('Account')) EVALUATE CALCULATETABLE(Invoices, f)",
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), CONTAINS('Account', 'Account'[Account Type], "Key Account")) EVALUATE CALCULATETABLE(Invoices, f)"#,
        "EVALUATE VAR f = TREATAS({SELECTEDVALUE('Account'[Account Type])}, 'Account'[Account Type]) RETURN CALCULATETABLE(Invoices, f)",
        "DEFINE VAR f = FILTER(ALL('Account'[Key]), ISFILTERED('Account'[Account Type])) EVALUATE CALCULATETABLE(Invoices, f)",
        r#"DEFINE VAR f = FILTER(ALL('Account'[Key]), SELECTEDVALUE('Account'[Account Type]) = "Key Account") EVALUATE CALCULATETABLE(Invoices, f)"#,
        "DEFINE VAR f = TREATAS(GENERATESERIES(1, IF(ISFILTERED('Account'[Account Type]), 5, 0)), 'Account'[Key]) EVALUATE CALCULATETABLE(Invoices, f)",
        "DEFINE VAR flag = HASONEVALUE('Account'[Key]) VAR f = FILTER(ALL('Account'[Key]), flag) EVALUATE CALCULATETABLE(Invoices, f)",
        r#"EVALUATE VAR f = FILTER(ALL('Account'[Key]), ISFILTERED('Account'[Account Type])) RETURN ROW("Sales", CALCULATE([Net sales EUR], f))"#,
    ] {
        let result = run_rewrite(query, &account_request(), Some(&schema_value()));
        assert!(result["dax"].is_null(), "{query}");
        assert!(
            has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"),
            "{query}"
        );
    }
}

#[test]
fn returned_filter_with_precomputed_local_cutoff_is_refused() {
    let query = concat!(
        "EVALUATE VAR result = VAR ranked = TOPN(5, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC)\n",
        "    VAR cutoff = [Net sales EUR] * 0.1 RETURN FILTER(ranked, [Net sales EUR] > cutoff)\n",
        "RETURN result"
    );
    let result = run_rewrite(query, &account_request(), Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn local_literal_filter_remains_eligible() {
    let query = "EVALUATE CALCULATETABLE(Invoices, VAR f = TREATAS({1}, 'Account'[Key]) RETURN f)";
    assert!(
        success(query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(")
    );
}

#[test]
fn local_filter_cannot_escape_dependency_checks() {
    for output in [
        "TOPN(1, VALUES('Account'[Key]), VAR f = ALLSELECTED('Account'[Account Type]) RETURN CALCULATE([Net sales EUR], f), DESC)",
        "VALUES('Account'[Key]) ORDER BY VAR f = ALLSELECTED('Account'[Account Type]) RETURN CALCULATE([Net sales EUR], f) DESC",
        "CALCULATETABLE(Invoices, VAR f = ALLSELECTED('Account'[Account Type]) RETURN f)",
        "SUMMARIZECOLUMNS('Account'[Key], VAR f = ALLSELECTED('Account'[Account Type]) RETURN f)",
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
fn context_dependent_filter_cannot_escape_dependency_checks() {
    for filter in [
        "ALLSELECTED('Account'[Account Type])",
        "ALLEXCEPT('Account', 'Account'[Key])",
        "KEEPFILTERS(ALLSELECTED('Account'[Account Type]))",
        "FILTER(ALLSELECTED('Account'[Account Type]), TRUE())",
        "FILTER(ALLEXCEPT('Account', 'Account'[Key]), TRUE())",
        "TREATAS(ALLSELECTED('Account'[Account Type]), 'Account'[Account Type])",
        "TREATAS(FILTER(VALUES('Account'[Key]), TRUE()), 'Account'[Key])",
        "FILTER(DISTINCT('Account'[Key]), TRUE())",
        "FILTER('Account', TRUE())",
    ] {
        for output in [
            "TOPN(1, VALUES('Account'[Key]), CALCULATE([Net sales EUR], f), DESC)",
            "VALUES('Account'[Key]) ORDER BY CALCULATE([Net sales EUR], f) DESC",
            "CALCULATETABLE(Invoices, f)",
            "SUMMARIZECOLUMNS('Account'[Key], f)",
        ] {
            let query = format!("DEFINE VAR f = {filter} EVALUATE {output}");
            let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
            assert!(result["dax"].is_null(), "{query}");
            assert!(
                has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"),
                "{query}"
            );
        }
    }
}

#[test]
fn nested_count_table_is_classified_after_its_consumer() {
    let query = concat!(
        "EVALUATE VAR result = VAR n = VAR typesSeen = VALUES('Account'[Account Type]) RETURN COUNTROWS(typesSeen)\n",
        "    RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)\n",
        "RETURN ADDCOLUMNS(result, \"Sales\", [Net sales EUR])"
    );
    let hl = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hl.contains(
        "VAR n = VAR typesSeen = VALUES('Account'[Account Type]) RETURN COUNTROWS(typesSeen)"
    ));
    assert!(hl.contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))"));
}

#[test]
fn query_level_nested_count_is_filtered_but_not_highlighted() {
    for count in [
        "VAR oneType = HASONEVALUE('Account'[Account Type]) RETURN IF(oneType, 1, 10)",
        "VAR base = 1 RETURN base + COUNTROWS(VALUES('Account'[Account Type]))",
    ] {
        let query = format!(
            "EVALUATE VAR n = {count} RETURN ADDCOLUMNS(TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])"
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))"))
        );
        let hl = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        )["highlightDax"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(hl.contains(&format!(
            "VAR n = {count} RETURN CALCULATETABLE(ADDCOLUMNS(TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))"
        )));
    }
}

#[test]
fn unknown_context_sensitive_count_does_not_silently_drop_filters() {
    let query = concat!(
        "EVALUATE VAR n = LOOKUPVALUE('Account'[Key], 'Account'[Account Type], \"Key Account\")\n",
        "RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)"
    );
    let result = run_rewrite(query, &account_request(), Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn local_count_table_receives_filters_but_not_highlights() {
    let query = concat!(
        "EVALUATE VAR result = VAR typesSeen = VALUES('Account'[Account Type])\n",
        "    VAR n = COUNTROWS(typesSeen) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)\n",
        "RETURN ADDCOLUMNS(result, \"Sales\", [Net sales EUR])"
    );
    let filtered = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(filtered.contains(
        "VAR typesSeen = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))"
    ));
    assert!(filtered.contains("VAR n = CALCULATE(COUNTROWS(typesSeen), KEEPFILTERS(__ix_f1))"));
    let hl = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hl.contains("VAR typesSeen = VALUES('Account'[Account Type])"));
    assert!(hl.contains("VAR n = COUNTROWS(typesSeen) RETURN TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))"));
}

#[test]
fn local_count_table_shared_with_output_cannot_be_highlighted() {
    let query = concat!(
        "EVALUATE VAR result = VAR rows = VALUES('Account'[Key])\n",
        "    VAR n = COUNTROWS(rows) RETURN TOPN(n, rows, 'Account'[Key], ASC)\n",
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
fn nested_local_count_receives_filters_but_not_highlights() {
    let count = "VAR base = 1 RETURN base + COUNTROWS(VALUES('Account'[Account Type]))";
    let query = format!(
        "EVALUATE VAR result = VAR n = {count}\n    RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)\nRETURN ADDCOLUMNS(result, \"Sales\", [Net sales EUR])"
    );
    assert!(
        success(&query, &account_request(), None)["dax"]
            .as_str()
            .unwrap()
            .contains(&format!("VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))"))
    );
    let hl = success(
        &query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
        None,
    )["highlightDax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hl.contains(&format!("VAR n = {count}")));
    assert!(hl.contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))"));
}

#[test]
fn auxiliary_table_arguments_filter_precomputed_winners() {
    for output in [
        "TOPN(1, VALUES('Trend Date'[Month Start]), CALCULATE([Net sales EUR], winners), DESC)",
        "SUMMARIZE(FILTER(CALCULATETABLE(Invoices, winners), 'Invoices'[Net Invoice Value] > 0), 'Invoices'[Customer Key])",
        r#"SUMMARIZECOLUMNS('Account'[Key], winners, "Sales", [Net sales EUR])"#,
        "ADDMISSINGITEMS('Account'[Key], SUMMARIZECOLUMNS('Account'[Key]), 'Account'[Key], winners)",
        "TOPN(COUNTROWS(winners), VALUES('Account'[Key]), 'Account'[Key], ASC)",
    ] {
        let query = format!(
            "EVALUATE VAR winners = TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC) RETURN {output}"
        );
        assert!(
            success(&query, &account_request(), None)["dax"]
                .as_str()
                .unwrap()
                .contains("VAR winners = TOPN(5, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC)")
        );
    }
}

#[test]
fn authored_order_filters_query_scoped_winners() {
    let query = concat!(
        "DEFINE VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)\n",
        "EVALUATE VALUES('Trend Date'[Month Start])\n",
        "ORDER BY CALCULATE([Invoiced EUR], KEEPFILTERS(winners)) DESC"
    );
    let dax = success(query, &account_request(), None)["dax"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dax.contains("VAR winners = TOPN(1, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC)"));
    assert!(dax.contains("ORDER BY CALCULATE(CALCULATE([Invoiced EUR], KEEPFILTERS(winners)), KEEPFILTERS(__ix_f1)) DESC"));
}

#[test]
fn replaced_rank_cannot_leave_filter_on_dead_table() {
    for (declaration, rank) in [
        ("", "CALCULATE([Net sales EUR], winners)"),
        ("VAR score = CALCULATE([Net sales EUR], winners)", "score"),
    ] {
        let query = format!(
            "EVALUATE VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)\n{declaration}\nRETURN TOPN(1, VALUES('Trend Date'[Month Start]), {rank}, DESC)"
        );
        let mut req = account_request();
        req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
        let result = run_rewrite(&query, &req, Some(&schema_value()));
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
        let mut live_req = req.clone();
        live_req["filters"] = json!([date_filter()]);
        let live = success(&query, &live_req, None);
        let out = live["dax"].as_str().unwrap();
        assert!(
            out.contains("VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)")
        );
        assert!(
            out.contains("TOPN(1, CALCULATETABLE(VALUES('Trend Date'[Month Start]), KEEPFILTERS(")
        );
    }
}

#[test]
fn replacing_local_rank_cannot_discard_the_only_filter_or_highlight() {
    let top = concat!(
        "EVALUATE TOPN(1, VALUES('Trend Date'[Month Start]), VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)\n",
        "    RETURN CALCULATE([Net sales EUR], winners), DESC)"
    );
    let order = "EVALUATE VALUES('Trend Date'[Month Start]) ORDER BY VAR t = VALUES('Account'[Account Type]) RETURN COUNTROWS(t) DESC";
    let highlighted = order.replace("VALUES('Trend Date'[Month Start])", "ADDCOLUMNS(VALUES('Trend Date'[Month Start]), \"Sales\", HASONEVALUE('Trend Date'[Month Start]))");
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
    let hl = json!({
        "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(),
        "highlightMode": "dualQuery",
        "orderBy": req["orderBy"]
    });
    for (query, interaction) in [(top, &req), (order, &req), (&highlighted, &hl)] {
        let result = run_rewrite(query, interaction, Some(&schema_value()));
        assert!(result["dax"].is_null());
        assert!(result["highlightDax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}

#[test]
fn replaced_rank_cannot_keep_filters_on_local_winners() {
    let query = concat!(
        "EVALUATE VAR result = VAR winners = VALUES('Account'[Key])\n",
        "    RETURN TOPN(1, VALUES('Trend Date'[Month Start]), COUNTROWS(winners), DESC)\n",
        "RETURN result"
    );
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" } }]);
    let result = run_rewrite(query, &req, Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn retained_local_tie_breaker_filters_order_without_transitioning_rank_locals() {
    for score in [
        "COUNTROWS(winners)",
        "VAR score = COUNTROWS(winners) RETURN score",
    ] {
        let tie = format!("VAR winners = VALUES('Account'[Key]) RETURN {score}");
        let query = format!(
            "EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, {tie}, DESC)\nORDER BY 'Trend Date'[Month Start] ASC, {tie} DESC"
        );
        let mut req = account_request();
        req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" }, "direction": "desc" }]);
        let result = success(&query, &req, None);
        let out = result["dax"].as_str().unwrap();
        let clauses: Vec<&str> = out.split("ORDER BY").collect();
        assert!(clauses[0].contains(&format!("CALCULATE({tie}, KEEPFILTERS(__ix_f1))")));
        assert!(clauses[1].contains(&format!(
            "VAR winners = CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)) RETURN {score}"
        )));
    }
}

#[test]
fn retained_rank_restores_all_table_sites_and_filter_intersections() {
    let query = concat!(
        "DEFINE VAR winners = TOPN(1, SUMMARIZECOLUMNS('Account'[Key], ALL('Account')), [Net sales EUR], DESC)\n",
        "EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, CALCULATE([Invoiced EUR], winners), DESC)\n",
        "ORDER BY 'Trend Date'[Month Start] ASC, CALCULATE([Invoiced EUR], winners) DESC"
    );
    let mut req = account_request();
    req["orderBy"] = json!([{ "column": { "table": "Trend Date", "column": "Month Start" }, "direction": "desc" }]);
    let result = success(query, &req, None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(ALL('Account')), KEEPFILTERS(__ix_f1)), CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC)"));
    assert_eq!(
        2,
        out.matches("CALCULATE(CALCULATE([Invoiced EUR], winners), KEEPFILTERS(__ix_f1))")
            .count()
    );
}

#[test]
fn filter_variable_ranks_only_selected_keys() {
    for expression in [
        "FILTER(TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC), TRUE())",
        "TREATAS(TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC), 'Account'[Key])",
    ] {
        let query = format!(
            "EVALUATE VAR pick = {expression} RETURN SUMMARIZECOLUMNS('Account'[Key], pick)"
        );
        let result = success(&query, &account_request(), None);
        let out = result["dax"].as_str().unwrap();
        assert!(out.contains("TOPN(1, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), 'Account'[Key], ASC)"));
        assert!(out.contains("KEEPFILTERS(pick), KEEPFILTERS(__ix_f1)"));
    }
}

#[test]
fn filter_variable_does_not_hide_top_inside_predicate() {
    let query = concat!(
        "EVALUATE VAR pick = FILTER(VALUES('Account'[Key]), 'Account'[Key] IN TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC))\n",
        "RETURN SUMMARIZECOLUMNS('Account'[Key], pick)"
    );
    let result = run_rewrite(query, &account_request(), Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn nested_predicate_top_cannot_be_mistaken_for_visited_input() {
    let query = concat!(
        "EVALUATE VAR pick = TREATAS(FILTER(VALUES('Account'[Key]),\n",
        "    'Account'[Key] IN TOPN(1, VALUES('Invoices'[Customer Key]), 'Invoices'[Customer Key], ASC)), 'Customers'[Key])\n",
        "RETURN SUMMARIZECOLUMNS('Customers'[Key], pick, \"Sales\", [Net sales EUR])"
    );
    let result = run_rewrite(query, &account_request(), Some(&schema_value()));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn bare_top_highlight_preserves_count_variables() {
    for (initializer, count) in [
        ("COUNTROWS(VALUES('Account'[Account Type]))", "n"),
        (
            "[Invoice line count]",
            "n + COUNTROWS(VALUES('Account'[Account Type]))",
        ),
    ] {
        let query = format!(
            "EVALUATE VAR n = {initializer} RETURN TOPN({count}, ADDCOLUMNS(VALUES('Account'[Key]), \"Sales\", [Net sales EUR]), 'Account'[Key], ASC)"
        );
        let result = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "dualQuery" }),
            None,
        );
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains(&format!(
                    "VAR n = {initializer} RETURN TOPN({count}, CALCULATETABLE(ADDCOLUMNS(CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))"
                ))
        );
    }
}

#[test]
fn local_alias_protects_query_level_count() {
    let query = concat!(
        "EVALUATE VAR sizeValue = COUNTROWS(VALUES('Account'[Account Type]))\n",
        "RETURN SELECTCOLUMNS(VAR n = sizeValue RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), \"K\", 'Account'[Key], \"Sales\", [Net sales EUR])"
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
        assert!(dax.contains("VAR sizeValue = COUNTROWS(VALUES('Account'[Account Type]))"));
        assert!(
            dax.contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))")
        );
    }
}
