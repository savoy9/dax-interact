mod common;

use common::*;
use dax_core::NodeKind;
use serde_json::json;
use std::collections::BTreeMap;

const PACKET: &str = include_str!("fixtures/countries.dax.txt");

// Interpret only the two summary inputs in this synthetic packet. Compare with
// independently selected rows, including a country outside the original TOPN.
#[test]
fn header_and_ranked_body_intersect_the_same_selection() {
    let facts = [
        ("Nov", "A", 10),
        ("Nov", "A", 8),
        ("Nov", "B", 15),
        ("Nov", "C", 9),
        ("Dec", "C", 90),
    ];
    let country = json!({"table":"Geo","column":"Country"});
    let month = json!({"table":"Dates","column":"Month"});
    for (field, value, expected_header, expected_body) in [
        (
            month.clone(),
            "Nov",
            ("Countries", 2),
            vec![("A", 18), ("B", 15)],
        ),
        (country.clone(), "C", ("Countries", 1), vec![("C", 9)]),
        (country, "X", ("Empty", 0), vec![]),
        (month, "Dec", ("Empty", 0), vec![]),
    ] {
        let selection = json!({"kind":"set", "column":field, "values":[value]});
        let result = run_rewrite(PACKET, &json!({"filters":[selection]}), None);
        assert_eq!("degraded", result["status"], "{result}");
        assert_eq!(2, result["appliedStrategy"]["injectedSites"]);
        let out = result["dax"].as_str().unwrap();
        let tree = parse_query_ok(out);
        let vars = query_var_initializers(&tree, out);
        let text = |n| tree.trimmed_span(n).text(out);
        assert_eq!(
            text(vars["PeriodRows"]),
            r#"TREATAS({"Nov"}, 'Dates'[Month])"#
        );
        assert_eq!(
            text(vars["Ranked"]),
            "TOPN(2, Totals, [Revenue], 0, 'Geo'[Country], 1)"
        );
        let summaries: Vec<_> = tree
            .descendant_nodes(tree.root().unwrap(), false)
            .filter(|&n| {
                tree.nodes[n.index()].kind == NodeKind::CallExpression
                    && text(n).starts_with("SUMMARIZECOLUMNS(")
            })
            .collect();
        assert_eq!(summaries.len(), 2);
        let selected = |summary, skip| {
            let mut rows = facts.to_vec();
            for arg in tree
                .arguments(summary)
                .skip(skip)
                .take_while(|&n| !text(n).starts_with('"'))
            {
                let name = text(arg)
                    .strip_prefix("KEEPFILTERS(")
                    .and_then(|v| v.strip_suffix(')'))
                    .unwrap_or(text(arg));
                match text(vars[name]) {
                    r#"TREATAS({"Nov"}, 'Dates'[Month])"#
                    | r#"TREATAS({ "Nov" }, 'Dates'[Month])"# => rows.retain(|r| r.0 == "Nov"),
                    r#"TREATAS({ "Dec" }, 'Dates'[Month])"# => rows.retain(|r| r.0 == "Dec"),
                    r#"TREATAS({ "C" }, 'Geo'[Country])"# => rows.retain(|r| r.1 == "C"),
                    r#"TREATAS({ "X" }, 'Geo'[Country])"# => rows.retain(|r| r.1 == "X"),
                    other => panic!("unexpected filter {other}"),
                }
            }
            rows
        };
        let header = *summaries.iter().find(|&&n| n != vars["Totals"]).unwrap();
        assert!(text(header).ends_with(r#""Caption", IGNORE('Sales'[Caption]))"#));
        let title = if selected(header, 0).is_empty() {
            "Empty"
        } else {
            "Countries"
        };
        let mut totals = BTreeMap::new();
        for (_, name, amount) in selected(vars["Totals"], 1) {
            *totals.entry(name).or_insert(0) += amount;
        }
        let mut body: Vec<_> = totals.into_iter().collect();
        let before_rank = body.len();
        body.sort_by_key(|&(_, amount)| std::cmp::Reverse(amount));
        body.truncate(2);
        assert_eq!(body, expected_body);
        let count = tree
            .descendant_nodes(tree.root().unwrap(), false)
            .find(|&n| {
                tree.nodes[n.index()].kind == NodeKind::CallExpression
                    && text(n).starts_with("COUNTROWS(")
            })
            .unwrap();
        let counted = text(tree.arguments(count).next().unwrap());
        let count = match counted {
            "Ranked" => body.len(),
            "Totals" => before_rank,
            other => panic!("unexpected count source {other}"),
        };
        assert_eq!((title, count), expected_header);
        if field["table"] == "Dates" {
            assert_eq!(out.matches("KEEPFILTERS(PeriodRows)").count(), 2);
        }
    }
}

#[test]
fn matching_slot_does_not_authorize_an_unknown_or_conflicting_consumer() {
    for (from, to) in [
        ("COUNTROWS(Ranked)", "COUNTROWS(Totals)"),
        (
            "COUNTROWS(Ranked)",
            "COUNTROWS(FILTER(Ranked, [Revenue] > 0))",
        ),
        ("COALESCE(COUNTROWS(Ranked), 0)", "COUNTROWS(Ranked) + 1"),
        ("EVALUATE", "VAR Other = COUNTROWS(Ranked)\nEVALUATE"),
        ("EVALUATE", "VAR Other = COUNTROWS(Totals)\nEVALUATE"),
        (
            "SUMMARIZECOLUMNS(PeriodRows,",
            "SUMMARIZECOLUMNS(TREATAS({\"Dec\"}, 'Dates'[Month]),",
        ),
        ("\"Title\", [Caption]", "\"Title\", [Amount]"),
        (
            "IGNORE('Sales'[Caption])",
            "IGNORE(CALCULATE([Caption], REMOVEFILTERS('Geo')))",
        ),
        ("\"Value\", [Revenue]", "\"Value\", [Amount]"),
        ("[Revenue], 0", "[Amount], 0"),
        ("\"map\", \"__part\", 1", "\"other\", \"__part\", 1"),
        ("\"Name\", BLANK()", "\"Other\", BLANK()"),
        ("ORDER BY [__slot]", "ORDER BY COUNTROWS(Ranked)"),
        ("UNION(", "CROSSJOIN("),
    ] {
        let query = PACKET.replace(from, to);
        assert_ne!(query, PACKET);
        let request = json!({"filters":[{"kind":"set", "column":{"table":"Geo","column":"Country"}, "values":["C"]}]});
        let result = run_rewrite(&query, &request, None);
        assert_eq!("refused", result["status"], "{query}: {result}");
        assert!(
            has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"),
            "{query}: {result}"
        );
        assert!(result["dax"].is_null() && result["highlightDax"].is_null());
    }
}
