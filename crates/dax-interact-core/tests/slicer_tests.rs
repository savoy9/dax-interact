mod common;

use common::*;
use dax_interact_core::build_slicer_query;
use serde_json::{Value, json};

fn page(options: &Value, schema: &Value) -> Value {
    let result = parse_json(&build_slicer_query(
        &options.to_string(),
        Some(&schema.to_string()),
    ));
    assert!(result["dax"].is_string(), "{result}");
    result
}

#[test]
fn keyed_options_seek_before_the_cap_even_when_all_labels_tie() {
    let mut schema = date_model();
    schema["columns"][1]["sortByColumn"] = "D".into();
    let display = json!({"table":"T", "column":"K"});
    let id = json!({"table":"T", "column":"X"});
    let mut options = json!({"field":display, "key":id, "pageSize":1000});
    let first = page(&options, &schema);
    assert_eq!(
        first["cursorFields"],
        json!([{"table":"T", "column":"D"}, display, id])
    );
    let rows = "SUMMARIZE(VALUES('T'), 'T'[D], 'T'[K], 'T'[X])";
    let ordering = "ISBLANK('T'[D]) DESC, 'T'[D] ASC, ISBLANK('T'[K]) DESC, 'T'[K] ASC, ISBLANK('T'[X]) DESC, 'T'[X] ASC";
    let window = ordering.replace(" ASC", ", ASC").replace(" DESC", ", DESC");
    assert_eq!(
        first["dax"],
        format!("EVALUATE TOPN(1000, {rows}, {window})\nORDER BY {ordering}")
    );

    // Last rows of 100 full pages, including the seek beyond the final key.
    for last in (1000..=100_000).step_by(1000) {
        options["after"] =
            json!({"stateHash":first["stateHash"], "values":["2024-01-01", "Lee", last]});
        let next = page(&options, &schema);
        assert_eq!(next["stateHash"], first["stateHash"]);
        let date = r#"dt"2024-01-01T00:00:00""#;
        let seek = format!(
            "(NOT(ISBLANK('T'[D])) && 'T'[D] > {date}) || ('T'[D] == {date} && \
            ((NOT(ISBLANK('T'[K])) && 'T'[K] > \"Lee\") || ('T'[K] == \"Lee\" && \
            (NOT(ISBLANK('T'[X])) && 'T'[X] > {last}))))"
        );
        assert_eq!(
            next["dax"],
            format!("EVALUATE TOPN(1000, FILTER({rows}, {seek}), {window})\nORDER BY {ordering}")
        );
    }
    options["search"] = "new".into();
    let stale = parse_json(&build_slicer_query(
        &options.to_string(),
        Some(&schema.to_string()),
    ));
    assert_eq!(stale["diagnostics"][0]["code"], "DAXR2031_CURSOR");
    assert!(stale.get("dax").is_none());
}

#[test]
fn blank_and_empty_string_are_different_cursor_positions_and_search_is_literal() {
    let schema = date_model();
    let mut options = json!({"field":{"table":"T","column":"K"}});
    let first = page(&options, &schema);
    assert!(!first["dax"].as_str().unwrap().contains("FILTER("));
    options["after"] = json!({"stateHash":first["stateHash"], "values":[null]});
    let blank = page(&options, &schema);
    assert!(
        blank["dax"]
            .as_str()
            .unwrap()
            .contains("FILTER(SUMMARIZE(VALUES('T'), 'T'[K]), NOT(ISBLANK('T'[K])))")
    );
    options["after"]["values"] = json!([""]);
    let empty = page(&options, &schema);
    assert!(
        empty["dax"]
            .as_str()
            .unwrap()
            .contains("NOT(ISBLANK('T'[K])) && 'T'[K] > \"\"")
    );
    options["after"] = Value::Null;
    options["includeBlank"] = false.into();
    let filtered = page(&options, &schema);
    assert!(
        filtered["dax"]
            .as_str()
            .unwrap()
            .contains("FILTER(ALL('T'[K]), NOT ISBLANK('T'[K]))")
    );
    options["search"] = "a~*?\")) EVALUATE 'T'".into();
    let search = page(&options, &schema);
    assert!(
        search["dax"]
            .as_str()
            .unwrap()
            .contains(r#"CONTAINSSTRING('T'[K], "a~~~*~?"")) EVALUATE 'T'")"#)
    );
}

#[test]
fn cascading_is_explicit_and_excludes_display_and_key_selections_by_default() {
    let schema = schema_value();
    let mut options = json!({
        "field": account_type_field(), "key": {"table":"Account", "column":"Key"},
        "filters": [
            {"kind":"set", "column":account_type_field(), "values":["Retail"]},
            {"kind":"set", "column":account_type_field(), "groupOnKeys":[{"table":"account","column":"key"}], "values":[17]},
            {"kind":"set", "column":{"table":"Regions", "column":"System"}, "values":["North"]}
        ]
    });
    let direct = page(&options, &schema);
    let dax = direct["dax"].as_str().unwrap();
    assert!(dax.contains("KEEPFILTERS(TREATAS({ \"North\" }, 'Regions'[System]))"));
    assert_eq!(dax.matches("TREATAS(").count(), 1);
    assert!(!dax.contains("Invoices"));
    options["nonEmptyMeasure"] = json!({"table":"Invoices","name":"Invoice line count"});
    let fact = page(&options, &schema);
    assert!(fact["dax"].as_str().unwrap().contains(
        "CALCULATETABLE(FILTER(SUMMARIZE(VALUES('Account'), 'Account'[Account Type], 'Account'[Key]), NOT(ISBLANK('Invoices'[Invoice line count]))), KEEPFILTERS("
    ));
    options["includeSelf"] = true.into();
    let all = page(&options, &schema);
    let dax = all["dax"].as_str().unwrap();
    assert!(dax.contains("TREATAS({ \"Retail\" }, 'Account'[Account Type])"));
    assert!(dax.contains("TREATAS({ 17 }, 'account'[key])"));
}

#[test]
fn missing_or_ambiguous_references_and_invalid_windows_never_emit_dax() {
    let field = account_type_field();
    let schema = schema_value();
    let mut duplicate = schema.clone();
    duplicate["columns"][1]["name"] = "account TYPE".into();
    let mut broken_sort = schema.clone();
    broken_sort["columns"][0]["sortByColumn"] = "Missing".into();
    for (options, model) in [
        (json!({"field":field}), None),
        (json!({"field":field}), Some(&duplicate)),
        (json!({"field":field}), Some(&broken_sort)),
        (
            json!({"field":{"table":"Account","column":"Unknown"}}),
            Some(&schema),
        ),
        (json!({"field":field,"key":month_field()}), Some(&schema)),
        (
            json!({"field":field,"nonEmptyMeasure":{"table":"Invoices","name":"[Sales] + 1"}}),
            Some(&schema),
        ),
        (json!({"field":field,"pageSize":0}), Some(&schema)),
    ] {
        let result = parse_json(&build_slicer_query(
            &options.to_string(),
            model.map(Value::to_string).as_deref(),
        ));
        assert_eq!(result["status"], "refused", "{result}");
        assert!(result.get("dax").is_none());
    }
}
