mod common;

use common::*;
use dax_core::NodeKind;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PACKET: &str = include_str!("fixtures/countries.dax.txt");
const FUSED: &str = include_str!("fixtures/fused.dax.txt");

fn fused_schema() -> Value {
    let mut schema = parse_json(include_str!("../examples/rayfin/adventure_works.json"));
    schema["columns"].as_array_mut().unwrap().push(json!({
        "table":"DimProduct","name":"Color","dataType":"String"
    }));
    schema
}

#[test]
fn global_filters_reach_both_titles_and_cores_without_changing_projections() {
    let schema = fused_schema();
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
        if model.is_some() {
            assert_eq!(
                highlight["appliedStrategy"]["highlightMode"], "singleQuery",
                "{highlight}"
            );
            let out = highlight["dax"].as_str().unwrap();
            assert_eq!(out.matches(r#""__hl_Amount", BLANK()"#).count(), 3);
            assert_eq!(out.matches(r#""__hl_Amount", [__hl_Amount]"#).count(), 2);
            assert_eq!(
                out.matches("IGNORE(CALCULATE('FactInternetSales'[Total Sales], KEEPFILTERS(")
                    .count(),
                2
            );
        } else {
            assert_eq!(highlight["status"], "refused");
            assert!(highlight["dax"].is_null() && highlight["highlightDax"].is_null());
        }
        assert!(run_release(handle));
    }
}

#[test]
fn fused_amount_uses_each_panels_effect_without_changing_counts_or_metadata() {
    let schema = fused_schema();
    let config = json!({"targets":{
        "geo":[{"discriminators":{"Lane":"countries"}}],
        "product":[{"discriminators":{"Lane":"colors"}}]
    }});
    let prepared = run_prepare(FUSED, Some(&config), Some(&schema));
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    let canada = json!({"kind":"set","column":{"table":"DimSalesTerritory","column":"SalesTerritoryCountry"},"values":["Canada"]});
    let red =
        json!({"kind":"set","column":{"table":"DimProduct","column":"Color"},"values":["Red"]});
    let mut request = json!({
        "filters":[{"kind":"set","column":{"table":"DimDate","column":"CalendarYear"},"values":[2011]}],
        "targets":{
            "geo":{"highlights":[red],"highlightOutputs":[{"name":"Amount"}]},
            "product":{"filters":[canada]}
        }
    });
    let mixed = run_rewrite_prepared(handle, &request);
    let out = mixed["dax"].as_str().unwrap_or_else(|| panic!("{mixed}"));
    let tree = parse_query_ok(out);
    let vars = query_var_initializers(&tree, out);
    let text = |name: &str| tree.trimmed_span(vars[name]).text(out);
    assert!(text("Countries").contains("KEEPFILTERS(__ix_f1)"));
    assert!(!text("Countries").contains("__ix_f2"));
    assert!(
        text("Countries")
            .contains("IGNORE(CALCULATE('FactInternetSales'[Total Sales], KEEPFILTERS(__ix_hl1)))")
    );
    assert!(text("Colors").contains("KEEPFILTERS(__ix_f1), KEEPFILTERS(__ix_f2)"));
    assert!(!text("Colors").contains("__hl_"));
    assert_eq!(out.matches(r#""__hl_Amount", BLANK()"#).count(), 4);
    assert_eq!(out.matches(r#""__hl_Amount", [__hl_Amount]"#).count(), 1);
    assert_eq!(mixed["addedOutputColumns"][0]["targetIds"], json!(["geo"]));
    assert_eq!(mixed["addedOutputColumns"][0]["ordinal"], 4);
    request["targets"]["product"] =
        json!({"highlights":[canada],"highlightOutputs":[{"ordinal":3}]});
    let both = run_rewrite_prepared(handle, &request);
    let out = both["dax"].as_str().unwrap_or_else(|| panic!("{both}"));
    assert_eq!(both["addedOutputColumns"].as_array().unwrap().len(), 1);
    assert_eq!(
        both["addedOutputColumns"][0]["targetIds"],
        json!(["geo", "product"])
    );
    assert_eq!(out.matches(r#""__hl_Amount", BLANK()"#).count(), 3);
    assert_eq!(out.matches("KEEPFILTERS(__ix_hl1)").count(), 1);
    assert_eq!(out.matches("KEEPFILTERS(__ix_hl2)").count(), 1);
    assert_eq!(out.matches("COALESCE(COUNTROWS(").count(), 2);
    assert_eq!(
        out.split_once("ORDER BY").unwrap().1,
        FUSED.split_once("ORDER BY").unwrap().1
    );
    for mode in ["dualQuery", "highlightOnly"] {
        request["highlightMode"] = json!(mode);
        let refused = run_rewrite_prepared(handle, &request);
        assert_eq!(refused["status"], "refused");
        assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    }
    assert!(run_release(handle));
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

fn packet_schema() -> Value {
    json!({
        "tables":[{"name":"Sales"},{"name":"Geo"},{"name":"Dates"}],
        "columns":[{"table":"Sales","name":"Channel"},{"table":"Geo","name":"Country"},{"table":"Dates","name":"Month"}],
        "measures":[{"table":"Sales","name":"Amount"}],"relationships":[]
    })
}

#[test]
fn ranked_pair_follows_direct_renames_without_highlighting_the_header_count() {
    let dax = r#"DEFINE
        VAR Ranked = TOPN(2, SUMMARIZECOLUMNS('Geo'[Country], "V", [Amount]), [V], DESC)
        VAR Projected = SELECTCOLUMNS(Ranked, "Revenue", [V])
        EVALUATE UNION(
            SELECTCOLUMNS(SUMMARIZECOLUMNS("H", IGNORE([Amount])), "Title", [H], "Sales", COUNTROWS(Ranked)),
            SELECTCOLUMNS(Projected, "Country", "body", "Sales", [Revenue]))"#;
    let schema = packet_schema();
    let mut request = json!({"highlights":[{"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]}],"highlightOutputs":[{"name":"Sales"}]});
    let result = success(dax, &request, Some(&schema));
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#""V", [Amount], "__hl_Sales", IGNORE(CALCULATE([Amount],"#));
    assert!(out.contains(r#"COUNTROWS(Ranked), "__hl_Sales", BLANK()"#));
    assert_eq!(out.matches(r#""__hl_Sales", [__hl_Sales]"#).count(), 2);
    parse_query_ok(out);
    request["highlightMode"] = json!("dualQuery");
    assert_eq!(
        run_rewrite(dax, &request, Some(&schema))["status"],
        "refused"
    );
}

#[test]
fn shared_ranked_pair_compares_field_identities_but_not_case_folded_values() {
    let dax = r#"DEFINE
        VAR Ranked = TOPN(2, SUMMARIZECOLUMNS('Geo'[Country], "V", [Amount]), [V], DESC)
        EVALUATE UNION(
            SELECTCOLUMNS(Ranked, "Lane", "left", "Sales", [V]),
            SELECTCOLUMNS(Ranked, "Lane", "right", "Sales", [V]))"#;
    let schema = packet_schema();
    let effect = |table, column| json!({"highlights":[{"kind":"set","column":{"table":table,"column":column},"values":["Web"]}],"highlightOutputs":[{"name":"Sales"}]});
    let mut request = json!({
        "config":{"targets":{"left":[{"discriminators":{"Lane":"left"}}],"right":[{"discriminators":{"Lane":"right"}}]}},
        "targets":{"left":effect("Sales","Channel"),"right":effect("SALES","channel")}
    });
    let result = success(dax, &request, Some(&schema));
    let out = result["dax"].as_str().unwrap();
    assert_eq!(out.matches("IGNORE(CALCULATE([Amount],").count(), 1);
    assert_eq!(out.matches(r#""__hl_Sales", [__hl_Sales]"#).count(), 2);
    request["targets"]["right"]["highlights"][0]["values"] = json!(["web"]);
    let refused = run_rewrite(dax, &request, Some(&schema));
    assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
}

#[test]
fn show_all_cannot_restore_contributions_suppressed_before_addmissingitems() {
    let dax = r#"DEFINE VAR CoreRows = SUMMARIZECOLUMNS('Geo'[Country], "Revenue", [Amount])
        VAR AllRows = ADDMISSINGITEMS('Geo'[Country], CoreRows, 'Geo'[Country])
        EVALUATE UNION(SELECTCOLUMNS(AllRows, "Key", 'Geo'[Country], "V", [Revenue]),
            ROW("Key", "other", "V", BLANK()))"#;
    let schema = packet_schema();
    let web = json!({"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]});
    for input in ["AllRows", "TOPN(2, AllRows, 'Geo'[Country], ASC)"] {
        let query = dax.replace("SELECTCOLUMNS(AllRows,", &format!("SELECTCOLUMNS({input},"));
        for mode in ["singleQuery", "auto", "dualQuery"] {
            let request =
                json!({"highlights":[web],"highlightOutputs":[{"name":"V"}],"highlightMode":mode});
            let result = run_rewrite(&query, &request, Some(&schema));
            assert_eq!(result["status"], "refused", "{result}");
            assert!(result["dax"].is_null() && result["highlightDax"].is_null());
        }
        assert!(success(&query, &json!({"filters":[web]}), Some(&schema))["dax"].is_string());
    }
}

#[test]
fn union_highlight_requires_a_calculation_on_the_selected_branch() {
    let dax = r#"EVALUATE UNION(
        SELECTCOLUMNS(SUMMARIZECOLUMNS('Geo'[Country], "Revenue", [Amount]),
            "Lane", "keys", "X", 'Geo'[Country], "Y", [Revenue]),
        ROW("Lane", "values", "X", [Amount], "Y", BLANK()))"#;
    let schema = packet_schema();
    let mut request = json!({
        "config":{"targets":{"keys":[{"discriminators":{"Lane":"keys"}}]}},
        "targets":{"keys":{"highlights":[{"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]}],"highlightOutputs":[{"name":"X"}]}},
        "highlightMode":"dualQuery"
    });
    for model in [Some(&schema), None] {
        let bad = run_rewrite(dax, &request, model);
        assert_eq!(bad["status"], "refused", "{bad}");
        assert!(bad["dax"].is_null() && bad["highlightDax"].is_null());
        assert!(bad["diagnostics"].to_string().contains("recalculable"));
        request["targets"]["keys"]["highlightOutputs"] = json!([{"ordinal":2}]);
        let good = run_rewrite(dax, &request, model);
        assert!(good["highlightDax"].is_string(), "{good}");
        request["targets"]["keys"]["highlightOutputs"] = json!([{"ordinal":1}]);
    }
}

#[test]
fn union_highlight_capability_requires_an_achievable_pair() {
    let schema = packet_schema();
    let dax = r#"EVALUATE UNION(ROW("X", [Amount]), ROW("X", [Amount] * 2))"#;
    let effect = json!({"highlights":[{"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]}],"highlightOutputs":[{"name":"X"}]});
    let analysis = run_analyze(dax, None, Some(&schema));
    assert_eq!(
        analysis["capabilities"]["singleQueryHighlight"], false,
        "{analysis}"
    );
    assert!(run_rewrite(dax, &effect, Some(&schema))["highlightDax"].is_string());
    let scoped = r#"DEFINE VAR FirstRow = ROW("X", [Amount])
        EVALUATE UNION(FirstRow, ROW("X", [Amount] * 2))"#;
    let config = json!({"targets":{"first":[{"tableVar":"FirstRow"}]}});
    let analysis = run_analyze(scoped, Some(&config), Some(&schema));
    assert_eq!(
        analysis["capabilities"]["singleQueryHighlight"], true,
        "{analysis}"
    );
    let request = json!({"config":config,"targets":{"first":effect},"highlightMode":"singleQuery"});
    let paired = success(scoped, &request, Some(&schema));
    assert!(
        paired["dax"]
            .as_str()
            .unwrap()
            .contains(r#""__hl_X", BLANK()"#)
    );
}

#[test]
fn union_highlight_does_not_lose_ignored_values_to_subset_suppression() {
    let dax = r#"EVALUATE UNION(
        SELECTCOLUMNS(SUMMARIZECOLUMNS('Geo'[Country], "Revenue", IGNORE([Amount]), "N", [Orders]),
            "Lane", "body", "K", 'Geo'[Country], "X", [Revenue], "Y", [N]),
        ROW("Lane", "other", "K", BLANK(), "X", BLANK(), "Y", BLANK()))"#;
    let mut schema = packet_schema();
    schema["measures"]
        .as_array_mut()
        .unwrap()
        .push(json!({"table":"Sales","name":"Orders"}));
    let mut request = json!({
        "config":{"targets":{"body":[{"discriminators":{"Lane":"body"}}]}},
        "targets":{"body":{"highlights":[{"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]}],"highlightOutputs":[{"name":"X"}]}}
    });
    let paired = success(dax, &request, Some(&schema));
    assert!(
        paired["dax"]
            .as_str()
            .unwrap()
            .contains("IGNORE(CALCULATE([Amount],")
    );
    for mode in ["dualQuery", "highlightOnly", "auto"] {
        request["highlightMode"] = json!(mode);
        request["baselineCached"] = json!(true);
        let result = run_rewrite(
            dax,
            &request,
            if mode == "auto" { None } else { Some(&schema) },
        );
        assert_eq!(result["status"], "refused", "{result}");
        assert!(result["dax"].is_null() && result["highlightDax"].is_null());
        assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    }
    request["highlightMode"] = json!("dualQuery");
    for safe in [
        dax.replace("IGNORE([Amount])", "[Amount]"),
        dax.replace("[Orders]", "IGNORE([Orders])"),
    ] {
        assert!(success(&safe, &request, Some(&schema))["highlightDax"].is_string());
    }
    request["targets"]["body"]["highlightOutputs"] = json!([{"name":"Y"}]);
    assert!(success(dax, &request, Some(&schema))["highlightDax"].is_string());
}

#[test]
fn separate_packet_highlights_cannot_drop_a_displayed_winners_contribution() {
    // All channels: A=10 B=9 C=4. Web: A=10 B=1 C=4. Filtering before
    // TOPN correctly promotes C, but no missing-value fill can recover B=1.
    let web = json!({"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]});
    let schema = packet_schema();
    let filtered = success(PACKET, &json!({"filters":[web]}), Some(&schema));
    let out = filtered["dax"].as_str().unwrap();
    let tree = parse_query_ok(out);
    let vars = query_var_initializers(&tree, out);
    assert!(
        tree.trimmed_span(vars["Totals"])
            .text(out)
            .contains("KEEPFILTERS(")
    );
    assert_eq!(
        tree.trimmed_span(vars["Ranked"]).text(out),
        "TOPN(2, Totals, [Revenue], 0, 'Geo'[Country], 1)"
    );
    for (mode, cached) in [
        ("dualQuery", false),
        ("highlightOnly", true),
        ("auto", false),
        ("auto", true),
    ] {
        let mut request = json!({"highlights":[web],"highlightOutputs":[{"name":"Value"}],"highlightMode":mode,"baselineCached":cached});
        for outputs in [
            json!([{"name":"Value"}]),
            json!([{"name":"Title"},{"ordinal":3}]),
        ] {
            request["highlightOutputs"] = outputs;
            let result = run_rewrite(PACKET, &request, Some(&schema));
            if mode == "auto" {
                assert_eq!(
                    result["appliedStrategy"]["highlightMode"], "singleQuery",
                    "{result}"
                );
                assert!(result["highlightDax"].is_null());
                continue;
            }
            assert_eq!(result["status"], "refused", "{result}");
            assert!(has_diag(&result, "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
            assert!(result["dax"].is_null() && result["highlightDax"].is_null());
        }
        request["highlightOutputs"] = json!([{"name":"Title"}]);
        let title = success(PACKET, &request, Some(&schema));
        assert_eq!(
            title["appliedStrategy"]["highlightMode"],
            if mode == "auto" { "singleQuery" } else { mode }
        );
        request["highlights"] = json!([]);
        request["highlightOutputs"] = json!([{"name":"Value"}]);
        let clear = success(PACKET, &request, Some(&schema));
        assert_eq!(clear["dax"], PACKET);
    }
}

#[test]
fn paired_value_uses_baseline_winners_and_pads_only_the_header() {
    let schema = packet_schema();
    let config = json!({"targets":{"body":[{"tableVar":"Ranked"}],"heading":[{"discriminators":{"__part":0}}]}});
    let prepared = run_prepare(PACKET, Some(&config), Some(&schema));
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    let web = json!({"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]});
    let mut request = json!({
        "baselineCached":true,
        "targets":{"body":{"highlights":[web],"highlightOutputs":[{"ordinal":3}]}}
    });
    let result = run_rewrite_prepared(handle, &request);
    assert_eq!(
        result["appliedStrategy"]["highlightMode"], "singleQuery",
        "{result}"
    );
    assert_eq!(
        result["addedOutputColumns"],
        json!([{
            "name":"__hl_Value","role":"highlight","ordinal":6,"targetIds":["body"],
            "baseline":{"name":"Value","ordinal":3}
        }])
    );
    let out = result["dax"].as_str().unwrap();
    let tree = parse_query_ok(out);
    let vars = query_var_initializers(&tree, out);
    let text = |id| tree.trimmed_span(id).text(out);
    assert_eq!(
        text(vars["__ix_hl1"]),
        r#"TREATAS({ "Web" }, 'Sales'[Channel])"#
    );
    assert_eq!(
        text(vars["Ranked"]),
        "TOPN(2, Totals, [Revenue], 0, 'Geo'[Country], 1)"
    );
    let args = tree.arguments(vars["Totals"]).map(text).collect::<Vec<_>>();
    assert_eq!(
        args,
        [
            "'Geo'[Country]",
            "PeriodRows",
            "\"Revenue\"",
            "'Sales'[Amount]",
            "\"__hl_Value\"",
            "IGNORE(CALCULATE('Sales'[Amount], KEEPFILTERS(__ix_hl1)))"
        ]
    );
    let projections = tree
        .descendant_nodes(tree.root().unwrap(), false)
        .filter(|&id| {
            tree.nodes[id.index()].kind == NodeKind::CallExpression
                && text(id).starts_with("SELECTCOLUMNS(")
        })
        .map(|id| tree.arguments(id).map(text).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    assert_eq!(projections.len(), 2);
    assert_eq!(
        projections[0][0],
        "SUMMARIZECOLUMNS(PeriodRows, \"Caption\", IGNORE('Sales'[Caption]))"
    );
    assert_eq!(
        &projections[0][12..],
        [
            "COALESCE(COUNTROWS(Ranked), 0)",
            "\"__hl_Value\"",
            "BLANK()"
        ]
    );
    assert_eq!(projections[1][0], "Ranked");
    assert_eq!(&projections[1][13..], ["\"__hl_Value\"", "[__hl_Value]"]);
    assert_eq!(
        out.split_once("ORDER BY").unwrap().1,
        PACKET.split_once("ORDER BY").unwrap().1
    );

    // Interpret the expressions checked above against a three-country control.
    let mut rows = [("A", 10, 10), ("B", 9, 1), ("C", 4, 4)];
    let rank = tree.arguments(vars["Ranked"]).nth(2).unwrap();
    rows.sort_by_key(|&(_, total, selected)| {
        std::cmp::Reverse(match text(rank) {
            "[Revenue]" => total,
            "[__hl_Value]" => selected,
            other => panic!("unexpected ranking {other}"),
        })
    });
    assert_eq!(rows[..2], [("A", 10, 10), ("B", 9, 1)]);
    rows.sort_by_key(|&(_, _, selected)| std::cmp::Reverse(selected));
    assert_eq!(rows[..2], [("A", 10, 10), ("C", 4, 4)]);

    request["highlightMode"] = json!("singleQuery");
    assert_eq!(run_rewrite_prepared(handle, &request)["dax"], out);
    for mode in ["dualQuery", "highlightOnly"] {
        request["highlightMode"] = json!(mode);
        let refused = run_rewrite_prepared(handle, &request);
        assert_eq!(refused["status"], "refused");
        assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    }
    request["targets"]["body"]["highlights"] = json!([]);
    let clear = run_rewrite_prepared(handle, &request);
    assert_eq!(clear["dax"], PACKET);
    assert!(clear["addedOutputColumns"].is_null());
    assert!(run_release(handle));
}

#[test]
fn selected_header_and_body_use_their_own_predicates_with_global_filters() {
    let schema = packet_schema();
    let mut request = json!({
        "config":{"targets":{"heading":[{"discriminators":{"__part":0}}],"rows":[{"tableVar":"Totals"}]}},
        "filters":[{"kind":"set","column":{"table":"Dates","column":"Month"},"values":["Nov"]}],
        "targets":{
            "heading":{"highlights":[{"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Retail"]}],"highlightOutputs":[{"name":"Title"}]},
            "rows":{"highlights":[{"kind":"set","column":{"table":"Sales","column":"Channel"},"values":["Web"]}],"highlightOutputs":[{"name":"Value"}]}
        }
    });
    let result = success(PACKET, &request, Some(&schema));
    let out = result["dax"].as_str().unwrap();
    assert_eq!(out.matches("KEEPFILTERS(PeriodRows)").count(), 2);
    assert_eq!(out.matches("KEEPFILTERS(__ix_f1)").count(), 2);
    assert!(
        out.contains(r#"VAR __ix_hl1 = TREATAS({ "Retail" }, 'Sales'[Channel])"#),
        "{out}"
    );
    assert!(out.contains("IGNORE(CALCULATE('Sales'[Caption], KEEPFILTERS(__ix_hl1)))"));
    assert!(out.contains("IGNORE(CALCULATE('Sales'[Amount], KEEPFILTERS(__ix_hl2)))"));
    assert!(out.contains(r#""__hl_Title", [__hl_Title], "__hl_Value", BLANK()"#));
    assert!(out.contains(r#""__hl_Title", BLANK(), "__hl_Value", [__hl_Value]"#));
    assert_eq!(
        result["addedOutputColumns"][0]["targetIds"],
        json!(["heading"])
    );
    assert_eq!(
        result["addedOutputColumns"][1]["targetIds"],
        json!(["rows"])
    );
    assert_eq!(result["addedOutputColumns"][1]["ordinal"], 7);
    for outputs in [
        json!([]),
        json!([{"name":"Title"}]),
        json!([{"name":"Name"}]),
    ] {
        request["targets"]["rows"]["highlightOutputs"] = outputs;
        let refused = run_rewrite(PACKET, &request, Some(&schema));
        assert_eq!(refused["status"], "refused", "{refused}");
        assert!(refused["dax"].is_null() && refused["highlightDax"].is_null());
    }
}

#[test]
fn packet_pair_avoids_hidden_alias_collisions_and_retains_the_authored_window() {
    let query = PACKET.replace("Revenue", "__hl_Value").replace("'Sales'[Amount]", "'Sales'[Rolling]")
        .replace("DEFINE", "DEFINE\nMEASURE 'Sales'[Rolling] = CALCULATE([Amount], DATESINPERIOD('Dates'[Day], MAX('Dates'[Day]), -12, MONTH))");
    let mut schema = packet_schema();
    schema["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"table":"Dates","name":"Day","dataType":"Date"}));
    let month = json!({"table":"Dates","column":"Month"});
    let active_empty = json!({"kind":"anyOf","columns":[month],"alternatives":[[{"kind":"set","column":month,"values":[]}]]});
    let request = json!({"highlights":[active_empty],"highlightOutputs":[{"name":"Value"}]});
    let result = success(&query, &request, Some(&schema));
    let out = result["dax"].as_str().unwrap();
    assert_eq!(
        result["addedOutputColumns"][0]["name"], "__hl_Value_1",
        "{result}"
    );
    assert!(result["addedOutputColumns"][0]["targetIds"].is_null());
    assert_eq!(out.matches("DATESINPERIOD(").count(), 1);
    assert!(out.contains("TOPN(2, Totals, [__hl_Value], 0, 'Geo'[Country], 1)"));
    assert!(out.contains("IGNORE(CALCULATE('Sales'[Rolling], KEEPFILTERS(__ix_hl1)))"));
    assert!(out.contains(r#""__hl_Value_1", [__hl_Value_1]"#));
    assert!(out.contains("FALSE()"), "{out}");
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
