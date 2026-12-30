mod common;

use common::*;
use dax_core::NodeKind;
use dax_interact_core::resolve_project;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const RANKED: &str = include_str!("fixtures/countries.dax.txt");

fn refused(result: &Value, part: &str) {
    assert_eq!(result["status"], "refused", "{result}");
    assert!(result.get("dax").is_none() && result.get("highlightDax").is_none());
    assert!(
        diagnostics(result)
            .iter()
            .any(|d| d["severity"] == "error" && d["message"].as_str().unwrap().contains(part)),
        "{result}"
    );
}

#[test]
fn table_var_and_literal_selectors_bind_at_preparation_without_routing_measures() {
    let dax = r#"DEFINE VAR Cards = ROW("Panel", "a""b", "Wide", TRUE(), "Part", -1, "Pad", BLANK(), "Value", [Amount], "Other", [Qty]) EVALUATE Cards"#;
    let request = account_request();
    for selector in [
        json!({"tableVar":"cards"}),
        json!({"discriminators":{"panel":"a\"b","Wide":true,"Part":-1,"Pad":null}}),
    ] {
        let query = json!({"config":{"targets":{"kpi":[selector]}}, "targets":{"kpi":request}});
        let result = run_rewrite(dax, &query, None);
        assert_eq!(
            result["dax"],
            run_rewrite(dax, &request, None)["dax"],
            "{result}"
        );
        let text = result["dax"].as_str().unwrap();
        assert!(text.contains("VAR Cards = CALCULATETABLE(ROW("), "{text}");
    }
    for selector in [
        json!({"tableVar":"Amount"}),
        json!({"discriminators":{"Panel":"a\"b","Part":1}}),
        json!({"discriminators":{"Value":"[Amount]"}}),
        json!({"discriminators":{"Part":"-1"}}),
    ] {
        let config = json!({"targets":{"missing":[selector]}});
        assert_eq!(
            run_analyze(dax, Some(&config), None)["tier"],
            "Incompatible"
        );
        refused(
            &run_rewrite(dax, &json!({"config":config}), None),
            "missing",
        );
    }
}

