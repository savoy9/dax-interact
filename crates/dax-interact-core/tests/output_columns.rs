mod common;

use common::*;
use serde_json::{Value, json};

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
    assert_eq!(columns[3]["lineage"]["kind"], "unknown");
    assert_eq!(columns[6]["lineage"]["dependencies"][0]["kind"], "measure");
}

#[test]
fn unknown_or_ambiguous_inputs_never_supply_direct_lineage() {
    let schema = schema_value();
    let join = fixture("04-round-2.dax");
    let analysis = run_analyze(&join, None, Some(&schema));
    assert_eq!(analysis["outputColumnsComplete"], false);
    assert_eq!(analysis["outputColumns"], json!([]));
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
    let request =
        json!({"orderBy":sort, "highlights":account_filters(), "highlightMode":"singleQuery"});
    let rewritten = run_rewrite_prepared(handle, &request);
    assert_eq!(
        rewritten["addedOutputColumns"],
        json!([
            {"ordinal":0,"name":"Month Start","table":"Trend Date","role":"sortHelper"},
            {"ordinal":3,"name":"__hl_Sales","role":"highlight"}
        ]),
        "{rewritten}"
    );
    assert!(rewritten.get("outputColumns").is_none());
    assert_eq!(rewritten["metrics"]["prepareMs"], 0.0);
    let plain = run_rewrite_prepared(handle, &account_request());
    assert!(plain.get("addedOutputColumns").is_none());
    let refused = run_rewrite_prepared(
        handle,
        &json!({"orderBy":[{"alias":"missing"}],"highlights":account_filters()}),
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
