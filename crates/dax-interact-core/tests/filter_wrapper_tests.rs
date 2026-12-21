mod common;

use chrono::NaiveDate;
use common::*;
use dax_core::{NodeId, NodeKind, ParseArena};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

const RESULT_FILTER: &str = r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([V]))"#;
const PROJECTED_FILTER: &str =
    r#"EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[D])"#;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn call_name(tree: &ParseArena, dax: &str, id: NodeId) -> String {
    tree.children(id)
        .iter()
        .find_map(|c| c.node())
        .map(|n| tree.trimmed_span(n).text(dax).to_ascii_uppercase())
        .unwrap_or_default()
}

fn call_args(tree: &ParseArena, id: NodeId) -> Vec<NodeId> {
    tree.arguments(id).collect()
}

fn evaluate_expr(tree: &ParseArena) -> NodeId {
    let root = tree.root().unwrap();
    let eval = tree
        .descendant_nodes(root, false)
        .find(|n| tree.nodes[n.index()].kind == NodeKind::EvaluateStatement)
        .expect("EVALUATE statement");
    tree.expression(eval).unwrap()
}

// Evaluate the limited aggregate-wrapper forms used in these tests, not arbitrary DAX.
fn aggregate_rows(query: &str) -> Vec<(NaiveDate, i32)> {
    let tree = parse_query_ok(query);
    let vars = query_var_initializers(&tree, query);
    let rows: [(NaiveDate, &str, Option<i32>); 8] = [
        (d(2023, 12, 31), "x", Some(11)),
        (d(2024, 1, 1), "x", Some(2)),
        (d(2024, 1, 1), "x", Some(3)),
        (d(2024, 1, 1), "y", Some(9)),
        (d(2024, 1, 2), "x", None),
        (d(2024, 1, 2), "y", Some(7)),
        (d(2024, 1, 3), "x", Some(0)),
        (d(2024, 1, 3), "y", Some(5)),
    ];

    fn matches(
        tree: &ParseArena,
        query: &str,
        vars: &HashMap<String, NodeId>,
        filter: NodeId,
        row: (NaiveDate, &str, Option<i32>),
    ) -> bool {
        if tree.nodes[filter.index()].kind == NodeKind::IdentifierName {
            let name = tree.trimmed_span(filter).text(query);
            return matches(tree, query, vars, vars[name], row);
        }
        if tree.nodes[filter.index()].kind == NodeKind::CallExpression
            && call_name(tree, query, filter) == "KEEPFILTERS"
        {
            let args = call_args(tree, filter);
            assert_eq!(1, args.len());
            return matches(tree, query, vars, args[0], row);
        }
        let text = tree.trimmed_span(filter).text(query);
        if text == r#"TREATAS({ "x" }, 'T'[K])"# || text == r#"'T'[K]="x""# {
            return row.1 == "x";
        }
        if text == r#"'T'[D] >= dt"2024-01-01""# {
            return row.0 >= d(2024, 1, 1);
        }
        panic!("unsupported filter in AggregateRows: {text}");
    }

    let outer = evaluate_expr(&tree);
    assert_eq!("FILTER", call_name(&tree, query, outer));
    let outer_args = call_args(&tree, outer);
    assert_eq!(
        "NOT ISBLANK([V])",
        tree.trimmed_span(outer_args[1]).text(query)
    );
    let calc = outer_args[0];
    assert_eq!("CALCULATETABLE", call_name(&tree, query, calc));
    let calc_args = call_args(&tree, calc);
    let summary = calc_args[0];
    assert_eq!("SUMMARIZECOLUMNS", call_name(&tree, query, summary));
    let summary_args = call_args(&tree, summary);
    assert_eq!("'T'[D]", tree.trimmed_span(summary_args[0]).text(query));
    assert_eq!(
        r#""V""#,
        tree.trimmed_span(summary_args[summary_args.len() - 2])
            .text(query)
    );
    assert_eq!(
        "SUM('T'[X])",
        tree.trimmed_span(summary_args[summary_args.len() - 1])
            .text(query)
    );

    let mut filters = Vec::new();
    filters.extend_from_slice(&calc_args[1..]);
    filters.extend_from_slice(&summary_args[1..summary_args.len() - 2]);

    let mut grouped: BTreeMap<NaiveDate, Vec<i32>> = BTreeMap::new();
    for row in rows {
        let Some(x) = row.2 else { continue };
        if filters
            .iter()
            .all(|&f| matches(&tree, query, &vars, f, row))
        {
            grouped.entry(row.0).or_default().push(x);
        }
    }
    grouped
        .into_iter()
        .filter(|(_, vals)| !vals.is_empty())
        .map(|(date, vals)| (date, vals.into_iter().sum()))
        .collect()
}

