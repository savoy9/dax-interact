mod common;

use common::*;
use dax_core::NodeKind;
use serde_json::json;
use std::collections::BTreeMap;

const GROUPED_SUMMARY: &str = concat!(
    "DEFINE\n",
    "  VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], \"V\", SUM('T'[X]))\n",
    "EVALUATE\n",
    "  GROUPBY(G, 'T'[D], \"N\", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))"
);

// Interpret only the two-stage aggregation and inner filters in these fixtures.
fn positive_key_counts(query: &str) -> Vec<(&'static str, usize)> {
    counts_on_fixture(query, false)
}

fn counts_on_fixture(query: &str, include_dropped: bool) -> Vec<(&'static str, usize)> {
    let tree = parse_query_ok(query);
    let vars = query_var_initializers(&tree, query);
    let root = tree.root().unwrap();
    let eval = tree
        .descendant_nodes(root, false)
        .find(|n| tree.nodes[n.index()].kind == NodeKind::EvaluateStatement)
        .unwrap();
    let output = tree.expression(eval).unwrap();
    assert_eq!(
        r#"GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))"#,
        tree.trimmed_span(output).text(query)
    );
    let mut summary = vars["G"];
    let wrapped = tree
        .trimmed_span(summary)
        .text(query)
        .starts_with("CALCULATETABLE(");
    if wrapped {
        let args: Vec<_> = tree.arguments(summary).collect();
        assert_eq!(2, args.len());
        assert_eq!(
            r#"'T'[Flag] = "keep""#,
            tree.trimmed_span(args[1]).text(query)
        );
        summary = args[0];
    }
    let callee = tree
        .children(summary)
        .iter()
        .find_map(|c| c.node())
        .unwrap();
    assert_eq!("SUMMARIZECOLUMNS", tree.trimmed_span(callee).text(query));
    let args: Vec<_> = tree.arguments(summary).collect();
    let boundary: Vec<&str> = [args[0], args[1], args[args.len() - 2], args[args.len() - 1]]
        .iter()
        .map(|&a| tree.trimmed_span(a).text(query))
        .collect();
    assert_eq!(vec!["'T'[D]", "'T'[K]", r#""V""#, "SUM('T'[X])"], boundary);

    let mut rows = vec![
        ("2023-12-31", "x", 3, "keep"),
        ("2024-01-01", "x", 2, "keep"),
        ("2024-01-01", "x", -1, "keep"),
        ("2024-01-01", "y", 4, "keep"),
    ];
    if include_dropped {
        rows.extend([
            ("2024-01-01", "x", -9, "drop"),
            ("2024-01-02", "z", 5, "drop"),
        ]);
    }
    if wrapped {
        rows.retain(|r| r.3 == "keep");
    }

    for &arg in &args[2..args.len() - 2] {
        let mut filter = arg;
        if tree.nodes[filter.index()].kind == NodeKind::CallExpression {
            let f_callee = tree.children(filter).iter().find_map(|c| c.node()).unwrap();
            if tree
                .trimmed_span(f_callee)
                .text(query)
                .eq_ignore_ascii_case("KEEPFILTERS")
            {
                let inner: Vec<_> = tree.arguments(filter).collect();
                assert_eq!(1, inner.len());
                filter = inner[0];
            }
        }
        if tree.nodes[filter.index()].kind == NodeKind::IdentifierName {
            filter = vars[tree.trimmed_span(filter).text(query)];
        }
        match tree.trimmed_span(filter).text(query) {
            r#"TREATAS({ "x" }, 'T'[K])"# => rows.retain(|r| r.1 == "x"),
            r#"TREATAS({ "z" }, 'T'[K])"# => rows.retain(|r| r.1 == "z"),
            r#"FILTER(ALL('T'[D]), 'T'[D] >= dt"2024-01-01")"#
            | r#"FILTER(ALL('T'[D]), NOT(ISBLANK('T'[D])) && 'T'[D] >= dt"2024-01-01T00:00:00")"# =>
            {
                rows.retain(|r| r.0 >= "2024-01-01");
            }
            other => panic!("unsupported filter in PositiveKeyCounts: {other}"),
        }
    }

    let mut sums: BTreeMap<(&'static str, &'static str), i32> = BTreeMap::new();
    for (d, k, x, _) in rows {
        *sums.entry((d, k)).or_default() += x;
    }
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for ((d, _), v) in sums {
        let entry = counts.entry(d).or_default();
        if v > 0 {
            *entry += 1;
        }
    }
    counts.into_iter().collect()
}

fn wrapped_summary() -> String {
    GROUPED_SUMMARY
        .replace("G = ", "G = CALCULATETABLE(")
        .replace("\nEVALUATE", ", 'T'[Flag] = \"keep\")\nEVALUATE")
}

#[test]
fn wrapped_group_by_intersects_before_discarding_the_finer_key() {
    let mut model = date_model();
    model["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"table":"T","name":"Flag","dataType":"String"}));
    let query = wrapped_summary();
    let counts = |q: &str| counts_on_fixture(q, true);
    assert_eq!(
        counts(GROUPED_SUMMARY),
        vec![("2023-12-31", 1), ("2024-01-01", 1), ("2024-01-02", 1)]
    );
    assert_eq!(counts(&query), vec![("2023-12-31", 1), ("2024-01-01", 2)]);
    let by_key = |k: &str| json!({"kind":"set", "column":{"table":"T","column":"K"}, "values":[k]});
    for schema in [Some(&model), None] {
        for (selection, inner, expected) in [
            (
                since_january(),
                r#"FILTER(ALL('T'[D]), 'T'[D] >= dt"2024-01-01")"#,
                vec![("2024-01-01", 2)],
            ),
            (
                by_key("x"),
                r#"TREATAS({ "x" }, 'T'[K])"#,
                vec![("2023-12-31", 1), ("2024-01-01", 1)],
            ),
            (by_key("z"), r#"TREATAS({ "z" }, 'T'[K])"#, vec![]),
        ] {
            let reference = query.replace("\"V\",", &format!("{inner}, \"V\","));
            assert_eq!(expected, counts(&reference));
            let result = run_rewrite(&query, &json!({"filters":[selection]}), schema);
            assert_eq!(result["appliedStrategy"]["injectedSites"], 1, "{result}");
            let output = result["dax"].as_str().unwrap();
            assert!(output.contains("CALCULATETABLE(SUMMARIZECOLUMNS"));
            assert_eq!(expected, counts(output));
        }
    }
}

#[test]
fn bare_group_by_allows_another_summary_reference() {
    let query = GROUPED_SUMMARY.replace("EVALUATE", "VAR other = COUNTROWS(G)\nEVALUATE");
    let result = success(
        &query,
        &json!({"filters":[since_january()]}),
        Some(&date_model()),
    );
    let output = result["dax"].as_str().unwrap();
    assert!(
        output.contains(r#"SUMMARIZECOLUMNS('T'[D], 'T'[K], KEEPFILTERS(__ix_f1), "V","#),
        "{output}"
    );
    assert_eq!(vec![("2024-01-01", 2)], positive_key_counts(output));
}

#[test]
fn wrapped_group_by_requires_one_unambiguous_summary_consumer() {
    let query = wrapped_summary();
    let sorted = format!("{query}\nORDER BY [RowsOfG]");
    let measure = "MEASURE 'T'[RowsOfG] = COUNTROWS(G)";
    for bad in [
        sorted.replace("DEFINE", &format!("DEFINE\n{measure}")),
        sorted.replace("EVALUATE", &format!("{measure}\nEVALUATE")),
        query.replace(
            "GROUPBY(G,",
            "GROUPBY(/* @dax-interact: ignore-filters */ G,",
        ),
        query.replace(
            "GROUPBY(G,",
            "GROUPBY((/* @dax-interact: filter-target */ (G)),",
        ),
        query
            .replace(
                "EVALUATE",
                "VAR H = (/* @dax-interact: ignore-filters */ G)\nEVALUATE",
            )
            .replace("GROUPBY(G,", "GROUPBY(H,"),
        query.replace("EVALUATE", "VAR other = COUNTROWS(G)\nEVALUATE"),
        query
            .replace("EVALUATE", "VAR H = G\nVAR other = COUNTROWS(G)\nEVALUATE")
            .replace("GROUPBY(G,", "GROUPBY(H,"),
        query.replace("'T'[Flag] = \"keep\"", "REMOVEFILTERS('T'[Flag])"),
        query.replace("'T'[Flag] = \"keep\"", "'U'[Flag] = \"keep\""),
        query.replace("SUM('T'[X])", "CALCULATE([Amount], 'T'[Flag] = \"drop\")"),
        query.replace("CURRENTGROUP()", "G"),
        query.replace(
            "SUMMARIZECOLUMNS",
            "\n-- @dax-interact: ignore-filters\nSUMMARIZECOLUMNS",
        ),
    ] {
        let result = run_rewrite(&bad, &json!({"filters":[since_january()]}), None);
        assert!(
            result["dax"].is_null() && result["highlightDax"].is_null(),
            "{bad}: {result}"
        );
        assert!(
            has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"),
            "{result}"
        );
    }
}

#[test]
fn group_by_filters_the_summary_before_counting_positive_keys() {
    let dm = date_model();
    for with_schema in [false, true] {
        let schema = with_schema.then_some(&dm);
        let analysis = run_analyze(GROUPED_SUMMARY, None, schema);
        assert_eq!("Canonical", analysis["tier"]);
        assert_eq!(true, analysis["capabilities"]["crossFilter"]);
        assert_eq!(false, analysis["capabilities"]["singleQueryHighlight"]);
        assert_eq!(analysis["outputColumnsComplete"], false);
        assert_eq!(
            analysis["outputColumns"][1],
            json!({"name":"N","role":"unknown","ordinal":null,"lineage":{"kind":"unknown"}})
        );

        let date = run_rewrite(
            GROUPED_SUMMARY,
            &json!({ "filters": [since_january()] }),
            schema,
        );
        let key = run_rewrite(
            GROUPED_SUMMARY,
            &json!({
                "filters": [{
                    "kind": "set",
                    "column": { "table": "T", "column": "K" },
                    "values": ["x"]
                }]
            }),
            schema,
        );
        for result in [&date, &key] {
            assert_eq!(
                if with_schema { "ok" } else { "degraded" },
                result["status"]
            );
            assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
        }

        let date_reference = concat!(
            r#"DEFINE VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], FILTER(ALL('T'[D]), 'T'[D] >= dt"2024-01-01"), "V", SUM('T'[X]))"#,
            "\n",
            r#"EVALUATE GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))"#
        );
        let key_reference = concat!(
            r#"DEFINE VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], TREATAS({ "x" }, 'T'[K]), "V", SUM('T'[X]))"#,
            "\n",
            r#"EVALUATE GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))"#
        );
        assert_eq!(
            vec![("2023-12-31", 1), ("2024-01-01", 2)],
            positive_key_counts(GROUPED_SUMMARY)
        );
        assert_eq!(vec![("2024-01-01", 2)], positive_key_counts(date_reference));
        assert_eq!(
            vec![("2023-12-31", 1), ("2024-01-01", 1)],
            positive_key_counts(key_reference)
        );
        assert_eq!(
            positive_key_counts(date_reference),
            positive_key_counts(date["dax"].as_str().unwrap())
        );
        assert_eq!(
            positive_key_counts(key_reference),
            positive_key_counts(key["dax"].as_str().unwrap())
        );
    }
}

#[test]
fn group_by_follows_variable_aliases_but_keeps_the_output_alias_in_scope() {
    let dm = date_model();
    let query = format!(
        "{}\nORDER BY [N]",
        GROUPED_SUMMARY
            .replace("EVALUATE", "VAR H = (G)\nEVALUATE")
            .replace("GROUPBY(G,", "GROUPBY(H,")
    );
    let result = success(&query, &json!({ "filters": [since_january()] }), Some(&dm));
    assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(
        r#"VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], KEEPFILTERS(__ix_f1), "V", SUM('T'[X]))"#
    ));
    assert!(out.ends_with("ORDER BY [N]"));
}

#[test]
fn explicit_group_by_target_uses_the_selected_expression() {
    let dm = date_model();
    let group = r#"GROUPBY('T', 'T'[D], "N", SUMX(CURRENTGROUP(), 'T'[X]))"#;
    for variable in [false, true] {
        let query = if variable {
            format!("DEFINE\n-- @dax-interact: filter-target\nVAR G = {group}\nEVALUATE G")
        } else {
            format!("EVALUATE\n-- @dax-interact: filter-target\n{group}")
        };
        let result = success(&query, &json!({ "filters": [since_january()] }), Some(&dm));
        assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("CALCULATETABLE({group}, KEEPFILTERS(__ix_f1))"))
        );
    }
}

#[test]
fn explicit_group_by_target_does_not_retarget_the_summary_variable() {
    let dm = date_model();
    let query = GROUPED_SUMMARY.replace(
        "  GROUPBY(",
        "  -- @dax-interact: filter-target\n  GROUPBY(",
    );
    let result = success(&query, &json!({ "filters": [since_january()] }), Some(&dm));
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#"VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], "V", SUM('T'[X]))"#));
    assert!(out.contains(
        r#"CALCULATETABLE(GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0))), KEEPFILTERS(__ix_f1))"#
    ));
}

#[test]
fn explicit_group_by_target_falls_back_from_paired_highlights() {
    let dm = date_model();
    let group = r#"GROUPBY('T', 'T'[D], "N", SUMX(CURRENTGROUP(), 'T'[X]))"#;
    for variable in [false, true] {
        let query = if variable {
            format!("DEFINE\n-- @dax-interact: filter-target\nVAR G = {group}\nEVALUATE G")
        } else {
            format!("EVALUATE\n-- @dax-interact: filter-target\n{group}")
        };
        assert_eq!(
            false,
            run_analyze(&query, None, Some(&dm))["capabilities"]["singleQueryHighlight"]
        );

        let request =
            json!({ "highlightOutputs": [{"name":"N"}], "highlights": [since_january()] });
        let automatic = success(&query, &request, Some(&dm));
        assert_eq!("dualQuery", automatic["appliedStrategy"]["highlightMode"]);
        assert!(has_diag(&automatic, "DAXR3012_HIGHLIGHT_FALLBACK"));
        assert_eq!(query, automatic["dax"].as_str().unwrap());
        let hl = automatic["highlightDax"].as_str().unwrap();
        assert!(hl.contains(&format!("CALCULATETABLE({group}, KEEPFILTERS(__ix_hl1))")));
        assert!(!hl.contains("__hl_N"));

        let cached = success(
            &query,
            &json!({ "highlightOutputs": [{"name":"N"}], "highlights": [since_january()], "baselineCached": true }),
            Some(&dm),
        );
        assert_eq!("highlightOnly", cached["appliedStrategy"]["highlightMode"]);
        assert!(
            cached["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("CALCULATETABLE({group}, KEEPFILTERS(__ix_hl1))"))
        );

        let paired = run_rewrite(
            &query,
            &json!({ "highlightOutputs": [{"name":"N"}], "highlights": [since_january()], "highlightMode": "singleQuery" }),
            Some(&dm),
        );
        assert_eq!("refused", paired["status"]);
        assert!(paired["dax"].is_null());
        assert!(has_diag(
            &paired,
            "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
        ));
    }
}

#[test]
fn group_by_refuses_ambiguous_inputs() {
    for (before, after) in [
        (
            "VAR G =",
            "VAR G = UNION(SUMMARIZECOLUMNS('T'[D]), SUMMARIZECOLUMNS('T'[K])) VAR unused =",
        ),
        (
            "VAR G",
            "VAR unused = SUM('T'[X])\n-- @dax-interact: ignore-filters\nVAR G",
        ),
        ("GROUPBY(G,", "GROUPBY(Missing,"),
        ("GROUPBY(G,", "GROUPBY('T',"),
        ("GROUPBY(G, 'T'[D]", "GROUPBY(G, 'T'[X]"),
        ("CURRENTGROUP()", "G"),
        ("[V] >", "[Missing] >"),
        ("[V] >", "'T'[X] >"),
        ("[V] >", "IF(ISEMPTY('T'), 0, [V]) >"),
    ] {
        let query = GROUPED_SUMMARY.replace(before, after);
        assert_eq!(
            "Incompatible",
            run_analyze(&query, None, None)["tier"],
            "{before} -> {after}"
        );
        let result = run_rewrite(&query, &json!({ "filters": [since_january()] }), None);
        assert_eq!("refused", result["status"]);
        assert!(result["dax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
}
