mod common;

use common::*;
use serde_json::{Value, json};

#[test]
fn named_bindings_use_prepared_identities_and_require_all_proven_keys() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], 'Customers'[Key], "Sales", [Net sales EUR], "Ratio", DIVIDE([Net sales EUR], [Invoiced EUR]), "Constant", 1)"#;
    let schema = schema_value();
    let keys = json!([{"name":"key","ordinal":0},{"ordinal":1}]);
    let selection = json!([{"name":"ratio","missing":null},{"ordinal":2,"missing":0}]);
    let config = |keys: &Value, outputs: &Value| json!({"bindings":{"details":{"groupingKeys":keys,"highlightOutputs":outputs}}});
    let valid = config(&keys, &selection);
    let unbound = run_analyze(dax, None, Some(&schema));
    assert_eq!(unbound["tier"], "Canonical");
    assert_eq!(run_analyze(dax, Some(&valid), Some(&schema)), unbound);
    for invalid in [
        config(&json!([{"name":"Key"},{"ordinal":1}]), &selection),
        config(&json!([{"ordinal":1}]), &selection),
        config(
            &json!([{"ordinal":0},{"ordinal":1},{"ordinal":0}]),
            &selection,
        ),
        config(
            &json!([{"ordinal":0},{"ordinal":1},{"name":"Sales"}]),
            &selection,
        ),
        config(&keys, &json!([{"name":"Sales","ordinal":3}])),
        config(&keys, &json!([{"name":"Sales"},{"ordinal":2}])),
        config(&keys, &json!([{"name":"Key"}])),
        config(&keys, &json!([{"ordinal":0}])),
        config(&keys, &json!([{"name":"Constant"}])),
    ] {
        let analysis = run_analyze(dax, Some(&invalid), Some(&schema));
        assert_eq!(analysis["tier"], "Incompatible", "{invalid}");
        assert!(
            analysis["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "DAXR2025_QUERY_BINDING"
                    && d["message"].as_str().unwrap().contains("details"))
        );
    }
    let rollup = r#"EVALUATE SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Trend Date'[Year Month], "Total", 'Trend Date'[Month Start], "Subtotal"), "Sales", [Net sales EUR])"#;
    let outputs = json!([{"name":"Sales"}]);
    for (keys, tier) in [
        (
            vec!["Year Month", "Month Start", "Total", "Subtotal"],
            "Canonical",
        ),
        (vec!["Year Month", "Month Start", "Total"], "Incompatible"),
        (vec!["Year Month", "Total", "Subtotal"], "Incompatible"),
    ] {
        let refs = Value::Array(keys.into_iter().map(|name| json!({"name":name})).collect());
        let a = run_analyze(rollup, Some(&config(&refs, &outputs)), Some(&schema));
        assert_eq!(a["tier"], tier, "{a}");
    }
}

#[test]
fn binding_keys_distinguish_unclassified_outputs_from_known_non_keys() {
    let dax =
        r#"EVALUATE SELECTCOLUMNS('Account', "ID", 'Account'[Key], "Sales", [Net sales EUR])"#;
    let config = |name: &str| {
        json!({"bindings":{"detail":{
            "groupingKeys":[{"name":name}],"highlightOutputs":[{"name":"Sales"}]
        }}})
    };
    fn binding_error(analysis: &Value) -> &str {
        assert_eq!(analysis["tier"], "Incompatible");
        diagnostics(analysis)
            .iter()
            .find(|d| d["code"] == "DAXR2025_QUERY_BINDING")
            .unwrap()["message"]
            .as_str()
            .unwrap()
    }
    let unknown = run_analyze(dax, Some(&config("ID")), None);
    assert_eq!(unknown["outputColumns"][0]["role"], "unknown");
    let message = binding_error(&unknown);
    assert!(
        message.contains("ID") && message.contains("schema") && message.contains("classified"),
        "{message}"
    );

    let schema = schema_value();
    assert_eq!(
        run_analyze(dax, Some(&config("ID")), Some(&schema))["tier"],
        "Canonical"
    );
    let measure = run_analyze(dax, Some(&config("Sales")), Some(&schema));
    assert!(binding_error(&measure).contains("not a grouping column"));
}

#[test]
fn checked_in_outputs_detect_shape_and_lineage_drift_without_binding_intent() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], "Sales", [Net sales EUR])"#;
    let schema = schema_value();
    let seed = run_analyze(dax, None, Some(&schema));
    let config = json!({"expectedOutputs":seed["outputColumns"]});
    assert_eq!(run_analyze(dax, Some(&config), Some(&schema)), seed);
    for changed in [
        dax.replace("'Account'[Key], ", ""),
        dax.replace("Sales", "Revenue"),
        dax.replace("[Net sales EUR]", "[Invoiced EUR]"),
        dax.replace("[Net sales EUR]", "2 * [Net sales EUR]"),
        dax.replace(
            "[Net sales EUR]",
            "[Net sales EUR], \"Other\", [Net quantity]",
        ),
        "EVALUATE 'Account'".into(),
    ] {
        let result = run_rewrite(&changed, &json!({"config":config}), Some(&schema));
        assert_eq!(result["status"], "refused", "{changed}");
        assert!(
            result["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "DAXR2025_QUERY_BINDING"
                    && d["message"].as_str().unwrap().contains("expectedOutputs"))
        );
    }
}