// Evaluate just the date sets in these fixtures. One nonblank row per date, K="y" on Jan 2.
fn date_keys(query: &str) -> Vec<NaiveDate> {
    let tree = parse_query_ok(query);
    let vars = query_var_initializers(&tree, query);
    let today = d(2024, 1, 3);
    let all: Vec<NaiveDate> = (-3..=1_i64)
        .map(|delta| today + chrono::Duration::days(delta))
        .collect();

    fn bound(tree: &ParseArena, query: &str, id: NodeId) -> NaiveDate {
        let text = tree.trimmed_span(id).text(query);
        let stripped = text
            .strip_prefix("dt\"")
            .or_else(|| text.strip_prefix("DT\""))
            .unwrap_or(text)
            .trim_end_matches('"');
        NaiveDate::parse_from_str(&stripped[..10], "%Y-%m-%d")
            .unwrap_or_else(|e| panic!("invalid date literal {text}: {e}"))
    }

    fn matches(
        tree: &ParseArena,
        query: &str,
        pred: NodeId,
        date: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        if tree.nodes[pred.index()].kind == NodeKind::BinaryExpression {
            let mut nodes = tree.children(pred).iter().filter_map(|c| c.node());
            let left = nodes.next().unwrap();
            let right = nodes.next().unwrap();
            let op = tree
                .children(pred)
                .iter()
                .find_map(|c| c.token())
                .map(|t| tree.tokens[t.index()].span.text(query))
                .unwrap_or("");
            if op == "&&" {
                return matches(tree, query, left, date, today)
                    && matches(tree, query, right, date, today);
            }
            if tree.trimmed_span(left).text(query) == "'T'[D]" {
                let r_text = tree.trimmed_span(right).text(query);
                return match op {
                    "<=" if r_text == "TODAY()" => date <= today,
                    "<=" => date <= bound(tree, query, right),
                    ">=" => date >= bound(tree, query, right),
                    ">" => date > bound(tree, query, right),
                    _ => panic!("unsupported op {op}"),
                };
            }
        }
        match tree.trimmed_span(pred).text(query) {
            r#"'T'[K]="x""# => date.format("%d").to_string() != "02",
            "NOT ISBLANK([V])" | "NOT(ISBLANK('T'[D]))" => true,
            other => panic!("unsupported predicate in DateKeys: {other}"),
        }
    }

    fn keys(
        tree: &ParseArena,
        query: &str,
        vars: &HashMap<String, NodeId>,
        expr: NodeId,
        context: &[NaiveDate],
        all: &[NaiveDate],
        today: NaiveDate,
    ) -> Vec<NaiveDate> {
        if tree.nodes[expr.index()].kind == NodeKind::IdentifierName {
            let name = tree.trimmed_span(expr).text(query);
            return keys(tree, query, vars, vars[name], all, all, today);
        }
        let name = call_name(tree, query, expr);
        let args = call_args(tree, expr);
        let apply = |dates: Vec<NaiveDate>, filter: NodeId| -> Vec<NaiveDate> {
            if tree.nodes[filter.index()].kind == NodeKind::BinaryExpression {
                dates
                    .into_iter()
                    .filter(|&dt| matches(tree, query, filter, dt, today))
                    .collect()
            } else {
                let other = keys(tree, query, vars, filter, context, all, today);
                dates.into_iter().filter(|dt| other.contains(dt)).collect()
            }
        };
        match name.as_str() {
            "ALL" if args.len() == 1 && tree.trimmed_span(args[0]).text(query) == "'T'[D]" => {
                all.to_vec()
            }
            "FILTER" => keys(tree, query, vars, args[0], context, all, today)
                .into_iter()
                .filter(|&dt| matches(tree, query, args[1], dt, today))
                .collect(),
            "INTERSECT" => {
                let left = keys(tree, query, vars, args[0], context, all, today);
                let right = keys(tree, query, vars, args[1], context, all, today);
                left.into_iter().filter(|dt| right.contains(dt)).collect()
            }
            "KEEPFILTERS" | "SELECTCOLUMNS" => {
                keys(tree, query, vars, args[0], context, all, today)
            }
            "SUMMARIZECOLUMNS" => args[1..]
                .iter()
                .take_while(|&&a| tree.nodes[a.index()].kind != NodeKind::LiteralExpression)
                .fold(context.to_vec(), |acc, &f| apply(acc, f)),
            "CALCULATETABLE" => {
                let ctx = args[1..]
                    .iter()
                    .fold(context.to_vec(), |acc, &f| apply(acc, f));
                keys(tree, query, vars, args[0], &ctx, all, today)
            }
            _ => panic!(
                "unsupported call in DateKeys: {}",
                tree.trimmed_span(expr).text(query)
            ),
        }
    }

    keys(&tree, query, &vars, evaluate_expr(&tree), &all, &all, today)
}

