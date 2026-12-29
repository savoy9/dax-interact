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
    for selectors in [json!([both]), json!([header, body])] {
        let result = run_rewrite(
            RANKED,
            &json!({"config":{"targets":{"map":selectors}}, "targets":{"map":filter}}),
            None,
        );
        assert_eq!(together["dax"], result["dax"], "{result}");
    }
    let conflict = run_rewrite_prepared(handle, &json!({"targets":{"title":filter}}));
    for part in ["VAR Totals", "title", "rows"] {
        refused(&conflict, part);
    }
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
        json!({"filters":[{"kind":"set","column":account_type_field(),"values":["A"],"mode":"replace"}]}),
        json!({"highlights":account_filters(),"highlightOutputs":[{"name":"Value"}]}),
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
    let global = json!({"kind":"set","column":{"table":"Dates","column":"Year"},"values":[2025]});
    let config = json!({"targets":{"chart":[{"discriminators":{"Panel":"categories"}}]}});
    for dax in [&packet, &reordered] {
        for (country, title, expected) in [
            (vec!["Canada"], "Categories", vec![("B", 20), ("C", 5)]),
            (vec!["France"], "Empty", vec![]),
            (vec![], "Categories", vec![("A", 40), ("B", 20)]),
        ] {
            let local =
                json!({"kind":"set","column":{"table":"Geo","column":"Country"},"values":country});
            let result = run_rewrite(
                dax,
                &json!({
                    "config":config, "filters":[global], "targets":{"chart":{"filters":[local]}}
                }),
                None,
            );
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
                    (2025, "Canada", "B", 20),
                    (2025, "Canada", "C", 5),
                    (2025, "US", "A", 40),
                    (2024, "France", "D", 100),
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
                        "TREATAS({ 2025 }, 'Dates'[Year])" => facts.retain(|r| r.0 == 2025),
                        r#"TREATAS({ "Canada" }, 'Geo'[Country])"# => {
                            facts.retain(|r| r.1 == "Canada")
                        }
                        r#"TREATAS({ "France" }, 'Geo'[Country])"# => {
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
                            && text(n).contains(&format!("IGNORE('Sales'[{caption}])"))
                    })
                    .unwrap();
                let actual_title = if selected(header, 0).is_empty() {
                    "Empty"
                } else {
                    panel
                };
                assert_eq!(actual_title, wanted, "{out}");
                let mut totals = BTreeMap::new();
                for (_, geo, category, value) in selected(vars[group], 1) {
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
                assert!(out.contains(&format!("COUNTROWS({panel})")));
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
