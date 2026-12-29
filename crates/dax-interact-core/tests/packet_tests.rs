mod common;

use common::*;
use dax_core::NodeKind;
use serde_json::json;
use std::collections::BTreeMap;

const PACKET: &str = include_str!("fixtures/countries.dax.txt");
const FUSED: &str = include_str!("fixtures/fused.dax.txt");

#[test]
fn global_filters_reach_both_titles_and_cores_without_changing_projections() {
    let mut schema = parse_json(include_str!("../examples/rayfin/adventure_works.json"));
    schema["columns"].as_array_mut().unwrap().push(json!({
        "table":"DimProduct","name":"Color","dataType":"String"
    }));
    let country = json!({"kind":"set","column":{"table":"DimSalesTerritory","column":"SalesTerritoryCountry"},"values":["Canada"]});
    let disjoint =
        json!({"kind":"set","column":{"table":"DimDate","column":"CalendarYear"},"values":[2010]});
    for model in [Some(&schema), None] {
        let plan = run_prepare(FUSED, None, model);
        assert_eq!(plan["analysis"]["tier"], "Canonical", "{plan}");
        let handle = plan["handle"].as_i64().unwrap() as i32;
        for (filter, declaration, period) in [
            (
                &country,
                r#"TREATAS({ "Canada" }, 'DimSalesTerritory'[SalesTerritoryCountry])"#,
                "PeriodRows",
            ),
            (
                &disjoint,
                "TREATAS({ 2010 }, 'DimDate'[CalendarYear])",
                "KEEPFILTERS(PeriodRows)",
            ),
        ] {
            let result = run_rewrite_prepared(handle, &json!({"filters":[filter]}));
            let expected = FUSED
                .replace("DEFINE", &format!("DEFINE\nVAR __ix_f1 = {declaration}\n"))
                .replace("PeriodRows, ", &format!("{period}, KEEPFILTERS(__ix_f1), "));
            assert_eq!(result["appliedStrategy"]["injectedSites"], 4, "{result}");
            assert_eq!(result["dax"], expected);
            parse_query_ok(&expected);
        }
        assert_eq!(
            run_rewrite_prepared(handle, &json!({"filters":[]}))["dax"],
            FUSED
        );
        let highlight = run_rewrite_prepared(
            handle,
            &json!({"highlights":[country], "highlightOutputs":[{"name":"Amount"}]}),
        );
        assert_eq!(highlight["status"], "refused");
        assert!(highlight["dax"].is_null() && highlight["highlightDax"].is_null());
        assert!(run_release(handle));
    }
}

#[test]
fn shared_evaluations_are_filtered_once_and_unresolved_consumers_are_located() {
    let dax = r#"DEFINE VAR Totals = SUMMARIZECOLUMNS('Geo'[Country], "Sales", [Amount])
    EVALUATE UNION(
        SELECTCOLUMNS(Totals, "Type", "first", "Value", [Sales]),
        SELECTCOLUMNS(Totals, "Type", "second", "Value", [Sales])
    )"#;
    let result = run_rewrite(dax, &account_request(), None);
    assert_eq!(result["appliedStrategy"]["injectedSites"], 1, "{result}");
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains("SUMMARIZECOLUMNS('Geo'[Country], KEEPFILTERS("),
        "{out}"
    );
    assert_eq!(out.split("EVALUATE").last(), dax.split("EVALUATE").last());

    let ambiguous = dax.replace("EVALUATE", "VAR Extra = COUNTROWS(Totals)\nEVALUATE");
    let refused = run_rewrite(&ambiguous, &account_request(), None);
    assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    assert!(
        refused["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET"
                && d["span"]["line"] == 2
                && d["message"].as_str().unwrap().contains("Totals")
                && d["fixHint"].as_str().unwrap().contains("filterSlot")),
        "{refused}"
    );
}

#[test]
fn context_reading_summary_is_not_skipped_when_another_branch_has_a_measure() {
    let dax = r#"EVALUATE UNION(
        SUMMARIZECOLUMNS("Display", SELECTEDVALUE('Account'[Account Type])),
        ROW("Display", [Net sales EUR])
    )"#;
    let result = success(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains("SUMMARIZECOLUMNS(KEEPFILTERS(__ix_f1),"),
        "{out}"
    );
    assert!(out.contains("CALCULATETABLE(ROW("), "{out}");
}