#[test]
fn filter_wrapper_intersects_dates_before_aggregation_or_projection() {
    let dm = date_model();
    for (query, with_schema) in [
        (RESULT_FILTER, false),
        (RESULT_FILTER, true),
        (PROJECTED_FILTER, false),
        (PROJECTED_FILTER, true),
    ] {
        let schema = with_schema.then_some(&dm);
        let analysis = run_analyze(query, None, schema);
        assert_eq!("Canonical", analysis["tier"]);
        assert_eq!(true, analysis["capabilities"]["crossFilter"]);

        let result = run_rewrite(query, &json!({ "filters": [since_january()] }), schema);
        assert_eq!(
            if with_schema { "ok" } else { "degraded" },
            result["status"]
        );
        let out = result["dax"].as_str().expect("dax");
        let reference = if query == RESULT_FILTER {
            r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x", 'T'[D] >= dt"2024-01-01"), NOT ISBLANK([V]))"#
        } else {
            r#"EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY() && 'T'[D] >= dt"2024-01-01"), "Day", 'T'[D])"#
        };
        let keys = date_keys(out);
        assert_eq!(date_keys(reference), keys);
        assert!(keys.len() < date_keys(query).len());
        assert!(keys.contains(&d(2024, 1, 1)));
        assert!(!keys.contains(&d(2023, 12, 31)));
    }
}