#[test]
fn ownership_is_exclusive_but_shared_evaluations_only_conflict_at_rewrite() {
    let header = json!({"discriminators":{"__slot":"map","__part":0}});
    let body = json!({"tableVar":"Totals"});
    let both = json!({"discriminators":{"__slot":"map"}});
    let filter = account_request();
    let config = json!({"targets":{"title":[header],"rows":[body]}});
    let prepared = run_prepare(RANKED, Some(&config), None);
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    let together = run_rewrite_prepared(handle, &json!({"targets":{"title":filter,"rows":filter}}));
    assert_eq!(
        together["appliedStrategy"]["injectedSites"], 2,
        "{together}"
    );
    assert_eq!(together["dax"], run_rewrite(RANKED, &filter, None)["dax"]);
    let mut variant = filter.clone();
    variant["filters"][0]["column"] = json!({"table":"ACCOUNT","column":"account type"});
    let compatible =
        run_rewrite_prepared(handle, &json!({"targets":{"title":filter,"rows":variant}}));
    assert_eq!(compatible["status"], together["status"], "{compatible}");
    assert_eq!(compatible["appliedStrategy"]["injectedSites"], 2);
    variant["filters"][0]["values"] = json!(["KEY ACCOUNT"]);
    refused(
        &run_rewrite_prepared(handle, &json!({"targets":{"title":filter,"rows":variant}})),
        "conflicting",
    );
    for selectors in [json!([both]), json!([header, body])] {
        let result = run_rewrite(
            RANKED,
            &json!({"config":{"targets":{"map":selectors}}, "targets":{"map":filter}}),
            None,
        );
        assert_eq!(together["dax"], result["dax"], "{result}");
    }
    let redundant = run_rewrite_prepared(
        handle,
        &json!({"filters":account_filters(),"targets":{"rows":filter}}),
    );
    assert_eq!(redundant["dax"], together["dax"], "{redundant}");
    let conflict =
        run_rewrite_prepared(handle, &json!({"targets":{"title":filter}, "explain":true}));
    for part in ["VAR Totals", "title", "rows"] {
        refused(&conflict, part);
    }
    assert!(
        conflict["explanation"]["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["role"] == "filterTarget")
    );
    assert!(!conflict["explanation"].to_string().contains("Totals"));
    let clear = run_rewrite_prepared(handle, &json!({"targets":{"rows":{"filters":[]}}}));
    assert_eq!(clear["dax"], RANKED);
    assert!(run_release(handle));
    let overlap = json!({"targets":{"map":[both],"rows":[body]}});
    refused(
        &run_rewrite(RANKED, &json!({"config":overlap}), None),
        "same table expression",
    );
}

#[test]
fn reject_invalid_or_unhandled_targets_before_emitting_either_query() {
    let config = json!({"targets":{"map":[{"discriminators":{"__slot":"map"}}]}});
    for effect in [
        json!({"filter":[]}),
        json!({"filters":null}),
        json!({"highlights":[null]}),
        json!({"highlightOutputs":[{}]}),
        json!({"filters":[{"kind":"bad"}]}),
        json!({"filters":[{"kind":"set","column":account_type_field(),"values":["A"],"mode":"replace"}]}),
        json!({"filters":[{"kind":"set","column":account_type_field(),"values":[],"mode":"replace"}]}),
        json!({"filters":[{"kind":"set","column":account_type_field(),"values":[],"parameter":"region"}]}),
        json!({"highlights":[{"kind":"set","column":account_type_field(),"values":[],"mode":"replace"}]}),
        json!({"highlights":[{"kind":"set","column":account_type_field(),"values":[],"parameter":"region"}]}),
        json!({"highlights":account_filters(),"highlightOutputs":[]}),
    ] {
        refused(
            &run_rewrite(
                RANKED,
                &json!({"config":config, "filters":[date_filter()], "targets":{"map":effect}}),
                None,
            ),
            "map",
        );
    }
    refused(
        &run_rewrite(RANKED, &json!({"targets":{"unknown":{}}}), None),
        "unknown",
    );
    for selectors in [
        json!([]),
        json!([null]),
        json!([{"branch":0}]),
        json!([{"discriminators":{}}]),
        json!([{"discriminators":{"A":1,"a":2}}]),
        json!([{"tableVar":"Totals","discriminators":{"Tag":"a"}}]),
        json!([{"discriminators":{"Tag":{"expr":"[Name]"}}}]),
    ] {
        refused(
            &run_rewrite(
                RANKED,
                &json!({"config":{"targets":{"bad":selectors}}}),
                None,
            ),
            "bad",
        );
    }
}

#[test]
fn shared_literal_var_has_independent_downstream_consumers() {
    let dax = r#"DEFINE VAR Labels = ROW("Label", "All")
EVALUATE UNION(
    SELECTCOLUMNS(Labels, "Panel", "sales", "Label", [Label], "Value", [Net sales EUR]),
    SELECTCOLUMNS(Labels, "Panel", "invoices", "Label", [Label], "Value", [Invoiced EUR])
)"#;
    let request = json!({
        "config":{"targets":{"sales":[{"discriminators":{"Panel":"sales"}}]}},
        "targets":{"sales":account_request()}
    });
    let result = run_rewrite(dax, &request, Some(&schema_value()));
    assert_eq!(result["status"], "ok", "{result}");
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#"VAR Labels = ROW("Label", "All")"#));
    assert!(out.contains(r#"CALCULATETABLE(SELECTCOLUMNS(Labels, "Panel", "sales""#));
    assert!(
        out.contains(
            r#"[Net sales EUR]), KEEPFILTERS(TREATAS({ "Key Account" }, 'Account'[Account Type])))"#
        ),
        "{out}"
    );
    assert!(out.contains(r#"    SELECTCOLUMNS(Labels, "Panel", "invoices", "Label", [Label], "Value", [Invoiced EUR])"#));
}

#[test]
fn project_targets_require_an_exact_path_and_survive_resolution() {
    let config = json!({"targets":{"map":[{"discriminators":{"__slot":"map"}}]}});
    let resolve = |path: &str| {
        resolve_project(
            &json!({"queries":{(path):config}}).to_string(),
            &["packet.dax".into()],
            false,
            false,
        )
    };
    assert_eq!(
        parse_json(resolve("packet.dax").unwrap()[0].config.as_ref().unwrap()),
        config
    );
    assert!(resolve("*.dax").unwrap_err().contains("exact query path"));
}

#[test]
fn global_year_and_local_country_recompute_only_the_selected_panel() {
    let packet = fixture("target-routing.dax.txt");
    let (prefix, branches) = packet.split_once("UNION(\n").unwrap();
    let (branches, suffix) = branches.split_once("\n)\n").unwrap();
    let reversed = branches.rsplit(",\n").collect::<Vec<_>>().join(",\n");
    let reordered = format!("{prefix}UNION(\n{reversed}\n)\n{suffix}");
    let model = parse_json(include_str!("../examples/rayfin/adventure_works.json"));
    let global =
        json!({"kind":"set","column":{"table":"DimDate","column":"CalendarYear"},"values":[2011]});
    let config = json!({"targets":{"chart":[{"discriminators":{"Panel":"categories"}}]}});
    for dax in [&packet, &reordered] {
        for (country, title, expected) in [
            (vec!["Canada"], "Categories", vec![("B", 20), ("C", 5)]),
            (vec!["France"], "Empty", vec![]),
            (vec![], "Categories", vec![("A", 40), ("B", 20)]),
        ] {
            let local = json!({"kind":"set","column":{"table":"DimSalesTerritory","column":"SalesTerritoryCountry"},"values":country});
            let request = json!({
                "config":config, "filters":[global], "targets":{"chart":{"filters":[local]}}
            });
            let result = run_rewrite(dax, &request, Some(&model));
            assert_eq!(result["status"], "ok", "{result}");
            assert_eq!(result["dax"], run_rewrite(dax, &request, None)["dax"]);
            let out = result["dax"].as_str().unwrap_or_else(|| panic!("{result}"));
            let tree = parse_query_ok(out);
            let vars = query_var_initializers(&tree, out);
            let text = |n| tree.trimmed_span(n).text(out);
            assert!(out.ends_with(suffix.trim_end()) || out.ends_with(suffix));
            assert!(out.contains(r#"ROW("Panel", "metadata", "Part", 0, "Label", "USD""#));
            // Interpret just the emitted summary filters over independent facts.
            // The global year excludes the largest sale; Canada changes the winners.
            let selected = |node, skip| {
                let mut facts = vec![
                    (2011, "Canada", "B", 20),
                    (2011, "Canada", "C", 5),
                    (2011, "US", "A", 40),
                    (2010, "France", "D", 100),
                ];
                for arg in tree
                    .arguments(node)
                    .skip(skip)
                    .take_while(|&n| !text(n).starts_with('"'))
                {
                    let input = text(arg)
                        .strip_prefix("KEEPFILTERS(")
                        .unwrap()
                        .strip_suffix(')')
                        .unwrap();
                    match vars.get(input).map(|&n| text(n)).unwrap_or(input) {
                        "TREATAS({ 2011 }, 'DimDate'[CalendarYear])" => {
                            facts.retain(|r| r.0 == 2011)
                        }
                        r#"TREATAS({ "Canada" }, 'DimSalesTerritory'[SalesTerritoryCountry])"# => {
                            facts.retain(|r| r.1 == "Canada")
                        }
                        r#"TREATAS({ "France" }, 'DimSalesTerritory'[SalesTerritoryCountry])"# => {
                            facts.retain(|r| r.1 == "France")
                        }
                        other => panic!("Unexpected filter: {other}"),
                    }
                }
                facts
            };
            for (panel, group, caption, wanted, values) in [
                (
                    "Countries",
                    "CountryTotals",
                    "CountryTitle",
                    "Countries",
                    vec![("US", 40), ("Canada", 25)],
                ),
                (
                    "Categories",
                    "CategoryTotals",
                    "CategoryTitle",
                    title,
                    expected,
                ),
            ] {
                let header = tree
                    .descendant_nodes(tree.root().unwrap(), false)
                    .find(|&n| {
                        tree.nodes[n.index()].kind == NodeKind::CallExpression
                            && text(n).starts_with("SUMMARIZECOLUMNS(")
                            && text(n).contains(&format!("IGNORE('FactInternetSales'[{caption}])"))
                    })
                    .unwrap();
                let header_rows = selected(header, 0);
                let body_rows = selected(vars[group], 1);
                assert_eq!(header_rows, body_rows, "{out}");
                let actual_title = if header_rows.is_empty() {
                    "Empty"
                } else {
                    panel
                };
                assert_eq!(actual_title, wanted, "{out}");
                let mut totals = BTreeMap::new();
                for (_, geo, category, value) in body_rows {
                    *totals
                        .entry(if panel == "Countries" { geo } else { category })
                        .or_insert(0) += value;
                }
                let mut body: Vec<_> = totals.into_iter().collect();
                assert!(
                    text(vars[panel]).starts_with(&format!("TOPN(2, {group}, [Revenue], DESC"))
                );
                body.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
                body.truncate(2);
                let header_line = out
                    .lines()
                    .find(|line| {
                        line.contains(&format!("[{caption}]")) && line.contains("SELECTCOLUMNS")
                    })
                    .unwrap();
                assert!(header_line.contains(&format!("COALESCE(COUNTROWS({panel}), 0)")));
                assert_eq!(body, values, "{out}");
            }
        }
    }
}

#[test]
fn crossjoin_targets_whole_table_vars_and_preserves_the_other_operand() {
    let dax = r#"DEFINE VAR OrderCards = ROW("Orders", [Qty], "Average", [Avg])
VAR SalesCards = ROW("Sales", [Amount]) EVALUATE CROSSJOIN(OrderCards, SalesCards)"#;
    let config = json!({"targets":{"orders":[{"tableVar":"OrderCards"}]}});
    let result = run_rewrite(
        dax,
        &json!({"config":config,"targets":{"orders":account_request()}}),
        None,
    );
    let out = result["dax"].as_str().unwrap_or_else(|| panic!("{result}"));
    assert!(
        out.contains(r#"CALCULATETABLE(ROW("Orders", [Qty], "Average", [Avg]), KEEPFILTERS("#),
        "{out}"
    );
    assert!(
        out.contains(r#"VAR SalesCards = ROW("Sales", [Amount])"#),
        "{out}"
    );
    assert!(out.ends_with("CROSSJOIN(OrderCards, SalesCards)"));
}

#[test]
fn target_order_preserves_the_result_and_cursor() {
    let dax = r#"EVALUATE UNION(ROW("Panel","a","V",[Net sales EUR]), ROW("Panel","b","V",[Invoiced EUR])) ORDER BY [Panel]"#;
    let config = json!({"targets":{"a":[{"discriminators":{"Panel":"a"}}],"b":[{"discriminators":{"Panel":"b"}}]}});
    let selection = |value| json!({"filters":[{"kind":"set","column":account_type_field(),"values":[value,"Other"]}]});
    let first = success(
        dax,
        &json!({"config":config,"targets":{"a":selection("A"),"b":selection("B")}}),
        None,
    );
    let mut reverse = json!({"config":config,"targets":{"b":selection("B"),"a":selection("A")}});
    let again = success(dax, &reverse, None);
    assert_eq!(first["dax"], again["dax"]);
    assert_eq!(first["stateHash"], again["stateHash"]);
    reverse["startAt"] = json!({"values":["b"],"stateHash":first["stateHash"]});
    let page = success(dax, &reverse, None);
    assert!(page["dax"].as_str().unwrap().contains("START AT"), "{page}");
}

#[test]
fn target_var_follows_local_root_and_iterator_row_inputs() {
    for (dax, name, sites) in [
        (
            r#"EVALUATE CROSSJOIN(VAR Cards = ROW("Sales", [Net sales EUR]) RETURN Cards, ROW("Orders", [Invoiced EUR]))"#,
            "Cards",
            1,
        ),
        (
            r#"DEFINE VAR Packet = CROSSJOIN(ROW("A", [Net sales EUR]), ROW("B", [Invoiced EUR])) EVALUATE Packet"#,
            "Packet",
            2,
        ),
        (
            r#"DEFINE VAR Packet = CROSSJOIN(ROW("A", [Net sales EUR]), ROW("B", [Invoiced EUR])) VAR Alias = Packet EVALUATE Alias"#,
            "Packet",
            2,
        ),
        (
            r#"EVALUATE VAR keysG = VALUES('Account'[Key]) RETURN GENERATE(keysG, ROW("S", [Net sales EUR]))"#,
            "keysG",
            2,
        ),
    ] {
        let request = json!({"config":{"targets":{"chosen":[{"tableVar":name}]}},"targets":{"chosen":account_request()}});
        let result = success(dax, &request, None);
        if name != "Cards" {
            assert_eq!(result["dax"], success(dax, &account_request(), None)["dax"]);
        }
        assert_eq!(
            result["appliedStrategy"]["injectedSites"], sites,
            "{result}"
        );
    }
    let ambiguous = r#"EVALUATE CROSSJOIN(VAR Cards = ROW("Sales", [Net sales EUR]) RETURN Cards, VAR Cards = ROW("Other", [Invoiced EUR]) RETURN Cards)"#;
    let request = json!({"config":{"targets":{"chosen":[{"tableVar":"Cards"}]}},"targets":{"chosen":account_request()}});
    refused(&run_rewrite(ambiguous, &request, None), "unique table VAR");
    let scalar = ambiguous.replace(
        r#"ROW("Other", [Invoiced EUR]) RETURN Cards"#,
        r#"[Invoiced EUR] RETURN ROW("Other", Cards)"#,
    );
    let result = success(&scalar, &request, None);
    assert_eq!(result["appliedStrategy"]["injectedSites"], 1, "{result}");
}

#[test]
fn captured_tables_require_live_measure_references_and_a_placement() {
    let dax = r#"DEFINE VAR Shared = ROW("S", [Net sales EUR])
        MEASURE 'Invoices'[Account Type] = SUMX(Shared, [S])
        EVALUATE CROSSJOIN(Shared, ROW("C", SELECTEDVALUE('Account'[Account Type])))"#;
    let request = json!({"config":{"targets":{"one":[{"tableVar":"Shared"}]}},"targets":{"one":account_request()}});
    success(dax, &request, None);
    let captured = r#"DEFINE VAR Shared = ROW("S", [Net sales EUR])
        MEASURE 'Invoices'[Copy] = SUMX(Shared, [S])
        EVALUATE CROSSJOIN(VAR Cards = ROW("C", [Copy]) RETURN Cards, ROW("Other", [Invoiced EUR]))"#;
    let request = json!({"config":{"targets":{"one":[{"tableVar":"Cards"}]}},"targets":{"one":account_request()}});
    refused(
        &run_rewrite(captured, &request, Some(&schema_value())),
        "VAR Shared",
    );
    let partial = captured.replace(
        r#"VAR Shared = ROW("S", [Net sales EUR])"#,
        r#"VAR Amt = [Net sales EUR] VAR Shared = ROW("S", Amt + [Invoiced EUR])"#,
    );
    refused(
        &run_rewrite(&partial, &request, Some(&schema_value())),
        "VAR Shared",
    );
    let scalar = captured
        .replace(r#"ROW("S", [Net sales EUR])"#, "'Invoices'[Net sales EUR]")
        .replace("SUMX(Shared, [S])", "Shared");
    refused(&run_rewrite(&scalar, &request, None), "VAR Shared");
    let constant = captured
        .replace(r#"ROW("S", [Net sales EUR])"#, r#"ROW("S", 1+1)"#)
        .replace("SUMX(Shared, [S])", "SUMX(Shared, [S]) + [Net sales EUR]");
    success(&constant, &request, None);
}

#[test]
fn query_measure_consumers_cannot_be_changed_through_their_captured_table() {
    let request = json!({"config":{"targets":{"one":[{"tableVar":"Shared"}]}},"targets":{"one":account_request()}});
    for definitions in [
        r#"VAR Shared = ROW("S", [Net sales EUR]) MEASURE 'Sales'[Copy] = SUMX(Shared, [S])"#,
        r#"MEASURE 'Sales'[Copy] = [Indirect] MEASURE 'Sales'[Indirect] = SUMX(Shared, [S]) VAR Shared = ROW("S", [Net sales EUR])"#,
    ] {
        let dax = format!(r#"DEFINE {definitions} EVALUATE CROSSJOIN(Shared, ROW("C", [Copy]))"#);
        refused(&run_rewrite(&dax, &request, None), "VAR Shared");
        let both = json!({"config":{"targets":{"one":[{"tableVar":"Shared"},{"discriminators":{"Tag":"other"}}]}},"targets":{"one":account_request()}});
        let tagged = dax.replace(r#"ROW("C","#, r#"ROW("Tag","other","C","#);
        assert_eq!(
            success(&tagged, &both, None)["dax"],
            success(&tagged, &account_request(), None)["dax"]
        );
        success(&dax.replace("[Copy]))", "[Invoiced EUR]))"), &request, None);
    }
}

#[test]
fn numeric_discriminators_compare_exact_decimal_values() {
    let check = |value: &str, expected: Value| {
        let dax = format!(r#"EVALUATE ROW("Part", {value}, "Sales", [Net sales EUR])"#);
        let request = json!({"config":{"targets":{"a":[{"discriminators":{"Part":expected}}]}},"targets":{"a":account_request()}});
        run_rewrite(&dax, &request, None)
    };
    for (input, expected) in [
        ("1.0", json!(1)),
        ("10E-1", json!(1)),
        ("-0", json!(0)),
        ("+1", json!(1)),
        ("-1.25E2", json!(-125)),
    ] {
        let result = check(input, expected);
        assert_eq!(
            result["appliedStrategy"]["injectedSites"], 1,
            "{input}: {result}"
        );
    }
    refused(
        &check("9007199254740993", json!(9007199254740992_i64)),
        "no matching",
    );
    refused(&check("1 + 0", json!(1)), "no matching");
}

#[test]
fn literal_selectors_follow_forwarded_aliases_and_wrapped_cards() {
    let request = json!({"config":{"targets":{"a":[{"discriminators":{"Panel":"a"}}]}},"targets":{"a":account_request()}});
    for dax in [
        r#"EVALUATE UNION(ROW("Panel","a","V",[Net sales EUR]), SELECTCOLUMNS(ROW("Tag","a","Value",[Invoiced EUR]),"Panel",[Tag],"V",[Value]))"#,
        r#"EVALUATE CROSSJOIN(ROW("Other",[Net sales EUR]), CALCULATETABLE(ROW("Panel","a","Value",[Invoiced EUR]), TREATAS({1},'Account'[Key])))"#,
    ] {
        let result = success(dax, &request, None);
        assert_eq!(
            result["appliedStrategy"]["injectedSites"],
            if dax.contains("UNION") { 2 } else { 1 },
            "{result}"
        );
    }
}

#[test]
fn show_all_target_follows_the_row_supplier_not_the_filter_input() {
    let dax = r#"DEFINE VAR CoreRows = SUMMARIZECOLUMNS('Account'[Key], "Sales", [Net sales EUR])
    VAR AllRows = ADDMISSINGITEMS('Account'[Key], CoreRows, 'Account'[Key])
    EVALUATE UNION(SELECTCOLUMNS(AllRows, "V", [Sales]), ROW("V", [Invoiced EUR]))"#;
    let run = |name| {
        success(
            dax,
            &json!({"config":{"targets":{"chart":[{"tableVar":name}]}},"targets":{"chart":account_request()}}),
            None,
        )
    };
    assert_eq!(run("CoreRows")["dax"], run("AllRows")["dax"]);
}

#[test]
fn a_ranked_enumeration_is_required_only_for_participating_consumers() {
    let dax = r#"EVALUATE UNION(
        SELECTCOLUMNS(TOPN(1, SELECTCOLUMNS(FILTER(ALL('Account'[Key]), 'Account'[Key] > 0),
            "K", 'Account'[Key]), [K], ASC), "Panel", "keys", "X", [K]),
        ROW("Panel", "sales", "X", [Net sales EUR]))"#;
    let request = json!({"config":{"targets":{"sales":[{"discriminators":{"Panel":"sales"}}]}},
        "targets":{"sales":{"filters":[{"kind":"set","column":{"table":"Account","column":"Key"},"values":[2]}]}}});
    let result = success(dax, &request, None);
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains("FILTER(ALL('Account'[Key])") && out.contains("CALCULATETABLE(ROW("),
        "{out}"
    );
}

#[test]
fn equivalent_filters_share_sites_even_when_identifier_case_changes_sort_order() {
    let config = json!({"targets":{"title":[{"discriminators":{"__part":0}}],"rows":[{"tableVar":"Totals"}]}});
    let disjunction = |name| {
        let field = json!({"table":"Account","column":name});
        let key = json!({"table":"Account","column":"Key"});
        json!({"kind":"anyOf","columns":[field,key],"alternatives":[[
            {"kind":"blank","column":field,"operator":"isBlank"},
            {"kind":"blank","column":key,"operator":"isBlank"}
        ]]})
    };
    let rank = |order| json!({"kind":"topN","rankingFields":[account_type_field()],"count":1,"orderBy":order});
    for (left, right) in [
        (disjunction("Account Type"), disjunction("account type")),
        (rank("SUM(Sales[Price])"), rank("SUM(sales[Price])")),
    ] {
        let result = run_rewrite(
            RANKED,
            &json!({"config":config,"targets":{"title":{"filters":[left]},"rows":{"filters":[right]}}}),
            None,
        );
        assert_eq!(result["appliedStrategy"]["injectedSites"], 2, "{result}");
    }
}

#[test]
fn identical_set_and_text_expressions_choose_a_stable_placement() {
    let dax = r#"DEFINE VAR Totals = SUMMARIZECOLUMNS('Account'[Key], "Total", [Net sales EUR])
        EVALUATE UNION(SELECTCOLUMNS(Totals, "Tag", "a", "V", [Total]), SELECTCOLUMNS(Totals, "Tag", "b", "V", [Total])) ORDER BY [Tag]"#;
    let config = json!({"targets":{"a":[{"discriminators":{"Tag":"a"}}],"b":[{"discriminators":{"Tag":"b"}}]}});
    let set = account_request();
    let text = json!({"filters":[{"kind":"text","column":account_type_field(),"operator":"equals","value":"Key Account"}]});
    let a = success(
        dax,
        &json!({"config":config,"targets":{"a":set,"b":text}}),
        None,
    );
    let b = success(
        dax,
        &json!({"config":config,"targets":{"b":text,"a":set}}),
        None,
    );
    assert_eq!(a["dax"], b["dax"]);
    assert_eq!(a["stateHash"], b["stateHash"]);
}

#[test]
fn nested_card_selection_does_not_spill_into_siblings_or_other_branches() {
    let dax = r#"DEFINE VAR SalesCards = ROW("Sales", [Net sales EUR])
    VAR OtherCards = ROW("Other", [Invoiced EUR])
    EVALUATE UNION(
        SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), "Panel", "cards", "S", [Sales], "O", [Other]),
        ROW("Panel", "remaining", "S", [Net sales EUR], "O", BLANK()))"#;
    let sales = json!([{"tableVar":"SalesCards"}]);
    let cards = json!([{"discriminators":{"Panel":"cards"}}]);
    let route = |selector| {
        success(
            dax,
            &json!({"config":{"targets":{"chosen":selector}},"targets":{"chosen":account_request()}}),
            None,
        )
    };
    let nested = route(sales.clone());
    let text = nested["dax"].as_str().unwrap();
    assert!(
        text.contains("VAR SalesCards = CALCULATETABLE(ROW(")
            && text.contains("VAR OtherCards = ROW("),
        "{text}"
    );
    assert_eq!(nested["appliedStrategy"]["injectedSites"], 1);
    assert_eq!(route(cards.clone())["appliedStrategy"]["injectedSites"], 2);
    assert_eq!(
        success(dax, &account_request(), None)["appliedStrategy"]["injectedSites"],
        3
    );
    let overlap = json!({"config":{"targets":{"single":sales,"whole":cards}}});
    refused(&run_rewrite(dax, &overlap, None), "same table expression");
    let shared = dax
        .replace("DEFINE ", "DEFINE VAR Shared = [Net sales EUR] ")
        .replace("\"Sales\", [Net sales EUR]", "\"Sales\", Shared")
        .replace("\"Other\", [Invoiced EUR]", "\"Other\", Shared");
    let local =
        json!({"config":{"targets":{"single":sales}},"targets":{"single":account_request()}});
    let extra = dax
        .replace(
            "EVALUATE",
            r#"VAR Extra = SUMMARIZECOLUMNS("X", [Invoiced EUR]) EVALUATE"#,
        )
        .replace("[Other]),", r#"[Other], "Extra", MAXX(Extra, [X])),"#)
        .replace("BLANK()))", r#"BLANK(), "Extra", BLANK()))"#);
    let extra_out = success(&extra, &local, None);
    assert_eq!(
        extra_out["appliedStrategy"]["injectedSites"], 1,
        "{extra_out}"
    );
    assert!(
        extra_out["dax"]
            .as_str()
            .unwrap()
            .contains(r#"VAR Extra = SUMMARIZECOLUMNS("X", [Invoiced EUR])"#)
    );
    let ranked = format!(
        r#"{}EVALUATE TOPN(1, SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), "S", [Sales], "O", [Other]), [S], DESC)"#,
        dax.split_once("EVALUATE").unwrap().0
    );
    assert_eq!(
        success(&ranked, &local, None)["appliedStrategy"]["injectedSites"],
        1
    );
    let mut highlight = local.clone();
    highlight["targets"]["single"]["highlights"] = account_request()["filters"].clone();
    highlight["targets"]["single"]["highlightOutputs"] = json!([{"name":"S"}]);
    for mode in ["singleQuery", "dualQuery", "auto"] {
        highlight["highlightMode"] = json!(mode);
        refused(&run_rewrite(dax, &highlight, None), "top-level projection");
        refused(
            &run_rewrite(&ranked, &highlight, None),
            "top-level projection",
        );
    }
    highlight["targets"]["single"]["highlights"] = json!([]);
    assert_eq!(success(dax, &highlight, None)["dax"], text);
    highlight["config"]["targets"]["sibling"] = json!([{"discriminators":{"Panel":"remaining"}}]);
    highlight["targets"]["sibling"] =
        json!({"highlights":account_filters(),"highlightOutputs":[{"name":"S"}]});
    let mixed = success(dax, &highlight, None);
    let out = mixed["dax"].as_str().unwrap();
    assert!(out.contains("VAR SalesCards = CALCULATETABLE(ROW("));
    assert!(out.contains("VAR OtherCards = ROW("));
    assert!(out.contains(r#""__hl_S", BLANK()"#));
    assert_eq!(
        mixed["addedOutputColumns"][0]["targetIds"],
        json!(["sibling"])
    );
    let forwarded = dax.replace(
        "CROSSJOIN(SalesCards, OtherCards)",
        r#"SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), "Sales", [Sales], "Other", [Other])"#,
    );
    assert_eq!(
        success(&forwarded, &local, None)["appliedStrategy"]["injectedSites"],
        1
    );
    refused(
        &run_rewrite(&shared, &local, Some(&schema_value())),
        "VAR Shared",
    );
}

#[test]
fn projected_signed_and_boolean_labels_select_only_the_downstream_evaluation() {
    let dax = r#"DEFINE VAR Labels = ROW("Tag", "a", "N", -1, "Active", TRUE(), "Hidden", FALSE())
    EVALUATE UNION(
        SELECTCOLUMNS(Labels, "Panel", [Tag], "Part", [N], "On", [Active], "Off", [Hidden], "V", [Net sales EUR]),
        SELECTCOLUMNS(Labels, "Panel", "b", "Part", [N], "On", [Active], "Off", [Hidden], "V", [Invoiced EUR]))"#;
    let config = json!({"targets":{"selected":[{"discriminators":{"Panel":"a","Part":-1,"On":true,"Off":false}}]}});
    let result = success(
        dax,
        &json!({"config":config,"targets":{"selected":account_request()}}),
        None,
    );
    let text = result["dax"].as_str().unwrap();
    assert!(
        text.contains(r#"CALCULATETABLE(SELECTCOLUMNS(Labels, "Panel", [Tag]"#),
        "{text}"
    );
    assert_eq!(result["appliedStrategy"]["injectedSites"], 1);
}

#[test]
fn a_blank_suppressing_card_cannot_remove_an_unselected_sibling() {
    let config = json!({"targets":{"sales":[{"tableVar":"SalesCards"}],"other":[{"tableVar":"OtherCards"}]}});
    let filter = account_request();
    let partial = json!({"config":config,"targets":{"sales":filter}});
    let both = json!({"config":config,"targets":{"sales":filter,"other":filter}});
    for output in [
        "CROSSJOIN(SalesCards, OtherCards)",
        r#"UNION(SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), "S", [Sales], "O", [Other]), ROW("S", [Net sales EUR], "O", BLANK()))"#,
    ] {
        let dax = format!(
            r#"DEFINE VAR SalesCards = SUMMARIZECOLUMNS("Sales", [Net sales EUR])
            VAR OtherCards = ROW("Other", [Invoiced EUR]) EVALUATE {output}"#
        );
        refused(
            &run_rewrite(&dax, &partial, Some(&schema_value())),
            "suppress unselected CROSSJOIN",
        );
        assert_eq!(
            success(&dax, &both, None)["appliedStrategy"]["injectedSites"],
            2
        );
        let safe = dax.replace(
            r#""Sales", [Net sales EUR]"#,
            r#""Sales", IGNORE([Net sales EUR])"#,
        );
        assert_eq!(
            success(&safe, &partial, None)["appliedStrategy"]["injectedSites"],
            1
        );
        let clear = success(
            &dax,
            &json!({"config":config,"targets":{"sales":{"filters":[]}}}),
            None,
        );
        assert_eq!(clear["dax"], dax);
    }
}

#[test]
fn card_highlight_does_not_bypass_sibling_membership_checks() {
    let dax = r#"DEFINE VAR SalesCards = SUMMARIZECOLUMNS("Sales", [Net sales EUR])
        VAR OtherCards = ROW("Other", [Invoiced EUR]) EVALUATE CROSSJOIN(SalesCards, OtherCards)"#;
    let safe = dax.replace("[Net sales EUR]", "IGNORE([Net sales EUR])");
    let mut request = json!({
        "config":{"targets":{"sales":[{"tableVar":"SalesCards"}],"other":[{"tableVar":"OtherCards"}]}},
        "targets":{"sales":account_request(),"other":{"highlights":[date_filter()],"highlightOutputs":[{"name":"Other"}]}}
    });
    for mode in ["singleQuery", "dualQuery"] {
        request["highlightMode"] = json!(mode);
        refused(
            &run_rewrite(dax, &request, Some(&schema_value())),
            "suppress unselected CROSSJOIN",
        );
        let retained = success(&safe, &request, None);
        assert_eq!(retained["appliedStrategy"]["highlightMode"], mode);
    }
    request["targets"]["sales"] =
        json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Sales"}]});
    request["highlightMode"] = json!("auto");
    let paired = success(dax, &request, None);
    assert_eq!(paired["appliedStrategy"]["highlightMode"], "singleQuery");
    assert!(
        paired["dax"]
            .as_str()
            .unwrap()
            .contains("IGNORE(CALCULATE([Net sales EUR],")
    );
}

#[test]
fn a_topn_scalar_can_consume_the_same_join_as_the_table_input() {
    let dax = r#"DEFINE VAR SalesCards = ROW("Sales", [Net sales EUR])
        VAR OtherCards = ROW("Other", [Invoiced EUR])
        VAR Packet = CROSSJOIN(SalesCards, OtherCards)
        EVALUATE TOPN(IF(MAXX(Packet,[Sales])>0,1,0), Packet, [Sales], DESC)"#;
    let request = json!({"config":{"targets":{"one":[{"tableVar":"SalesCards"}]}},"targets":{"one":account_request()}});
    refused(
        &run_rewrite(dax, &request, Some(&schema_value())),
        "VAR SalesCards",
    );
    success(
        &dax.replace("IF(MAXX(Packet,[Sales])>0,1,0)", "1"),
        &request,
        None,
    );
}

#[test]
fn card_filters_preserve_independent_projection_and_ranking_inputs() {
    let config = json!({"targets":{"sales":[{"tableVar":"SalesCards"}],"other":[{"tableVar":"OtherCards"}]}});
    let filter = account_request();
    let partial = json!({"config":config,"targets":{"sales":filter}});
    let dax = r#"DEFINE VAR Shared = [Net sales EUR]
            VAR SalesCards = ROW("Sales", Shared)
            VAR OtherCards = ROW("Other", [Invoiced EUR])
            EVALUATE TOPN(Shared, CROSSJOIN(SalesCards, OtherCards), [Sales], DESC)"#;
    refused(
        &run_rewrite(dax, &partial, Some(&schema_value())),
        "VAR Shared",
    );
    let projected = r#"DEFINE VAR Shared = [Net sales EUR]
            VAR SalesCards = ROW("Sales", Shared)
            VAR OtherCards = ROW("Other", [Invoiced EUR])
            VAR Extra = SUMMARIZECOLUMNS("X", Shared)
            EVALUATE TOPN(1, SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), "S", [Sales], "O", [Other], "Extra", MAXX(Extra, [X])), [S], DESC)"#;
    refused(
        &run_rewrite(projected, &partial, Some(&schema_value())),
        "VAR Shared",
    );
}

#[test]
fn filtering_all_cards_does_not_own_a_separate_projected_evaluation() {
    let config = json!({"targets":{"sales":[{"tableVar":"SalesCards"}],"other":[{"tableVar":"OtherCards"}]}});
    let filter = account_request();
    let both = json!({"config":config,"targets":{"sales":filter,"other":filter}});
    let dax = r#"DEFINE VAR SalesCards = SUMMARIZECOLUMNS("Sales", [Net sales EUR])
            VAR OtherCards = ROW("Other", [Invoiced EUR])
            VAR Extra = SUMMARIZECOLUMNS("X", [Invoiced EUR])
            EVALUATE UNION(
                SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), "S", [Sales], "O", [Other], "Extra", MAXX(Extra, [X])),
                ROW("S", [Net sales EUR], "O", BLANK(), "Extra", BLANK()))"#;
    refused(
        &run_rewrite(dax, &both, Some(&schema_value())),
        "suppress unselected",
    );
}

#[test]
fn a_hinted_ranked_table_can_also_remove_an_unselected_card() {
    let dax = r#"DEFINE VAR KeysSeen = VALUES('Account'[Key])
        EVALUATE CROSSJOIN(ROW("Sales", [Net sales EUR]),
        -- @dax-interact: filter-target
        TOPN(1, KeysSeen, 'Account'[Key], ASC))"#;
    let scoped = json!({"config":{"targets":{"keys":[{"tableVar":"KeysSeen"}]}},"targets":{"keys":account_request()}});
    refused(
        &run_rewrite(dax, &scoped, Some(&schema_value())),
        "suppress unselected",
    );
    success(dax, &account_request(), None);
}

#[test]
fn scoped_tuple_keeps_nested_partial_resets() {
    let filter = json!({"filters":[{"kind":"set","operator":"tupleSet","columns":[{"table":"Account","column":"Key"},account_type_field()],"values":[[1,"B"]]}]});
    let scoped =
        json!({"config":{"targets":{"group":[{"tableVar":"g"}]}},"targets":{"group":filter}});
    let dax = r#"EVALUATE VAR g = FILTER(CALCULATETABLE(CALCULATETABLE(VALUES('Account'[Key]), 'Account'[Account Type] = "A"), REMOVEFILTERS('Account'[Key])), TRUE()) RETURN ADDCOLUMNS(g, "Sales", [Net sales EUR])"#;
    let mixed = r#"DEFINE VAR g = CALCULATETABLE(ADDCOLUMNS(CALCULATETABLE(VALUES('Account'[Key]), REMOVEFILTERS('Account'[Account Type])), "Sales", [Net sales EUR]), REMOVEFILTERS('Account'[Key])) EVALUATE g"#;
    for query in [dax, mixed] {
        let result = success(query, &scoped, None);
        assert_eq!(result["dax"], success(query, &filter, None)["dax"]);
        let mut dual = scoped.clone();
        dual["highlightMode"] = json!("dualQuery");
        dual["targets"]["group"]["highlights"] = json!([date_filter()]);
        dual["targets"]["group"]["highlightOutputs"] = json!([{"name":"Sales"}]);
        let highlighted = success(query, &dual, None);
        assert_eq!(highlighted["dax"], result["dax"]);
        let global = json!({"filters":filter["filters"],"highlightMode":"dualQuery",
            "highlights":[date_filter()],"highlightOutputs":[{"name":"Sales"}]});
        assert_eq!(
            highlighted["highlightDax"],
            success(query, &global, None)["highlightDax"]
        );
        let text = result["dax"].as_str().unwrap();
        if query == dax {
            assert!(
                text.contains("KEEPFILTERS(SUMMARIZE(__ix_f1, 'Account'[Account Type]))"),
                "{text}"
            );
        } else {
            assert!(
                text.contains("REMOVEFILTERS('Account'[Account Type])),"),
                "{text}"
            );
        }
    }
}