#[test]
fn prepared_highlights_pair_only_selected_outputs_without_reranking() {
    let dax = r#"EVALUATE TOPN(5, SUMMARIZECOLUMNS('Account'[Key], "Sales", [Net sales EUR], "Ratio", DIVIDE([Net sales EUR], [Invoiced EUR]), "Other", [Net quantity]), [Sales], DESC) ORDER BY [Sales] DESC"#;
    let plan = run_prepare(dax, None, Some(&schema_value()));
    let handle = plan["handle"].as_i64().unwrap() as i32;
    let mut request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Ratio"}],"baselineCached":true});
    let ratio = run_rewrite_prepared(handle, &request);
    assert_eq!(ratio["appliedStrategy"]["highlightMode"], "singleQuery");
    assert_eq!(
        ratio["addedOutputColumns"],
        json!([{
            "name":"__hl_Ratio","role":"highlight","ordinal":4,"baseline":{"name":"Ratio","ordinal":2}
        }])
    );
    let pair = r#", "__hl_Ratio", IGNORE(CALCULATE(DIVIDE([Net sales EUR], [Invoiced EUR]), KEEPFILTERS(__ix_hl1)))"#;
    assert!(
        ratio["dax"]
            .as_str()
            .unwrap()
            .ends_with(&dax.replace("[Net quantity]", &format!("[Net quantity]{pair}")))
    );
    request["highlightOutputs"] = json!([{"ordinal":1}]);
    let sales = run_rewrite_prepared(handle, &request);
    let text = sales["dax"].as_str().unwrap();
    assert!(text.contains(r#""__hl_Sales", IGNORE(CALCULATE([Net sales EUR],"#));
    assert_eq!(text.matches("__hl_").count(), 1);
    assert_ne!(ratio["stateHash"], sales["stateHash"]);
    request["highlights"] = json!([]);
    let clear = run_rewrite_prepared(handle, &request);
    assert_eq!(clear["dax"], dax);
    assert!(clear["appliedStrategy"].get("highlightMode").is_none());
    assert!(clear.get("addedOutputColumns").is_none());
    assert!(run_release(handle));
}

#[test]
fn active_highlights_require_distinct_unambiguous_recalculable_outputs() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], 'Customers'[Key], "Value", [Invoiced EUR], "Other", [Net sales EUR], "Constant", 42)"#;
    let schema = schema_value();
    let analysis = run_analyze(dax, None, Some(&schema));
    let columns = &analysis["outputColumns"];
    assert_eq!(columns[0]["table"], "Account");
    assert_eq!(columns[1]["table"], "Customers");
    assert_eq!(columns[0]["name"], columns[1]["name"]);
    for mode in ["auto", "dualQuery", "highlightOnly", "singleQuery"] {
        let mut request = json!({"highlights":account_filters(),"highlightMode":mode});
        assert_eq!(
            run_rewrite(dax, &request, Some(&schema))["status"],
            "refused"
        );
        for refs in [
            json!([]),
            json!("all"),
            json!([{"all":true}]),
            json!([{"name":"*"}]),
            json!([{"name":"key"}]),
            json!([{"name":"missing"}]),
            json!([{"ordinal":-1}]),
            json!([{"ordinal":5}]),
            json!([{"name":"Value","ordinal":0}]),
            json!([{"name":"Key","ordinal":1}]),
            json!([{"name":"Constant"}]),
            json!([{"ordinal":2},{"name":"Value","ordinal":2}]),
            json!([{"ordinal":2},{"name":"missing"}]),
        ] {
            request["highlightOutputs"] = refs;
            let result = run_rewrite(dax, &request, Some(&schema));
            assert_eq!(result["status"], "refused", "{request}: {result}");
            assert!(result.get("dax").is_none() && result.get("highlightDax").is_none());
        }
        request["highlightOutputs"] = json!([{"name":"Value","ordinal":2}]);
        let result = success(dax, &request, None);
        if matches!(mode, "auto" | "singleQuery") {
            assert!(
                result["dax"]
                    .as_str()
                    .unwrap()
                    .contains(r#""__hl_Value", IGNORE(CALCULATE([Invoiced EUR],"#)
            );
            assert_eq!(result["addedOutputColumns"][0]["baseline"]["ordinal"], 2);
        }
    }
    let result = success(
        dax,
        &json!({"highlights":account_filters(),"highlightOutputs":[{"ordinal":3},{"ordinal":2}]}),
        None,
    );
    let added = &result["addedOutputColumns"];
    assert_eq!(added[0]["baseline"]["ordinal"], 3);
    assert_eq!(added[1]["baseline"]["ordinal"], 2);
    assert_ne!(added[0]["name"], added[1]["name"]);
}

#[test]
fn duplicate_extension_aliases_refuse_filters_and_ordinal_highlights() {
    let schema = schema_value();
    for dax in [
        r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], "Value", [Net sales EUR], "Value", [Invoiced EUR])"#,
        r#"EVALUATE ROW("Sales", [Net sales EUR], "SALES", [Invoiced EUR])"#,
        r#"EVALUATE SELECTCOLUMNS(VALUES('Account'[Key]), "B", [Net sales EUR], 'Account'[Key], "B", [Invoiced EUR])"#,
        r#"EVALUATE DISTINCT(SELECTCOLUMNS(VALUES('Account'[Key]), "B", [Net sales EUR], 'Account'[Key], "B", [Invoiced EUR]))"#,
    ] {
        let analysis = run_analyze(dax, None, Some(&schema));
        assert_eq!(analysis["tier"], "Incompatible");
        assert_eq!(analysis["capabilities"]["singleQueryHighlight"], false);
        assert_eq!(analysis["capabilities"]["dynamicSort"], false);
        assert!(has_diag(&analysis, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
        for request in [
            account_request(),
            json!({"highlights":account_filters(),"highlightOutputs":[{"ordinal":if dax.contains("SUMMARIZECOLUMNS") {1} else {0}}]}),
        ] {
            let result = run_rewrite(dax, &request, Some(&schema));
            assert_eq!(result["status"], "refused", "{result}");
            assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
            assert!(result.get("dax").is_none() && result.get("highlightDax").is_none());
        }
    }
}

#[test]
fn precomputed_geomean_is_recalculated_in_the_highlight_query() {
    let dax = r#"EVALUATE VAR g = GEOMEAN('Account'[Key]) RETURN ROW("Sales", DIVIDE([Net sales EUR], g))"#;
    let mut request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
    let result = success(dax, &request, None);
    assert_eq!(result["appliedStrategy"]["highlightMode"], "dualQuery");
    assert!(
        result["highlightDax"]
            .as_str()
            .unwrap()
            .contains("VAR g = CALCULATE(GEOMEAN('Account'[Key]), KEEPFILTERS(__ix_hl1))")
    );
    request["highlightMode"] = "singleQuery".into();
    assert!(has_diag(
        &run_rewrite(dax, &request, Some(&schema_value())),
        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
    ));
}

#[test]
fn column_only_iterators_remain_computed_through_implicit_projection() {
    for function in ["RANKX", "GEOMEANX"] {
        let dax = format!(
            r#"EVALUATE SELECTCOLUMNS(SELECTCOLUMNS(ADDCOLUMNS(VALUES('Account'[Key]),
            "B", {function}(Invoices, 'Invoices'[Net Invoice Value])), 'Account'[Key], [B]),
            "Rate", DIVIDE([B], [Invoiced EUR]))"#
        );
        let mut request =
            json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Rate"}]});
        assert_eq!(
            success(&dax, &request, None)["appliedStrategy"]["highlightMode"],
            "dualQuery"
        );
        request["highlightMode"] = "singleQuery".into();
        assert!(has_diag(
            &run_rewrite(&dax, &request, Some(&schema_value())),
            "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
        ));
    }
}