#[test]
fn ranked_projection_reads_the_selection_before_topn() {
    let dax = r#"DEFINE
    VAR Candidates = SELECTCOLUMNS(ROW("K", 1), "Flag", IF(ISFILTERED('Account'[Account Type]), 1, 0))
    VAR Winner = TOPN(1, Candidates, [Flag], DESC)
    EVALUATE UNION(SELECTCOLUMNS(Winner, "X", [Flag]), ROW("X", [Net sales EUR]))"#;
    let result = success(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains("VAR Candidates = CALCULATETABLE(SELECTCOLUMNS("),
        "{out}"
    );
    assert!(out.contains("TOPN(1, Candidates, [Flag], DESC)"), "{out}");
    assert!(
        out.contains(r#"CALCULATETABLE(ROW("X", [Net sales EUR])"#),
        "{out}"
    );
    let wrapped = dax.replace(
        "SELECTCOLUMNS(Winner,",
        "SELECTCOLUMNS(CALCULATETABLE(Winner),",
    );
    let result = success(&wrapped, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains("VAR Candidates = CALCULATETABLE(SELECTCOLUMNS("),
        "{out}"
    );
}

#[test]
fn syntax_only_ranked_projection_evaluates_qualified_measures_at_the_definition() {
    let dax = r#"DEFINE
    VAR Candidates = SELECTCOLUMNS(ROW("K", 1), "V", 'Sales'[Amount])
    VAR Winner = TOPN(1, Candidates, [V], DESC)
    EVALUATE UNION(SELECTCOLUMNS(Winner, "X", [V]), ROW("X", [Amount]))"#;
    let result = run_rewrite(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#"VAR Candidates = CALCULATETABLE(SELECTCOLUMNS(ROW("K", 1), "V", 'Sales'[Amount]), KEEPFILTERS(__ix_f1))"#), "{out}");
}

#[test]
fn live_measure_cannot_hide_a_materialized_query_table() {
    for definitions in [
        "VAR KeysSeen = VALUES('Account'[Key]) MEASURE 'Account'[N] = COUNTROWS(KeysSeen)",
        "MEASURE 'Account'[N] = COUNTROWS(KeysSeen) VAR KeysSeen = VALUES('Account'[Key])",
    ] {
        let dax = format!(
            r#"DEFINE {definitions}
        MEASURE 'Account'[Display] = [N] + 1
        EVALUATE UNION(ROW("X", 'Account'[Display]), ROW("X", [Net sales EUR]))"#
        );
        let result = run_rewrite(&dax, &account_request(), None);
        assert_eq!(result["status"], "refused", "{result}");
        assert!(result["dax"].is_null() && result["highlightDax"].is_null());
        assert!(
            result["diagnostics"].to_string().contains("KeysSeen"),
            "{result}"
        );
        let unused = dax.replace("ROW(\"X\", 'Account'[Display])", "ROW(\"X\", 0)");
        assert!(run_rewrite(&unused, &account_request(), None)["dax"].is_string());
    }
}

#[test]
fn grouped_keys_and_implicit_aliases_survive_intermediate_projections() {
    let dax = r#"DEFINE
    VAR Totals = SUMMARIZECOLUMNS('Account'[Key], "Sales", [Net sales EUR])
    VAR Ranked = TOPN(1, Totals, [Sales], DESC)
    VAR Projected = SELECTCOLUMNS(Ranked, "Revenue", [Sales])
    EVALUATE UNION(SUMMARIZECOLUMNS('Account'[Key]), SELECTCOLUMNS(Projected, [Revenue]), ROW("Key", 0))"#;
    let result = success(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert_eq!(
        out.matches("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(__ix_f1)")
            .count(),
        2,
        "{out}"
    );
    assert!(out.contains(r#"VAR Projected = SELECTCOLUMNS(Ranked, "Revenue", [Sales])"#));
    assert!(out.contains("SELECTCOLUMNS(Projected, [Revenue])"));
    let invalid = dax.replace(
        "VAR Projected = SELECTCOLUMNS(Ranked,",
        "VAR Derived = SELECTCOLUMNS(Ranked, \"Sales\", [Amount] + 1)\n    VAR Projected = SELECTCOLUMNS(Derived,",
    );
    let result = run_rewrite(&invalid, &account_request(), None);
    assert!(result["dax"].is_null());
    assert!(
        result["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| { d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET" && d["span"]["line"] == 4 }),
        "{result}"
    );
}

#[test]
fn count_follows_a_row_preserving_rename() {
    let dax = r#"DEFINE
    VAR Ranked = TOPN(1, SUMMARIZECOLUMNS('Geo'[Country], "V", [Amount]), [V], DESC)
    VAR Projected = SELECTCOLUMNS(Ranked, "Revenue", [V])
    EVALUATE UNION(
        SELECTCOLUMNS(SUMMARIZECOLUMNS("H", IGNORE([Caption])), "Title", [H], "N", COUNTROWS(Ranked)),
        SELECTCOLUMNS(Projected, "Country", "body", "Sales", [Revenue]))
    "#;
    let result = run_rewrite(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap_or_else(|| panic!("{result}"));
    assert!(out.contains("TOPN(1, SUMMARIZECOLUMNS('Geo'[Country], KEEPFILTERS(__ix_f1)"));
    assert!(out.contains(r#"SUMMARIZECOLUMNS(KEEPFILTERS(__ix_f1), "H""#));
    assert!(out.contains("COUNTROWS(Ranked)"));
    assert!(out.contains(r#"SELECTCOLUMNS(Ranked, "Revenue", [V])"#));
    let invalid = dax.replace(
        "VAR Projected = SELECTCOLUMNS(Ranked,",
        "VAR Derived = SELECTCOLUMNS(Ranked, \"V\", [Amount] + 1)\n    VAR Projected = SELECTCOLUMNS(Derived,",
    );
    let refused = run_rewrite(&invalid, &account_request(), None);
    assert!(refused["dax"].is_null());
    assert!(
        refused["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| { d["code"] == "DAXR2004_AMBIGUOUS_FILTER_TARGET" && d["span"]["line"] == 3 }),
        "{refused}"
    );
    let filtered = dax
        .replace(
            "TOPN(1, SUMMARIZECOLUMNS",
            "TOPN(1, FILTER(SUMMARIZECOLUMNS",
        )
        .replace("[Amount]), [V], DESC", "[Amount]), [V] > 0), [V], DESC");
    let result = run_rewrite(&filtered, &account_request(), None);
    let out = result["dax"].as_str().unwrap_or_else(|| panic!("{result}"));
    assert!(
        out.contains("FILTER(SUMMARIZECOLUMNS('Geo'[Country], KEEPFILTERS(__ix_f1)"),
        "{out}"
    );
    assert!(
        out.contains("[V] > 0)")
            && out.contains(", [V], DESC)")
            && out.contains("COUNTROWS(Ranked)"),
        "{out}"
    );
    parse_query_ok(out);
    let grouped = filtered.replace("[V] > 0", "(([V]) > (0))");
    let result = run_rewrite(&grouped, &account_request(), None);
    assert_eq!(
        result["dax"],
        out.replace("[V] > 0", "(([V]) > (0))"),
        "{result}"
    );
}

#[test]
fn enclosing_period_on_the_ranked_summary_does_not_match_an_unfiltered_title() {
    let dax = r#"DEFINE
    VAR Ranked = TOPN(1, CALCULATETABLE(SUMMARIZECOLUMNS('Geo'[Country], "V", [Amount]), TREATAS({2013}, 'Date'[Year])), [V], DESC)
    EVALUATE UNION(
        SELECTCOLUMNS(SUMMARIZECOLUMNS("H", IGNORE([Caption])), "Title", [H], "N", COUNTROWS(Ranked)),
        SELECTCOLUMNS(Ranked, "Country", 'Geo'[Country], "Sales", [V]))"#;
    let result = run_rewrite(dax, &account_request(), None);
    assert_eq!(result["status"], "refused", "{result}");
    assert!(result["dax"].is_null() && result["highlightDax"].is_null());
}

#[test]
fn counted_rollup_uses_matching_inline_period_and_positional_body() {
    let dax = r#"DEFINE
    VAR Totals = SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(ROLLUPGROUP('Account'[Key]), "Total"), TREATAS({2013}, 'Date'[Year]), "Sales", [Amount])
    VAR Ranked = TOPN(1, Totals, [Sales], DESC, 'Account'[Key], ASC)
    EVALUATE UNION(
        SELECTCOLUMNS(SUMMARIZECOLUMNS(TREATAS({2013}, 'Date'[Year]), "Heading", IGNORE([Caption])), "Kind", "header", "Label", [Heading], "N", COUNTROWS(Ranked)),
        SELECTCOLUMNS(Ranked, "RowType", "body", "Key", 'Account'[Key], "Revenue", [Sales])
    )"#;
    let result = run_rewrite(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap_or_else(|| panic!("{result}"));
    assert_eq!(
        out.matches("TREATAS({2013}, 'Date'[Year]), KEEPFILTERS(__ix_f1)")
            .count(),
        2,
        "{out}"
    );
    for changed in [
        dax.replacen("{2013}", "{2014}", 1),
        dax.replace("\"Total\")", "\"Total\", TREATAS({1}, 'Account'[Key]))"),
    ] {
        let result = run_rewrite(&changed, &account_request(), None);
        assert_eq!(result["status"], "refused", "{result}");
        assert!(result["dax"].is_null());
    }
}

#[test]
fn bound_card_and_sibling_receive_the_same_syntax_only_filter() {
    for input in ["CardRows", "TOPN(1, CardRows, [S], DESC)"] {
        let dax = format!(
            r#"DEFINE
    VAR CardRows = CALCULATETABLE(ROW("S", 'Sales'[Amount]), TREATAS({{2011}}, 'Dates'[Year]))
    EVALUATE UNION(SELECTCOLUMNS({input}, "X", [S]), ROW("X", [Amount]))"#
        );
        let result = run_rewrite(&dax, &account_request(), None);
        let out = result["dax"].as_str().unwrap();
        assert!(
            out.contains("'Dates'[Year]), KEEPFILTERS(__ix_f1))"),
            "{out}"
        );
        assert!(
            out.contains(r#"CALCULATETABLE(ROW("X", [Amount]), KEEPFILTERS(__ix_f1))"#),
            "{out}"
        );
    }
}

#[test]
fn ranked_packet_intersects_selected_keys_before_enumeration() {
    let dax = r#"EVALUATE UNION(
        SELECTCOLUMNS(TOPN(1, SELECTCOLUMNS(FILTER(ALL('Account'[Key]), 'Account'[Key] > 0),
            "K", 'Account'[Key]), [K], ASC), "X", [K]),
        ROW("X", [Net sales EUR]))"#;
    let request = json!({"filters":[{"kind":"set","column":{"table":"Account","column":"Key"},"values":[2]}]});
    let result = success(dax, &request, None);
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains("FILTER(INTERSECT(ALL('Account'[Key]), __ix_f1)"),
        "{out}"
    );
    assert!(
        out.contains(r#"CALCULATETABLE(ROW("X", [Net sales EUR]), KEEPFILTERS(__ix_f1))"#),
        "{out}"
    );
    let unsupported = dax.replace("'Account'[Key] > 0", "TRUE()");
    let result = run_rewrite(&unsupported, &request, Some(&schema_value()));
    assert_eq!(result["status"], "refused", "{result}");
    assert!(result["dax"].is_null());
}

#[test]
fn ranked_tuple_intersects_only_the_surviving_field_before_counting() {
    let dax = r#"DEFINE
VAR g = FILTER(CALCULATETABLE(CALCULATETABLE(VALUES('Account'[Key]), 'Account'[Account Type] = "A"), REMOVEFILTERS('Account'[Key])), TRUE())
VAR Projected = SELECTCOLUMNS(g, "K", 'Account'[Key])
VAR Ranked = TOPN(1, Projected, [K], ASC)
EVALUATE UNION(SELECTCOLUMNS(Ranked, "K", [K]), ROW("K", COALESCE(COUNTROWS(Ranked), 0)))"#;
    for (key, kind, expected) in [(3, "B", (None, 0)), (2, "A", (Some(1), 1))] {
        let request = json!({"filters":[{"kind":"set","operator":"tupleSet","columns":[{"table":"Account","column":"Key"},account_type_field()],"values":[[key,kind]]}]});
        let result = run_rewrite(dax, &request, Some(&schema_value()));
        let out = result["dax"].as_str().unwrap_or_else(|| panic!("{result}"));
        let tree = parse_query_ok(out);
        let vars = query_var_initializers(&tree, out);
        let text = |n| tree.trimmed_span(n).text(out);
        assert_eq!(
            text(vars["__ix_f1"]),
            format!("TREATAS({{ ({key}, \"{kind}\") }}, 'Account'[Key], 'Account'[Account Type])")
        );
        assert_eq!(
            text(vars["Projected"]),
            r#"SELECTCOLUMNS(g, "K", 'Account'[Key])"#
        );
        assert_eq!(text(vars["Ranked"]), "TOPN(1, Projected, [K], ASC)");
        assert!(
            out.contains(r#"SELECTCOLUMNS(Ranked, "K", [K])"#)
                && out.contains("COALESCE(COUNTROWS(Ranked), 0)")
        );

        // Interpret just the nested filters over three rows. The inner A
        // replaces an outer Type unless the selection reaches this call.
        let calls = || {
            tree.descendant_nodes(vars["g"], false)
                .filter(|&n| tree.nodes[n.index()].kind == NodeKind::CallExpression)
        };
        let inner = calls()
            .find(|&n| text(n).starts_with("CALCULATETABLE(VALUES("))
            .unwrap();
        let args: Vec<_> = tree.arguments(inner).map(text).collect();
        assert_eq!(
            &args[..2],
            ["VALUES('Account'[Key])", r#"'Account'[Account Type] = "A""#]
        );
        let type_only = "KEEPFILTERS(SUMMARIZE(__ix_f1, 'Account'[Account Type]))";
        let reset = calls()
            .find(|&n| {
                tree.arguments(n)
                    .any(|a| text(a) == "REMOVEFILTERS('Account'[Key])")
            })
            .unwrap();
        let reset_args: Vec<_> = tree.arguments(reset).map(text).collect();
        assert_eq!(
            reset_args,
            [text(inner), "REMOVEFILTERS('Account'[Key])", type_only]
        );
        let winner = [(1, "A"), (2, "A"), (3, "B")]
            .into_iter()
            .filter(|&(_, t)| t == "A" && (args[2..] != [type_only] || t == kind))
            .map(|(k, _)| k)
            .min();
        assert_eq!((winner, usize::from(winner.is_some())), expected, "{out}");
        assert_eq!(&args[2..], [type_only]);
    }
}

#[test]
fn a_header_cannot_be_its_own_counted_body() {
    let title = r#"SUMMARIZECOLUMNS(PeriodRows, "Title", IGNORE('FactInternetSales'[Caption]))"#;
    let dax = FUSED
        .replacen(title, "CountryTitle", 1)
        .replace("EVALUATE", &format!("VAR CountryTitle = {title}\nEVALUATE"))
        .replace("COUNTROWS(RankedCountries)", "COUNTROWS(CountryTitle)");
    let result = run_rewrite(&dax, &account_request(), None);
    assert_eq!(result["status"], "refused", "{result}");
    assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    assert!(result["dax"].is_null() && result["highlightDax"].is_null());
}

#[test]
fn packet_width_and_order_include_rollup_keys_and_flags() {
    let dax = r#"EVALUATE UNION(
        SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Account'[Account Type], "Total"), "Sales", [Net sales EUR]),
        ROW("Kind", "Static", "Flag", FALSE(), "Value", 0)
    ) ORDER BY [Total]"#;
    let result = success(dax, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#""Total"), KEEPFILTERS("#), "{out}");
    assert!(out.ends_with("ORDER BY [Total]"), "{out}");
}

#[test]
fn shared_literal_inputs_leave_calculations_at_their_consumers() {
    let dax = r#"DEFINE VAR Labels = ROW("Label", "All")
    VAR Extra = COUNTROWS(Labels)
    EVALUATE UNION(
        SELECTCOLUMNS(Labels, "Name", [Label], "Value", [Net sales EUR]),
        SELECTCOLUMNS(Labels, "Name", [Label], "Value", [Invoiced EUR])
    )"#;
    let result = run_rewrite(dax, &account_request(), Some(&schema_value()));
    assert_eq!(result["appliedStrategy"]["injectedSites"], 2, "{result}");
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#"VAR Labels = ROW("Label", "All")"#));
    assert!(out.contains("VAR Extra = COUNTROWS(Labels)"));
    assert_eq!(
        out.matches("CALCULATETABLE(SELECTCOLUMNS(Labels").count(),
        2
    );
    for label in ["-1", "TRUE()", "FALSE()"] {
        let query = dax.replace("\"All\"", label);
        let result = run_rewrite(&query, &account_request(), Some(&schema_value()));
        assert_eq!(result["appliedStrategy"]["injectedSites"], 2, "{result}");
        assert!(
            result["dax"]
                .as_str()
                .unwrap()
                .contains(&format!("VAR Labels = ROW(\"Label\", {label})"))
        );
    }
}

#[test]
fn show_all_packet_intersects_the_window_summary_before_adding_missing_keys() {
    let dax = r#"DEFINE
    VAR Months = FILTER(KEEPFILTERS(SUMMARIZECOLUMNS('Dates'[Month], "Window", IGNORE([Inside]))), [Window] = 1)
    VAR CoreRows = SUMMARIZECOLUMNS('Dates'[Month], Months, "Sales", [Amount])
    VAR AllRows = ADDMISSINGITEMS('Dates'[Month], CoreRows, 'Dates'[Month], Months)
    VAR Ranked = TOPN(12, AllRows, 'Dates'[Month], ASC)
    EVALUATE UNION(
        SELECTCOLUMNS(SUMMARIZECOLUMNS(Months, "Caption", IGNORE([Title])), "Key", [Caption], "V", COUNTROWS(Ranked)),
        SELECTCOLUMNS(Ranked, "Key", 'Dates'[Month], "V", [Sales])
    )"#;
    let selection =
        json!({"kind":"set","column":{"table":"Dates","column":"Month"},"values":["Nov"]});
    let result = run_rewrite(dax, &json!({"filters":[selection]}), None);
    let out = result["dax"].as_str().unwrap();
    assert!(
        out.contains(r#"'Dates'[Month], KEEPFILTERS(__ix_f1), "Window""#),
        "{out}"
    );
    assert_eq!(
        out.matches("KEEPFILTERS(Months), KEEPFILTERS(__ix_f1)")
            .count(),
        3,
        "{out}"
    );
    assert!(out.contains("TOPN(12, AllRows, 'Dates'[Month], ASC)"));
    parse_query_ok(out);
}

// Interpret only the two summary inputs in this synthetic packet. Compare with
// independently selected rows, including a country outside the original TOPN.
#[test]
fn header_and_ranked_body_intersect_the_same_selection() {
    check_ranked_body(PACKET);
}

fn check_ranked_body(query: &str) {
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
        let result = run_rewrite(query, &json!({"filters":[selection]}), None);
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
fn positional_header_count_does_not_require_identical_slot_or_projection_names() {
    let selection =
        json!({"kind":"set","column":{"table":"Geo","column":"Country"},"values":["C"]});
    for (from, to) in [
        ("\"map\", \"__part\", 1", "\"other\", \"__part\", 1"),
        ("\"Name\", BLANK()", "\"Other\", BLANK()"),
    ] {
        let query = PACKET.replace(from, to);
        assert_ne!(query, PACKET);
        check_ranked_body(&query);
        let result = run_rewrite(&query, &json!({"filters":[selection]}), None);
        let expected = query
            .replace(
                "DEFINE",
                "DEFINE\nVAR __ix_f1 = TREATAS({ \"C\" }, 'Geo'[Country])\n",
            )
            .replace("PeriodRows, ", "PeriodRows, KEEPFILTERS(__ix_f1), ");
        assert_eq!(result["dax"], expected, "{result}");
        let highlight = run_rewrite(
            &query,
            &json!({"highlights":[selection], "highlightOutputs":[{"name":"Value"}]}),
            None,
        );
        assert_eq!(highlight["status"], "refused", "{highlight}");
        assert!(highlight["dax"].is_null() && highlight["highlightDax"].is_null());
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
            "DEFINE",
            "DEFINE MEASURE 'Sales'[Extra] = COUNTROWS(Ranked)\n",
        ),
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