#[test]
fn filter_wrapper_keeps_authored_upper_bound_and_exclusive_interaction() {
    let dm = date_model();
    for base in [RESULT_FILTER, PROJECTED_FILTER] {
        let query = base.replace(r#"'T'[K]="x""#, r#"'T'[K]="x", 'T'[D] <= TODAY()"#);
        let mut excl = since_january();
        excl["includeLower"] = json!(false);
        let result = success(&query, &json!({ "filters": [excl] }), Some(&dm));
        let expected = if base == PROJECTED_FILTER {
            vec![d(2024, 1, 2), d(2024, 1, 3)]
        } else {
            vec![d(2024, 1, 3)]
        };
        assert_eq!(expected, date_keys(result["dax"].as_str().unwrap()));
    }
}

#[test]
fn projected_filter_intersects_both_bounds_at_one_site() {
    let dm = date_model();
    let until = json!({
        "kind": "range",
        "column": { "table": "T", "column": "D", "dataType": "Date" },
        "upper": "2024-01-02"
    });
    let result = success(
        PROJECTED_FILTER,
        &json!({ "filters": [since_january(), until] }),
        Some(&dm),
    );
    assert_eq!(1, result["appliedStrategy"]["injectedSites"]);
    assert_eq!(
        vec![d(2024, 1, 1), d(2024, 1, 2)],
        date_keys(result["dax"].as_str().unwrap())
    );
}

#[test]
fn result_filter_aggregates_filtered_rows_before_removing_blanks() {
    let dm = date_model();
    let query = r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[D] >= dt"2024-01-01"), NOT ISBLANK([V]))"#;
    let reference = r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[D] >= dt"2024-01-01", 'T'[K]="x"), NOT ISBLANK([V]))"#;
    let interaction = json!({
        "kind": "set",
        "column": { "table": "T", "column": "K" },
        "values": ["x"]
    });
    for with_schema in [false, true] {
        let schema = with_schema.then_some(&dm);
        let result = run_rewrite(query, &json!({ "filters": [interaction] }), schema);
        assert_eq!(
            if with_schema { "ok" } else { "degraded" },
            result["status"]
        );
        let out = result["dax"].as_str().expect("dax");
        let expected = vec![(d(2024, 1, 1), 5), (d(2024, 1, 3), 0)];
        assert_eq!(
            vec![(d(2024, 1, 1), 14), (d(2024, 1, 2), 7), (d(2024, 1, 3), 5)],
            aggregate_rows(query)
        );
        assert_eq!(expected, aggregate_rows(reference));
        assert_eq!(expected, aggregate_rows(out));
    }
}

#[test]
fn ambiguous_filter_wrappers_are_refused() {
    for query in [
        r#"EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D], 'T'[K]), 'T'[D] <= TODAY()), "Day", 'T'[D])"#,
        r#"EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= MAX('T'[D])), "Day", 'T'[D])"#,
        r#"EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[K])"#,
        r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([Other]))"#,
        r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "D", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([D]))"#,
        r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), REMOVEFILTERS('T'[K])), NOT ISBLANK([V]))"#,
        r#"EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[D] <= MAX('T'[D])), NOT ISBLANK([V]))"#,
    ] {
        assert_eq!(
            "Incompatible",
            run_analyze(query, None, None)["tier"],
            "{query}"
        );
        let result = run_rewrite(query, &json!({ "filters": [since_january()] }), None);
        assert!(result["dax"].is_null(), "{query}");
        assert!(
            has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"),
            "{query}"
        );
    }
}

#[test]
fn result_filter_with_measure_alias_is_refused() {
    let mut schema = date_model();
    schema["measures"] = json!([{ "table": "T", "name": "V" }]);
    assert_eq!(
        "Incompatible",
        run_analyze(RESULT_FILTER, None, Some(&schema))["tier"]
    );
    let result = run_rewrite(
        RESULT_FILTER,
        &json!({ "filters": [since_january()] }),
        Some(&schema),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn projected_filter_cannot_intersect_another_column_from_the_same_table() {
    let dm = date_model();
    let result = run_rewrite(
        PROJECTED_FILTER,
        &json!({
            "filters": [{
                "kind": "set",
                "column": { "table": "T", "column": "K" },
                "values": ["x"]
            }]
        }),
        Some(&dm),
    );
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
}

#[test]
fn unused_scalar_cannot_take_the_place_of_the_projected_filter_target() {
    let mut schema = date_model();
    schema["tables"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "name": "U" }));
    schema["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "table": "U", "name": "K", "dataType": "String" }));

    let query = format!("DEFINE VAR unused = SUM('T'[X])\n{PROJECTED_FILTER}");
    let disconnected = json!({
        "kind": "set",
        "column": { "table": "U", "column": "K" },
        "values": ["x"]
    });
    let result = run_rewrite(&query, &json!({ "filters": [disconnected] }), Some(&schema));
    assert!(result["dax"].is_null());
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));

    let matching = success(
        &query,
        &json!({ "filters": [since_january()] }),
        Some(&schema),
    );
    let expected: Vec<_> = date_keys(PROJECTED_FILTER)
        .into_iter()
        .filter(|&dt| dt >= d(2024, 1, 1))
        .collect();
    assert_eq!(expected, date_keys(matching["dax"].as_str().unwrap()));
}