#[test]
fn iterator_pairs_do_not_transition_the_row_before_calculate_filters() {
    for function in ["ADDCOLUMNS", "SELECTCOLUMNS"] {
        let filtered =
            r#"CALCULATE([Net sales EUR], 'Account'[Key] = 2, 'Account'[Account Type] = "B")"#;
        let dax = format!(
            r#"EVALUATE {function}('Account', "Sales", {filtered}, "Plain", CALCULATE([Net sales EUR]))"#
        );
        let mut request =
            json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
        let result = success(&dax, &request, None);
        assert_eq!(result["appliedStrategy"]["highlightMode"], "dualQuery");
        assert_eq!(result["dax"], dax);
        assert!(result["highlightDax"].as_str().unwrap().contains(filtered));
        request["highlightMode"] = "singleQuery".into();
        assert!(has_diag(
            &run_rewrite(&dax, &request, Some(&schema_value())),
            "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
        ));
        request["highlightOutputs"] = json!([{"name":"Plain"}]);
        assert_eq!(
            success(&dax, &request, None)["appliedStrategy"]["highlightMode"],
            "singleQuery"
        );
    }
}

#[test]
fn iterator_aggregates_do_not_gain_context_transition_from_pairing() {
    for function in ["ADDCOLUMNS", "SELECTCOLUMNS"] {
        let dax = format!(
            r#"EVALUATE VAR v = [Invoiced EUR] RETURN {function}(VALUES('Account'[Key]), "Earlier", v, "N", COUNTROWS(Invoices), "Rank", RANKX('Account', [Net sales EUR]), "G", GEOMEANX(Invoices, [Net sales EUR]), "Rate", DIVIDE([Net sales EUR], [Invoiced EUR]))"#
        );
        let mut request = json!({"highlights":account_filters()});
        for name in ["N", "Rank", "G"] {
            request["highlightOutputs"] = json!([{"name":name}]);
            request["highlightMode"] = "auto".into();
            let result = success(&dax, &request, None);
            assert_eq!(result["appliedStrategy"]["highlightMode"], "dualQuery");
            assert!(
                result["highlightDax"]
                    .as_str()
                    .unwrap()
                    .contains(r#""N", COUNTROWS(Invoices)"#)
            );
            request["highlightMode"] = "singleQuery".into();
            let refused = run_rewrite(&dax, &request, Some(&schema_value()));
            assert!(has_diag(
                &refused,
                "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
            ));
        }
        request["highlightOutputs"] = json!([{"name":"Rate"}]);
        assert_eq!(
            success(&dax, &request, None)["appliedStrategy"]["highlightMode"],
            "singleQuery"
        );
    }
}

#[test]
fn structural_and_inherited_names_cannot_become_pairs_or_join_keys() {
    let mut schema = schema_value();
    schema["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"table":"Account","name":"__HL_Sales","dataType":"Int64"}));
    for table in [
        r#"SUMMARIZE(ADDCOLUMNS('Account', "__hl_Sales2", 1), [__hl_Sales2], "Sales2", [Net sales EUR])"#,
        r#"ADDCOLUMNS('Account', "Sales", [Net sales EUR])"#,
        r#"ADDCOLUMNS(DATATABLE("Id", INTEGER, "__hl_Sales", INTEGER, {{1,2}}), "Sales", [Net sales EUR])"#,
        r#"NATURALINNERJOIN(SUMMARIZE('Account', 'Account'[Key], 'Account'[__HL_Sales]), ADDCOLUMNS(VALUES('Account'[Key]), "Sales", [Net sales EUR]))"#,
    ] {
        let dax = format!("EVALUATE {table}");
        let name = if table.contains("Sales2") {
            "Sales2"
        } else {
            "Sales"
        };
        let mut request =
            json!({"highlights":account_filters(),"highlightOutputs":[{"name":name}]});
        assert_eq!(
            success(&dax, &request, Some(&schema))["appliedStrategy"]["highlightMode"],
            "dualQuery"
        );
        request["highlightMode"] = "singleQuery".into();
        assert!(has_diag(
            &run_rewrite(&dax, &request, Some(&schema)),
            "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
        ));
    }
}

#[test]
fn syntax_only_output_aliases_do_not_hide_measure_dependencies() {
    let request = json!({"highlights":account_filters(),"highlightMode":"dualQuery","highlightOutputs":[{"name":"Sales"}]});
    for dax in [
        r#"EVALUATE SUMMARIZECOLUMNS('Account'[Key], "Sales", [Sales])"#,
        r#"EVALUATE ROW("Sales", [Sales])"#,
        r#"EVALUATE VAR v = [Sales] RETURN ROW("Sales", v)"#,
        r#"EVALUATE SELECTCOLUMNS(ROW("A", 1), "Sales", [Sales])"#,
        r#"EVALUATE ROW("Other", 1, "Sales", [Other] * 2)"#,
    ] {
        let result = run_rewrite(dax, &request, None);
        assert_eq!(result["dax"], dax, "{result}");
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains("KEEPFILTERS(__ix_hl1)"),
            "{result}"
        );
    }
    for dax in [
        r#"EVALUATE SELECTCOLUMNS(ROW("Sales", 1), "Sales", [Sales])"#,
        r#"EVALUATE SELECTCOLUMNS(GENERATESERIES(1, 2), "Sales", [Value])"#,
    ] {
        assert_eq!(run_rewrite(dax, &request, None)["status"], "refused");
    }
}

#[test]
fn shared_natural_join_outputs_keep_both_operands_measure_dependencies() {
    let request = json!({"highlights":account_filters(),"highlightMode":"dualQuery","highlightOutputs":[{"name":"A"}]});
    for join in ["NATURALINNERJOIN", "NATURALLEFTOUTERJOIN"] {
        let dax = format!(r#"EVALUATE {join}(ROW("A", [A]), ROW("A", [A]))"#);
        let result = run_rewrite(&dax, &request, None);
        assert_eq!(result["dax"], dax);
        let filtered = r#"CALCULATETABLE(ROW("A", [A]), KEEPFILTERS(__ix_hl1))"#;
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .ends_with(&format!("{join}({filtered}, {filtered})")),
            "{result}"
        );

        let right_only = format!(r#"EVALUATE {join}(ROW("A", 1), ROW("A", [Net sales EUR]))"#);
        let result = success(&right_only, &request, None);
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains(r#"CALCULATETABLE(ROW("A", [Net sales EUR]), KEEPFILTERS(__ix_hl1))"#)
        );
    }
}

#[test]
fn correlated_scalar_variables_bind_where_declared() {
    let request = json!({"highlights":account_filters(),"highlightMode":"dualQuery","highlightOutputs":[{"name":"Sales"}]});
    let left = r#"ADDCOLUMNS(VALUES('Account'[Key]), "Computed", [Net sales EUR])"#;
    for op in ["GENERATE", "GENERATEALL"] {
        let dax =
            format!(r#"EVALUATE {op}({left}, VAR v = [Computed] RETURN ROW("Sales", v * 2))"#);
        let result = success(&dax, &request, None);
        assert_eq!(result["dax"], dax);
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .contains("KEEPFILTERS(__ix_hl1)")
        );
        let fixed = dax.replace("[Net sales EUR]", "1");
        assert_eq!(
            run_rewrite(&fixed, &request, Some(&schema_value()))["status"],
            "refused"
        );
    }
}

#[test]
fn correlated_generate_outputs_inherit_only_the_referenced_left_calculations() {
    for op in ["GENERATE", "GENERATEALL"] {
        let dax = format!(
            r#"EVALUATE {op}(ADDCOLUMNS(VALUES('Account'[Key]), "Computed", [Net sales EUR], "Constant", 1), ROW("Twice", [Computed] * 2, "Fixed", [Constant] * 2))"#
        );
        for mode in ["dualQuery", "highlightOnly"] {
            let mut request = json!({"highlights":account_filters(),"highlightMode":mode,"highlightOutputs":[{"name":"Twice"}]});
            let result = success(&dax, &request, None);
            assert_eq!(result["appliedStrategy"]["highlightMode"], mode);
            let text = if mode == "dualQuery" {
                &result["highlightDax"]
            } else {
                &result["dax"]
            };
            assert!(text.as_str().unwrap().contains("KEEPFILTERS(__ix_hl1)"));
            request["highlightOutputs"] = json!([{"name":"Fixed"}]);
            assert_eq!(
                run_rewrite(&dax, &request, Some(&schema_value()))["status"],
                "refused"
            );
        }
        let forced = json!({"highlights":account_filters(),"highlightMode":"singleQuery","highlightOutputs":[{"name":"Twice"}]});
        assert!(has_diag(
            &run_rewrite(&dax, &forced, Some(&schema_value())),
            "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
        ));
    }
}

#[test]
fn inherited_and_derived_calculations_remain_selectable_without_replaying_aliases() {
    let input = r#"ADDCOLUMNS(VALUES('Account'[Key]), "Computed", [Net sales EUR])"#;
    let join = format!("NATURALLEFTOUTERJOIN({input}, VALUES('Account'[Key]))");
    for (table, name) in [
        (format!(r#"ADDCOLUMNS({join}, "B", [Invoiced EUR])"#), "Computed"),
        (format!(r#"SELECTCOLUMNS({input}, "Sales", [Computed] * 2)"#), "Sales"),
        (format!(r#"SELECTCOLUMNS({input}, "Sales", [Computed] * [Invoiced EUR])"#), "Sales"),
        (format!(r#"SELECTCOLUMNS(SELECTCOLUMNS({input}, 'Account'[Key], [Computed]), "Sales", DIVIDE([Computed], [Invoiced EUR]))"#), "Sales"),
        (r#"DISTINCT(UNION(ROW("K", 1, "Sales", 0), SUMMARIZE('Account', 'Account'[Key], "S", [Net sales EUR])))"#.to_string(), "Sales"),
        (r#"SELECTCOLUMNS(DISTINCT(UNION(ROW("A", 0), ROW("B", [Net sales EUR]))), "Sales", [A] * 2)"#.to_string(), "Sales"),
        (r#"GENERATE(VALUES('Account'[Key]), ROW("Sales", [Net sales EUR]))"#.to_string(), "Sales"),
    ] {
        let dax = format!("EVALUATE {table}");
        let analysis = run_analyze(&dax, None, Some(&schema_value()));
        let columns = analysis["outputColumns"].as_array().unwrap();
        assert_eq!(columns.iter().filter(|c| c["name"] == name).count(), 1, "{analysis}");
        if analysis["outputColumnsComplete"] == false {
            assert!(columns.iter().all(|c| c["ordinal"].is_null()));
        }
        let mut request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":name}]});
        let result = success(&dax, &request, None);
        assert_eq!(result["appliedStrategy"]["highlightMode"], "dualQuery", "{dax}");
        assert!(result.get("addedOutputColumns").is_none());
        request["highlightMode"] = "singleQuery".into();
        assert!(has_diag(&run_rewrite(&dax, &request, Some(&schema_value())), "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"));
    }
}

#[test]
fn mixed_selection_falls_back_as_a_unit_and_separate_queries_keep_every_output() {
    let dax = r#"EVALUATE VAR v = [Invoiced EUR] RETURN ROW("Earlier", v, "Direct", [Net sales EUR], "Extra", [Net quantity])"#;
    let mut request =
        json!({"highlights":account_filters(), "highlightOutputs":[{"name":"Direct"}]});
    let paired = success(dax, &request, None);
    assert_eq!(paired["appliedStrategy"]["highlightMode"], "singleQuery");
    assert_eq!(paired["addedOutputColumns"].as_array().unwrap().len(), 1);
    request["highlightOutputs"] = json!([{"name":"Direct"},{"name":"Earlier"}]);
    let fallback = success(dax, &request, None);
    assert_eq!(fallback["appliedStrategy"]["highlightMode"], "dualQuery");
    assert_eq!(fallback["dax"], dax);
    assert!(has_diag(&fallback, "DAXR3012_HIGHLIGHT_FALLBACK"));
    request["highlightMode"] = "singleQuery".into();
    let refused = run_rewrite(dax, &request, Some(&schema_value()));
    assert!(has_diag(
        &refused,
        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
    ));
    assert!(refused.get("dax").is_none());
    assert!(refused["appliedStrategy"].get("highlightMode").is_none());
    request["highlightOutputs"] = json!([{"name":"Direct"}]);
    for mode in ["dualQuery", "highlightOnly"] {
        request["highlightMode"] = mode.into();
        let result = success(dax, &request, None);
        assert_eq!(result["appliedStrategy"]["highlightMode"], mode);
        let subset = &result[if mode == "dualQuery" {
            "highlightDax"
        } else {
            "dax"
        }];
        assert_eq!(subset, &fallback["highlightDax"]);
        assert!(
            subset.as_str().unwrap().contains(
                r#"ROW("Earlier", v, "Direct", [Net sales EUR], "Extra", [Net quantity])"#
            )
        );
        assert!(result.get("addedOutputColumns").is_none());
    }
}

#[test]
fn pairing_reserves_only_sort_helpers_added_by_this_request() {
    let schema = json!({
        "tables":[{"name":"T"}], "relationships":[],
        "columns":[
            {"table":"T","name":"Label","dataType":"String","sortByColumn":"__HL_Sales"},
            {"table":"T","name":"__HL_Sales","dataType":"Int64"}
        ],
        "measures":[{"table":"T","name":"Sales"}]
    });
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('T'[Label], "Sales", [Sales])"#;
    let label = json!({"table":"T","column":"Label"});
    let mut request = json!({
        "highlights":[{"kind":"set","column":label,"values":["x"]}],
        "highlightOutputs":[{"name":"Sales"}], "orderBy":[{"column":label}]
    });
    let fallback = success(dax, &request, Some(&schema));
    assert_eq!(fallback["appliedStrategy"]["highlightMode"], "dualQuery");
    assert!(has_diag(&fallback, "DAXR3012_HIGHLIGHT_FALLBACK"));
    assert_eq!(
        fallback["addedOutputColumns"],
        json!([{"name":"__HL_Sales","table":"T","role":"sortHelper","ordinal":0,"dataType":"Int64"}])
    );
    for output in ["dax", "highlightDax"] {
        let text = fallback[output].as_str().unwrap();
        assert!(text.contains("SUMMARIZECOLUMNS('T'[__HL_Sales], 'T'[Label],"));
        assert!(text.ends_with("ORDER BY 'T'[__HL_Sales] ASC"));
        assert!(!text.contains(r#""__hl_Sales""#));
    }
    request["highlightMode"] = "singleQuery".into();
    let refused = run_rewrite(dax, &request, Some(&schema));
    assert!(has_diag(
        &refused,
        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
    ));
    assert!(refused.get("dax").is_none() && refused.get("highlightDax").is_none());
    assert!(refused.get("addedOutputColumns").is_none());

    let select = r#"EVALUATE SELECTCOLUMNS('T', "Label", 'T'[Label], "Sales", [Sales])"#;
    let renamed = success(select, &request, Some(&schema));
    assert_eq!(renamed["addedOutputColumns"][0]["name"], "__hl_Sales");
    assert_eq!(renamed["addedOutputColumns"][1]["name"], "__ix_sort0");
    request["orderBy"] = json!([{"alias":"Sales"}]);
    let paired = success(dax, &request, Some(&schema));
    assert_eq!(paired["appliedStrategy"]["highlightMode"], "singleQuery");
    assert_eq!(paired["addedOutputColumns"][0]["name"], "__hl_Sales");
}

#[test]
fn unrelated_alias_collisions_do_not_change_the_selected_pair() {
    let request = json!({"highlights":account_filters(), "highlightOutputs":[{"name":"Sales"}]});
    for extra in ["", r#", "Units", [Net quantity], "__hl_Units", 0"#] {
        let dax = format!(r#"EVALUATE ROW("Sales", [Net sales EUR]{extra})"#);
        let result = success(&dax, &request, None);
        assert_eq!(result["appliedStrategy"]["highlightMode"], "singleQuery");
        assert_eq!(result["addedOutputColumns"].as_array().unwrap().len(), 1);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .ends_with(r#", "__hl_Sales", CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1)))"#)
        );
    }
}

#[test]
fn renamed_materialized_ratios_require_separate_recalculation() {
    let dax = r#"EVALUATE SELECTCOLUMNS(ADDCOLUMNS(VALUES('Account'[Key]), "Rate", DIVIDE([Net sales EUR], [Invoiced EUR])), "Ratio", [Rate], "Sales", [Net sales EUR])"#;
    let request = json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Ratio"}]});
    let result = success(dax, &request, None);
    assert_eq!(result["appliedStrategy"]["highlightMode"], "dualQuery");
    assert!(
        result["highlightDax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(ADDCOLUMNS(")
    );
}

#[test]
fn prepared_columns_preserve_identity_through_renames_and_table_wrappers() {
    let dax = r#"DEFINE VAR Grain = SUMMARIZECOLUMNS('Account'[Account Type], 'Account'[Key])
EVALUATE VAR Extended = ADDCOLUMNS(Grain, "Amount", [Net sales EUR])
VAR Projected = SELECTCOLUMNS(Extended, "Label", 'Account'[Account Type], "Id", [Key], "Revenue", [Amount])
RETURN TOPN(5, SELECTCOLUMNS(Projected, "Item", [Id], "Item", [Label], "Total", [Revenue],
    "Adjusted", [Id] + [Revenue] + [Id]), [Total], DESC)"#;
    let mut schema = schema_value();
    let measure = schema["measures"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|m| m["name"] == "Net sales EUR")
        .unwrap();
    measure["dataType"] = "Currency".into();
    let prepared = run_prepare(dax, None, Some(&schema));
    let analysis = &prepared["analysis"];
    assert_eq!(*analysis, run_analyze(dax, None, Some(&schema)));
    assert_eq!(analysis["outputColumnsComplete"], true);
    let id = json!({"kind":"column","table":"Account","name":"Key"});
    let amount = json!({"kind":"measure","table":"Invoices","name":"Net sales EUR"});
    assert_eq!(
        analysis["outputColumns"],
        json!([
            {"ordinal":0,"name":"Item","role":"groupingKey","dataType":"Int64",
                "lineage":{"kind":"direct","source":id}},
            {"ordinal":1,"name":"Item","role":"groupingKey","dataType":"String",
                "lineage":{"kind":"direct","source":{"kind":"column","table":"Account","name":"Account Type"}}},
            {"ordinal":2,"name":"Total","role":"measure","dataType":"Currency",
                "lineage":{"kind":"direct","source":amount}},
            {"ordinal":3,"name":"Adjusted","role":"expression",
                "lineage":{"kind":"derived","dependencies":[id,amount]}}
        ])
    );
    assert!(run_release(prepared["handle"].as_i64().unwrap() as i32));
}

#[test]
fn grouping_identity_is_distinct_from_projection_width() {
    let schema = schema_value();
    let grouped = r#"SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Account'[Key], "Total"), "Sales", [Net sales EUR])"#;
    let ranked = format!("TOPN(1, {grouped}, [Sales])");
    let analysis = run_analyze(&format!("EVALUATE {ranked}"), None, Some(&schema));
    assert_eq!(analysis["groupingKeysComplete"], true);
    for expr in [
        format!("SELECTCOLUMNS({ranked}, 'Account'[Key], [Sales])"),
        format!("UNION({ranked}, {ranked})"),
        r#"SUMMARIZE('Account', ROLLUP('Account'[Key]), "Sales", [Net sales EUR])"#.into(),
    ] {
        let analysis = run_analyze(&format!("EVALUATE {expr}"), None, Some(&schema));
        assert_eq!(analysis["outputColumnsComplete"], true, "{expr}");
        assert_ne!(analysis["groupingKeysComplete"], true, "{expr}");
    }
}

#[test]
fn summarize_rollup_keeps_named_highlight_outputs() {
    let dax = r#"EVALUATE SUMMARIZE('Account', ROLLUP('Account'[Account Type]), "Sales", [Net sales EUR])"#;
    let request = json!({"highlights":account_filters(),"highlightMode":"dualQuery","highlightOutputs":[{"name":"Sales"}]});
    let result = success(dax, &request, None);
    assert_eq!(result["dax"], dax);
    assert!(
        result["highlightDax"]
            .as_str()
            .unwrap()
            .contains(dax.trim_start_matches("EVALUATE "))
    );
}

#[test]
fn rollup_keys_and_subtotals_are_structural_outputs() {
    for dax in [
        r#"EVALUATE SUMMARIZE('Account', ROLLUP(ROLLUPGROUP('Account'[Account Type], 'Account'[Key])), "Total", ISSUBTOTAL('Account'[Key]), "Sales", [Net sales EUR])"#,
        r#"EVALUATE SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(ROLLUPGROUP('Account'[Account Type], 'Account'[Key]), "Total"), "Sales", [Net sales EUR])"#,
    ] {
        let schema = schema_value();
        let analysis = run_analyze(dax, None, Some(&schema));
        let columns = &analysis["outputColumns"];
        assert_eq!(columns[0]["name"], "Account Type", "{analysis}");
        assert_eq!(columns[1]["name"], "Key");
        assert_eq!(columns[2]["role"], "rollupFlag");
        assert_eq!(columns[3]["name"], "Sales");
        let mut request =
            json!({"highlights":account_filters(),"highlightOutputs":[{"ordinal":3}]});
        let result = success(dax, &request, Some(&schema));
        assert_eq!(
            result["addedOutputColumns"][0]["baseline"],
            json!({"name":"Sales","ordinal":3})
        );
        for name in ["Key", "Total"] {
            request["highlightOutputs"] = json!([{"name":name}]);
            assert_eq!(
                run_rewrite(dax, &request, Some(&schema))["status"],
                "refused"
            );
        }
    }
}

#[test]
fn rollup_flag_references_remain_local_in_rank_and_order() {
    let summary = r#"SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Account'[Account Type], "Total"), "Sales", [Net sales EUR])"#;
    let dax = format!("EVALUATE TOPN(5, {summary}, [Total], DESC) ORDER BY [Total] DESC");
    let request = json!({"highlights":account_filters(),"highlightMode":"dualQuery","highlightOutputs":[{"name":"Sales"}]});
    for schema in [Some(schema_value()), None] {
        let result = run_rewrite(&dax, &request, schema.as_ref());
        assert_eq!(result["dax"], dax, "{result}");
        assert!(
            result["highlightDax"]
                .as_str()
                .unwrap()
                .ends_with(", [Total], DESC) ORDER BY [Total] DESC")
        );
    }
    let duplicate = summary.replace("\"Total\"", "\"Sales\"");
    assert!(has_diag(
        &run_analyze(
            &format!("EVALUATE {duplicate}"),
            None,
            Some(&schema_value())
        ),
        "DAXR2004_AMBIGUOUS_FILTER_TARGET"
    ));
}

#[test]
fn rollup_variation_keeps_known_extensions_without_guessing_ordinals() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Trend Date'[Month Start].[Date], "Total"), "Sales", [Net sales EUR])"#;
    let schema = schema_value();
    let analysis = run_analyze(dax, None, Some(&schema));
    assert_eq!(analysis["outputColumnsComplete"], false);
    let columns = &analysis["outputColumns"];
    assert_eq!(columns[0]["role"], "rollupFlag");
    assert_eq!(columns[1]["name"], "Sales");
    assert!(columns[1]["ordinal"].is_null());
    let request = json!({"highlights":account_filters(),"highlightMode":"dualQuery","highlightOutputs":[{"name":"Sales"}]});
    assert_eq!(success(dax, &request, Some(&schema))["dax"], dax);
}

#[test]
fn rollup_of_computed_grouping_key_still_requires_separate_queries() {
    let dax = r#"EVALUATE SUMMARIZE(ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]), ROLLUP([A]), "B", [Invoiced EUR])"#;
    let result = success(
        dax,
        &json!({"highlights":account_filters(),"highlightOutputs":[{"name":"B"}]}),
        None,
    );
    assert_eq!(result["appliedStrategy"]["highlightMode"], "dualQuery");
}

#[test]
fn rollup_groups_precede_flags_and_filters_are_not_outputs() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS(
        ROLLUPADDISSUBTOTAL(ROLLUPGROUP('Trend Date'[Year Month], 'Trend Date'[Month Start]), "All months",
            TREATAS({1}, 'Account'[Key]), 'Account'[Account Type], "All types"),
        NONVISUAL(VALUES('Account'[Key])), "Sales", IGNORE('Invoices'[Net sales EUR]),
        "Twice", [Net sales EUR] * 2)"#;
    let analysis = run_analyze(dax, None, Some(&schema_value()));
    let columns = analysis["outputColumns"].as_array().unwrap();
    let roles: Vec<_> = columns
        .iter()
        .map(|c| json!([c["name"], c["role"]]))
        .collect();
    assert_eq!(
        Value::Array(roles),
        json!([
            ["Year Month", "groupingKey"],
            ["Month Start", "sortHelper"],
            ["Account Type", "groupingKey"],
            ["All months", "rollupFlag"],
            ["All types", "rollupFlag"],
            ["Sales", "measure"],
            ["Twice", "expression"]
        ])
    );
    assert_eq!(columns[0]["table"], "Trend Date");
    assert_eq!(columns[1]["isGroupingKey"], true);
    assert_eq!(analysis["groupingKeysComplete"], true);
    assert_eq!(columns[3]["lineage"]["kind"], "unknown");
    assert_eq!(columns[6]["lineage"]["dependencies"][0]["kind"], "measure");
}

#[test]
fn unknown_or_ambiguous_inputs_never_supply_direct_lineage() {
    let schema = schema_value();
    let join = fixture("04-round-2.dax");
    let analysis = run_analyze(&join, None, Some(&schema));
    assert_eq!(analysis["outputColumnsComplete"], false);
    assert_ne!(analysis["groupingKeysComplete"], true);
    let columns = analysis["outputColumns"].as_array().unwrap();
    assert_eq!(
        columns.iter().map(|c| &c["name"]).collect::<Vec<_>>(),
        [
            "Year Month",
            "Month Start",
            "Sales",
            "Budget",
            "ReturnsPct",
            "OTD"
        ]
    );
    assert!(
        columns
            .iter()
            .all(|c| c["ordinal"].is_null() && c["lineage"]["kind"] == "unknown")
    );
    assert_eq!(
        run_rewrite(&join, &account_request(), Some(&schema))["status"],
        "ok"
    );
    for dax in [
        r#"EVALUATE SELECTCOLUMNS(ROW("A", 1, "a", 2), "Value", [A])"#,
        r#"EVALUATE SELECTCOLUMNS(NATURALINNERJOIN('Account','Customers'), "Value", 'Account'[Key])"#,
        r#"EVALUATE UNION(SELECTCOLUMNS('Account', "Value", 'Account'[Key]), ROW("Other", 1))"#,
        r#"DEFINE MEASURE 'Invoices'[Net sales EUR] = 2 EVALUATE ROW("Value", [Net sales EUR])"#,
    ] {
        let a = run_analyze(dax, None, Some(&schema));
        assert_eq!(
            a["outputColumns"],
            json!([{"name":"Value","ordinal":0,"role":"unknown",
            "lineage":{"kind":"unknown"}}]),
            "{dax}"
        );
    }
    let no_schema = run_analyze(KPI, None, None);
    assert_eq!(no_schema["outputColumns"][0]["lineage"]["kind"], "unknown");
    let partial = run_analyze(
        r#"EVALUATE ADDCOLUMNS('Account', "Sales", [Net sales EUR])"#,
        None,
        Some(&schema),
    );
    assert_eq!(partial["outputColumnsComplete"], false);
    assert_eq!(partial["outputColumns"][0]["role"], "measure");
    assert_eq!(
        partial["outputColumns"][0].get("ordinal"),
        Some(&Value::Null)
    );
}

#[test]
fn implicit_outputs_keep_syntactic_identity_without_model_lineage() {
    for dax in [
        "EVALUATE UNION(VALUES('Account'[Key]), VALUES('Account'[Key]))",
        "EVALUATE SELECTCOLUMNS('Account', 'Account'[Key])",
    ] {
        let analysis = run_analyze(dax, None, None);
        assert_eq!(analysis["outputColumnsComplete"], true, "{dax}");
        assert_eq!(
            analysis["outputColumns"],
            json!([
                {"table":"Account","name":"Key","ordinal":0,"role":"unknown","lineage":{"kind":"unknown"}}
            ]),
            "{dax}"
        );
    }
    let analysis = run_analyze(r#"EVALUATE SELECTCOLUMNS(ROW("A", 1), [A])"#, None, None);
    assert_eq!(analysis["outputColumnsComplete"], true);
    assert_eq!(
        analysis["outputColumns"],
        json!([
            {"name":"A","ordinal":0,"role":"expression","lineage":{"kind":"derived","dependencies":[]}}
        ])
    );
}

#[test]
fn local_definitions_shadow_schema_columns_and_their_types() {
    for definition in [
        "COLUMN 'Account'[Key] = 1",
        r#"TABLE 'Account' = ROW("Key", 1)"#,
    ] {
        let dax = format!("DEFINE {definition} EVALUATE SUMMARIZECOLUMNS('Account'[Key])");
        let analysis = run_analyze(&dax, None, Some(&schema_value()));
        let key = &analysis["outputColumns"][0];
        assert_eq!(key["lineage"]["kind"], "unknown", "{analysis}");
        assert!(key.get("dataType").is_none());
    }
}

#[test]
fn a_sort_helper_shared_with_the_left_join_input_is_not_a_new_output() {
    for join in ["NATURALLEFTOUTERJOIN", "NATURALINNERJOIN"] {
        let dax = format!(
            r#"EVALUATE {join}(
            SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start]),
            SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR]))"#
        );
        let result = success(&dax, &json!({"orderBy":[{"column":month_field()}]}), None);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains("SUMMARIZECOLUMNS('Trend Date'[Month Start], ")
        );
        assert!(result.get("addedOutputColumns").is_none(), "{result}");
    }
}

#[test]
fn only_successful_shape_changes_report_added_columns_in_final_order() {
    let schema = schema_value();
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR])"#;
    let plan = run_prepare(dax, None, Some(&schema));
    let handle = plan["handle"].as_i64().unwrap() as i32;
    let sort = json!([{"column":month_field()}]);
    let request = json!({"orderBy":sort, "highlightOutputs": [{"name":"Sales"}], "highlights":account_filters(), "highlightMode":"singleQuery"});
    let rewritten = run_rewrite_prepared(handle, &request);
    assert_eq!(
        rewritten["addedOutputColumns"],
        json!([
            {"ordinal":0,"name":"Month Start","table":"Trend Date","role":"sortHelper","dataType":"DateTime"},
            {"ordinal":3,"name":"__hl_Sales","role":"highlight","baseline":{"name":"Sales","ordinal":1}}
        ]),
        "{rewritten}"
    );
    assert!(rewritten.get("outputColumns").is_none());
    assert_eq!(rewritten["metrics"]["prepareMs"], 0.0);
    let plain = run_rewrite_prepared(handle, &account_request());
    assert!(plain.get("addedOutputColumns").is_none());
    let refused = run_rewrite_prepared(
        handle,
        &json!({"orderBy":[{"alias":"missing"}],"highlightOutputs": [{"name":"Sales"}], "highlights":account_filters()}),
    );
    assert_eq!(refused["status"], "refused");
    assert!(refused.get("addedOutputColumns").is_none());
    assert!(run_release(handle));

    let select = r#"EVALUATE SELECTCOLUMNS('Trend Date', "Month", 'Trend Date'[Year Month])"#;
    let result = success(select, &json!({"orderBy":sort}), None);
    assert_eq!(
        result["addedOutputColumns"],
        json!([{"ordinal":1,"name":"__ix_sort0","role":"sortHelper"}])
    );
    let already_sorted = success(&fixture("03-round-1.dax"), &json!({"orderBy":sort}), None);
    assert!(already_sorted.get("addedOutputColumns").is_none());
}

#[test]
fn grouping_sort_additions_omit_unknown_or_ambiguous_backing_types() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('T'[Label])"#;
    let request = json!({"orderBy":[{"column":{"table":"T","column":"Label"}}]});
    let unknown = json!({"table":"T","name":"Sort"});
    let currency = json!({"table":"T","name":"Sort","dataType":"Currency"});
    for (prefix, backing) in [
        ("", vec![unknown]),
        (
            "",
            vec![json!({"table":"T","name":"Sort","dataType":"Unsupported"})],
        ),
        (
            "",
            vec![
                currency.clone(),
                json!({"table":"T","name":"Sort","dataType":"Double"}),
            ],
        ),
        ("DEFINE COLUMN 'T'[Sort] = 1 ", vec![currency]),
    ] {
        let mut columns =
            vec![json!({"table":"T","name":"Label","dataType":"String","sortByColumn":"Sort"})];
        columns.extend(backing);
        let schema = json!({
            "tables":[{"name":"T"}], "relationships":[], "measures":[],
            "columns":columns
        });
        let result = success(&format!("{prefix}{dax}"), &request, Some(&schema));
        assert_eq!(
            result["addedOutputColumns"],
            json!([{"ordinal":0,"name":"Sort","table":"T","role":"sortHelper"}])
        );
    }
}
