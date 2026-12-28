mod common;

use common::*;
use dax_core::NodeKind;
use dax_interact_core::{build_schema_from_info_views, rewrite};
use serde_json::{Value, json};
use std::time::Instant;

#[test]
fn corpus() {
    for name in [
        "04-round-2",
        "03-round-1",
        "02-pbi-style",
        "nonvisual-grain",
        "invoice-lines",
        "invoice-kpis",
    ] {
        let source = fixture(&format!("{name}.dax"));
        let noop = success(&source, &json!({}), None);
        assert_eq!(source, noop["dax"].as_str().unwrap(), "{name} noop");

        let account = account_request();
        let result = success(&source, &account, None);
        assert_eq!("ok", result["status"], "{name}");
        let dax = result["dax"].as_str().unwrap();
        assert!(dax.contains("KEEPFILTERS("), "{name}: {dax}");
        assert!(
            dax.contains(r#"TREATAS({ "Key Account" }, 'Account'[Account Type])"#),
            "{name}: {dax}"
        );

        let paired = success(
            &source,
            &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
            None,
        );
        assert!(
            paired["dax"].as_str().unwrap().contains(r#""__hl_Sales""#),
            "{name}"
        );
        assert!(paired["highlightDax"].is_null(), "{name}");

        let schema = schema_value();
        let prepared = run_prepare(&source, None, Some(&schema));
        assert_eq!("Canonical", prepared["analysis"]["tier"], "{name}");
        let handle = prepared["handle"].as_i64().expect("handle") as i32;

        let mut times = Vec::with_capacity(200);
        for i in -30..200_i32 {
            let start = Instant::now();
            let warm = run_rewrite_prepared(handle, &account);
            if i >= 0 {
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            assert_eq!(result["dax"], warm["dax"], "{name} warm rewrite");
        }
        times.sort_by(f64::total_cmp);
        assert!(times[189] < 20.0, "{name} p95 {} ms", times[189]);

        assert!(run_release(handle));
        let after = run_rewrite_prepared(handle, &account);
        assert_eq!("refused", after["status"]);
        assert!(has_diag(&after, "DAXR1003_HANDLE"));
    }
}

#[test]
fn trend_grain_survives_unrelated_filter() {
    let source = fixture("04-round-2.dax");
    let result = success(&source, &account_request(), None);
    let out = result["dax"].as_str().unwrap();
    let tree = parse_query_ok(out);
    let decls = query_var_initializers(&tree, out);
    assert_eq!(
        "SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start], MonthFilter)",
        tree.trimmed_span(decls["Grain"]).text(out)
    );
    assert_eq!(
        "SUMMARIZECOLUMNS('Trend Date'[Month Start], MonthFilter)",
        tree.trimmed_span(decls["MonthKeys"]).text(out)
    );
    assert!(
        tree.trimmed_span(decls["Months"])
            .text(out)
            .contains("GENERATESERIES(0, 23)")
    );
    assert!(out.contains("NATURALLEFTOUTERJOIN(Grain, CALCULATETABLE(ADDCOLUMNS(MonthKeys,"));

    let schema = schema_value();
    let analysis = run_analyze(&source, None, Some(&schema));
    let vars = analysis["variables"].as_array().unwrap();
    assert!(
        vars.iter()
            .any(|v| v["name"] == "MonthFilter" && v["classification"] == "filterTable")
    );
    assert!(
        vars.iter()
            .any(|v| v["name"] == "Grain" && v["classification"] == "dimensionGrain")
    );

    let date_result = success(&source, &json!({ "filters": [date_filter()] }), None);
    assert!(
        date_result["dax"]
            .as_str()
            .unwrap()
            .contains("[Month Start], KEEPFILTERS(MonthFilter), KEEPFILTERS(")
    );
}

#[test]
fn canonical_output_and_escaping() {
    let set_a = json!({
        "kind": "set",
        "column": account_type_field(),
        "values": ["Z", "A\"X", "Z"]
    });
    let set_b = json!({
        "kind": "set",
        "column": account_type_field(),
        "values": ["A\"X", "Z"]
    });
    let blank = json!({
        "kind": "blank",
        "column": account_type_field(),
        "operator": "isNotBlank"
    });
    let a = success(KPI, &json!({ "filters": [set_a, blank] }), None);
    let b = success(KPI, &json!({ "filters": [blank, set_b] }), None);
    assert_eq!(a["dax"], b["dax"]);
    assert_eq!(a["stateHash"], b["stateHash"]);
    assert_eq!(
        concat!(
            "DEFINE\n",
            "VAR __ix_f1 = FILTER(ALL('Account'[Account Type]), NOT ISBLANK('Account'[Account Type]))\n",
            "VAR __ix_f2 = TREATAS({ \"A\"\"X\", \"Z\" }, 'Account'[Account Type])\n",
            "EVALUATE CALCULATETABLE(ROW(\"Sales\", [Net sales EUR]), KEEPFILTERS(__ix_f1), KEEPFILTERS(__ix_f2))"
        ),
        a["dax"].as_str().unwrap()
    );
}

#[test]
fn filter_families() {
    let date = json!({ "table": "Trend Date", "column": "Month Start" });
    let predicates = json!([
        { "kind": "range", "column": date, "lower": "2026-01-01", "includeLower": false },
        { "kind": "datePart", "column": date, "part": "quarter", "value": 1 },
        { "kind": "text", "column": account_type_field(), "operator": "contains", "value": "a*b" },
        { "kind": "text", "column": account_type_field(), "operator": "startsWith", "value": "a", "caseSensitive": true },
        { "kind": "set", "operator": "tupleSet", "columns": [account_type_field(), { "table": "Account", "column": "Key" }], "values": [["A", 2]] },
        { "kind": "set", "column": account_type_field(), "operator": "notIn", "values": [3], "groupOnKeys": [{ "table": "Account", "column": "Key" }] },
        { "kind": "topN", "count": 5, "orderBy": "[Net sales EUR]", "rankingFields": [account_type_field()], "incomingFilters": account_filters() }
    ]);
    let result = success(KPI, &json!({ "filters": predicates }), None);
    let dax = result["dax"].as_str().unwrap();
    for expected in [
        r#" > dt"2026-01-01T00:00:00""#,
        "QUARTER(",
        "a~*b",
        "EXACT(LEFT(",
        r#"("A", 2)"#,
        "EXCEPT(ALL('Account'[Key])",
        "CALCULATETABLE(TOPN(5",
        "KEEPFILTERS(TREATAS(",
    ] {
        assert!(dax.contains(expected), "missing {expected} in:\n{dax}");
    }

    let equals = json!({ "kind": "text", "column": account_type_field(), "operator": "equals", "value": "Retail" });
    assert!(
        success(KPI, &json!({ "filters": [equals] }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("TREATAS(")
    );
    let mut cs_schema = schema_value();
    cs_schema["caseSensitive"] = json!(true);
    assert!(
        success(KPI, &json!({ "filters": [equals] }), Some(&cs_schema))["dax"]
            .as_str()
            .unwrap()
            .contains("EXACT(UPPER(")
    );
}

#[test]
fn highlight_strategies() {
    for (mode, cached, expected) in [
        ("highlightOnly", false, "highlightOnly"),
        ("singleQuery", false, "singleQuery"),
        ("dualQuery", false, "dualQuery"),
        ("auto", true, "highlightOnly"),
        ("auto", false, "singleQuery"),
    ] {
        let r = success(
            KPI,
            &json!({
                "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(),
                "highlightMode": mode,
                "baselineCached": cached
            }),
            None,
        );
        assert_eq!(expected, r["appliedStrategy"]["highlightMode"]);
        assert_eq!(expected == "dualQuery", !r["highlightDax"].is_null());
        assert_eq!(
            expected == "singleQuery",
            r["dax"].as_str().unwrap().contains("__hl_Sales")
        );
        let hl_or_dax = r["highlightDax"]
            .as_str()
            .unwrap_or_else(|| r["dax"].as_str().unwrap());
        assert!(hl_or_dax.contains("KEEPFILTERS("));
        if !r["highlightDax"].is_null() {
            assert_eq!(KPI, r["dax"].as_str().unwrap());
        }
    }
}

#[test]
fn fallback_requires_auto() {
    let query = r#"EVALUATE VAR v = [Net sales EUR] RETURN ROW("Sales", v)"#;
    let r = success(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters() }),
        None,
    );
    assert_eq!("degraded", r["status"]);
    assert!(!r["highlightDax"].is_null());
    assert!(has_diag(&r, "DAXR3012_HIGHLIGHT_FALLBACK"));

    let schema = schema_value();
    let refused = run_rewrite(
        query,
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "highlightMode": "singleQuery" }),
        Some(&schema),
    );
    assert!(refused["dax"].is_null());
    assert!(has_diag(
        &refused,
        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"
    ));

    let ranked = success(
        &fixture("invoice-lines.dax"),
        &json!({ "highlightOutputs": [{"name":"Sales"}], "highlights": account_filters(), "baselineCached": true }),
        None,
    );
    assert_eq!("singleQuery", ranked["appliedStrategy"]["highlightMode"]);
}

#[test]
fn elision_defaults_and_replacement() {
    let cfg = |policy: Option<&str>| {
        let mut binding = json!({
            "kind": "filterValues",
            "column": account_type_field(),
            "default": ["A"]
        });
        if let Some(p) = policy {
            binding["onEmpty"] = json!(p);
        }
        json!({ "parameters": { "Types": binding } })
    };

    assert!(
        success(PARAM, &json!({ "config": cfg(Some("useDefault")) }), None)["dax"]
            .as_str()
            .unwrap()
            .contains(r#"TREATAS({ "A" },"#)
    );
    let cleared = success(PARAM, &json!({ "config": cfg(Some("elide")) }), None);
    let cleared_dax = cleared["dax"].as_str().unwrap();
    assert!(!cleared_dax.contains("SelectedTypes"));
    assert!(!cleared_dax.contains("TREATAS"));

    let mut replacement = account_filters()[0].clone();
    replacement["mode"] = json!("replace");
    let bound = success(
        PARAM,
        &json!({ "filters": [replacement], "config": cfg(None) }),
        None,
    );
    assert!(
        bound["dax"]
            .as_str()
            .unwrap()
            .contains(r#"TREATAS({ "Key Account" }"#)
    );
    assert_eq!(0, bound["appliedStrategy"]["injectedSites"]);

    let schema = schema_value();
    assert!(
        run_rewrite(
            PARAM,
            &json!({ "config": cfg(Some("error")) }),
            Some(&schema)
        )["dax"]
            .is_null()
    );
    assert!(run_rewrite(KPI, &json!({ "filters": [replacement] }), Some(&schema))["dax"].is_null());
}

#[test]
fn filter_slots_and_scalar() {
    let dax = "EVALUATE TOPN(@Size, CALCULATETABLE('Invoices', @A, @Rest), 'Invoices'[Billing Date], ASC)";
    let config = json!({
        "parameters": {
            "Size": { "kind": "scalar", "default": 10 },
            "A": { "kind": "filterTable", "column": account_type_field() },
            "Rest": { "kind": "filterSlot" }
        }
    });
    let cleared = success(dax, &json!({ "config": config }), None);
    let cleared_dax = cleared["dax"].as_str().unwrap();
    assert!(!cleared_dax.contains('@'));
    assert!(cleared_dax.contains("TOPN(10"));

    let result = success(
        dax,
        &json!({
            "filters": [
                account_filters()[0],
                { "kind": "blank", "column": { "table": "Invoices", "column": "Ship Date" }, "operator": "isBlank" }
            ],
            "parameters": { "Size": 20 },
            "config": config
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("TOPN(20"));
    assert!(out.contains("KEEPFILTERS(TREATAS("));
    assert!(out.contains("ISBLANK("));
}

#[test]
fn paging_and_alignment() {
    let dax = fixture("invoice-lines.dax");
    let sort: Value = serde_json::from_str(&fixture("sort.json")).unwrap();
    let first = success(&dax, &sort, None);
    let first_dax = first["dax"].as_str().unwrap();
    assert!(
        first_dax.contains("[Invoice line sales EUR], DESC, 'Invoices'[Ingestion Row Id], ASC")
    );
    assert!(first_dax.contains("ORDER BY [Sales] DESC, [RowId] ASC"));

    let schema = schema_value();
    let mut page = sort.clone();
    page["startAt"] = json!({ "values": [50, 42], "stateHash": first["stateHash"] });
    assert!(has_diag(
        &run_rewrite(&dax, &page, Some(&schema)),
        "DAXR2032_CAPPED_CURSOR"
    ));

    let mut page_filtered = page.clone();
    page_filtered["filters"] = account_filters();
    assert!(
        !success(&dax, &page_filtered, None)["dax"]
            .as_str()
            .unwrap()
            .contains("START AT")
    );
    let mut page_reordered = page;
    page_reordered["orderBy"] = json!([{ "alias": "Line" }]);
    assert!(
        !success(&dax, &page_reordered, None)["dax"]
            .as_str()
            .unwrap()
            .contains("START AT")
    );

    assert!(!has_diag(
        &run_analyze(&dax, None, Some(&schema)),
        "DAXR3020_SORT_MISMATCH"
    ));
    assert!(has_diag(
        &run_analyze(&fixture("02-pbi-style.dax"), None, Some(&schema)),
        "DAXR3020_SORT_MISMATCH"
    ));
}

#[test]
fn backing_sort_and_non_visual() {
    let dax = r#"EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR])"#;
    let mut non_visual = account_filters()[0].clone();
    non_visual["mode"] = json!("nonVisual");
    let result = success(
        dax,
        &json!({
            "filters": [non_visual],
            "orderBy": [{ "column": month_field() }]
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("SUMMARIZECOLUMNS('Trend Date'[Month Start],"));
    assert!(out.contains("NONVISUAL(TREATAS("));
    assert!(out.contains("ORDER BY 'Trend Date'[Month Start] ASC"));
}

#[test]
fn diagnostics_and_hints() {
    let schema = schema_value();
    let config = json!({ "parameters": { "Unused": { "kind": "scalar" } } });
    let lint = run_analyze(PARAM, Some(&config), Some(&schema));
    assert!(has_diag(&lint, "DAXR2022_UNUSED_PARAMETER"));
    assert!(
        diagnostics(&lint).iter().any(|d| {
            d["code"] == "DAXR2020_UNBOUND_REQUIRED_PARAMETER" && d["span"]["line"] == 2
        })
    );

    assert_eq!(
        "degraded",
        run_rewrite(KPI, &account_request(), None)["status"]
    );

    let union = "UNION('Invoices','Invoices')";
    for (query, expected_code) in [
        (
            format!("EVALUATE {union}"),
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
        ),
        ("EVALUATE ROW(".to_owned(), "DAXR1000_PARSE"),
        (
            "EVALUATE 'Missing'".to_owned(),
            "DAXR1002_UNKNOWN_REFERENCE",
        ),
        (
            "EVALUATE 'Invoices' EVALUATE 'Invoices'".to_owned(),
            "DAXR1001_QUERY",
        ),
    ] {
        let r = run_rewrite(&query, &account_request(), Some(&schema));
        assert_eq!("refused", r["status"], "{query}");
        assert!(r["dax"].is_null(), "{query}");
        assert!(
            diagnostics(&r).iter().any(|d| d["code"] == expected_code
                && d["severity"] == "error"
                && !d["fixHint"].as_str().unwrap_or_default().is_empty()),
            "expected {expected_code} with non-empty fixHint for {query}, got {}",
            r["diagnostics"]
        );
    }

    let hinted = success(
        &format!("EVALUATE\n-- @dax-interact: filter-target\n{union}"),
        &account_request(),
        None,
    );
    assert!(
        hinted["dax"]
            .as_str()
            .unwrap()
            .contains("CALCULATETABLE(UNION(")
    );
}

#[test]
fn spaceparts_info_view_types() {
    let schema = spaceparts_info_views();
    let cols = schema["columns"].as_array().unwrap();
    for (table, column, expected) in [
        ("Invoices", "Customer Key", "string"),
        ("Invoices", "Product Key", "int64"),
        ("Invoices", "OTD Indicator", "boolean"),
        ("Invoices", "Net Invoice Value", "Number"),
        ("Invoices", "Billing Date", "Date"),
        ("Forecast", "Forecast (EUR)", "Currency"),
    ] {
        let col = cols
            .iter()
            .find(|c| c["table"] == table && c["name"] == column)
            .unwrap_or_else(|| panic!("missing {table}[{column}]"));
        assert_eq!(expected, col["dataType"], "{table}[{column}]");
    }
}

#[test]
fn cached_column_types_and_unknown_info_view_types() {
    for (raw_type, sample_value, expected_snippet) in [
        ("Text", json!("hello"), r#""hello""#),
        ("integer", json!(42), "42"),
        ("TRUE/FALSE", json!(true), "TRUE()"),
        ("String", json!("hi"), r#""hi""#),
        ("Int64", json!(7), "7"),
        ("Boolean", json!(false), "FALSE()"),
        ("Decimal", json!(1.5), "1.5"),
        ("Double", json!(2.5), "2.5"),
        (
            "Date/Time",
            json!("2026-01-01"),
            r#"dt"2026-01-01T00:00:00""#,
        ),
    ] {
        let schema = json!({
            "tables": [{ "name": "T" }],
            "columns": [{ "table": "T", "name": "C", "dataType": raw_type }],
            "relationships": [],
            "measures": []
        });
        let req = json!({
            "filters": [{
                "kind": "set",
                "column": { "table": "T", "column": "C", "dataType": "date" },
                "values": [sample_value]
            }]
        });
        let out = success("EVALUATE VALUES('T'[C])", &req, Some(&schema));
        assert!(
            out["dax"].as_str().unwrap().contains(expected_snippet),
            "type {raw_type}: {}",
            out["dax"]
        );
    }

    let raw = build_schema_from_info_views(
        r#"[{"Name":"T"}]"#,
        r#"[{"Table":"T","Name":"C","DataType":"Unknown"}]"#,
        "[]",
        "[]",
        false,
        None,
    );
    let schema: Value = parse_json(&raw);
    assert_eq!("Unknown", schema["columns"][0]["dataType"]);
    let req = json!({
        "filters": [{
            "kind": "set",
            "column": { "table": "T", "column": "C", "dataType": "date" },
            "values": ["2026-01-01"]
        }]
    });
    let out = success("EVALUATE VALUES('T'[C])", &req, Some(&schema));
    assert!(
        out["dax"]
            .as_str()
            .unwrap()
            .contains(r#"dt"2026-01-01T00:00:00""#)
    );
}

#[test]
fn spaceparts_bindings_and_cursor_inherit_column_types() {
    let schema = spaceparts_info_views();
    let dax =
        r#"EVALUATE CALCULATETABLE(ROW("AsOf", @AsOf), TREATAS(@Dates, 'Invoices'[Billing Date]))"#;
    let config = json!({
        "parameters": {
            "AsOf": { "kind": "scalar", "column": billing_field() },
            "Dates": { "kind": "filterValues", "column": billing_field() }
        }
    });
    let result = success(
        dax,
        &json!({
            "filters": [{ "kind": "set", "column": billing_field(), "values": ["2026-01-01"] }],
            "parameters": { "AsOf": "2026-02-01" },
            "config": config
        }),
        Some(&schema),
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains(r#"ROW("AsOf", dt"2026-02-01T00:00:00")"#));
    assert!(out.contains(r#"TREATAS({ dt"2026-01-01T00:00:00" }"#));

    let query = "EVALUATE VALUES('Invoices'[Billing Date])";
    let sort = json!({ "orderBy": [{ "column": billing_field() }] });
    let first = success(query, &sort, Some(&schema));
    let mut page = sort;
    page["startAt"] = json!({ "values": ["2026-03-01"], "stateHash": first["stateHash"] });
    assert!(
        success(query, &page, Some(&schema))["dax"]
            .as_str()
            .unwrap()
            .contains(r#"START AT dt"2026-03-01T00:00:00""#)
    );
}

#[test]
fn info_views_and_active_graph() {
    let live = spaceparts_info_views();
    // Customers -> Invoices reaches; Invoices -> Customers does not.
    assert!(
        success(
            "EVALUATE VALUES('Invoices'[Billing Date])",
            &json!({
                "filters": [{
                    "kind": "set",
                    "column": { "table": "Customers", "column": "Customer Key" },
                    "values": ["C1"]
                }]
            }),
            Some(&live)
        )["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(")
    );
    assert!(
        run_rewrite(
            "EVALUATE VALUES('Customers'[Customer Key])",
            &json!({
                "filters": [{
                    "kind": "set",
                    "column": billing_field(),
                    "values": ["2026-01-01"]
                }]
            }),
            Some(&live)
        )["dax"]
            .is_null()
    );

    let schema: Value = parse_json(&build_schema_from_info_views(
        r#"[{"[Name]":"Account"},{"[Name]":"Invoices"}]"#,
        r#"{"rows":[{"[Table]":"Account","[Name]":"Account Type","[IsKey]":true},{"[Table]":"Invoices","[Name]":"ID"}]}"#,
        r#"[{"FromTable":"Invoices","FromColumn":"ID","ToTable":"Account","ToColumn":"Account Type","CrossFilteringBehavior":"BothDirections"}]"#,
        "[]",
        false,
        None,
    ));
    assert_eq!(true, schema["columns"][0]["isKey"]);

    let query = "EVALUATE VALUES('Invoices'[ID])";
    assert!(
        success(query, &account_request(), Some(&schema))["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(")
    );
    assert!(
        success(
            "EVALUATE VALUES('Account'[Account Type])",
            &json!({
                "filters": [{
                    "kind": "set",
                    "column": { "table": "Invoices", "column": "ID" },
                    "values": [1]
                }]
            }),
            Some(&schema)
        )["dax"]
            .as_str()
            .unwrap()
            .contains("KEEPFILTERS(")
    );

    let mut inactive = schema;
    inactive["relationships"][0]["isActive"] = json!(false);
    assert!(run_rewrite(query, &account_request(), Some(&inactive))["dax"].is_null());
}

#[test]
fn elision_and_automatic_injection_compose() {
    let dax = concat!(
        "DEFINE VAR F = TREATAS(@Types, 'Account'[Account Type])\n",
        r#"EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], F, "Sales", [Net sales EUR])"#
    );
    let config = json!({
        "parameters": {
            "Types": { "kind": "filterValues", "column": account_type_field() }
        }
    });
    let remaining = json!({
        "kind": "blank",
        "column": { "table": "Invoices", "column": "Ship Date" },
        "operator": "isBlank"
    });
    let r = success(
        dax,
        &json!({ "filters": [remaining], "config": config }),
        None,
    );
    let out = r["dax"].as_str().unwrap();
    assert!(!out.contains("VAR F ="));
    assert!(out.contains("DEFINE\nVAR __ix_f1"));
    assert!(out.contains("KEEPFILTERS(__ix_f1)"));
    assert!(
        !success(dax, &json!({ "config": config }), None)["dax"]
            .as_str()
            .unwrap()
            .contains("DEFINE")
    );
    let schema = schema_value();
    assert!(
        run_rewrite(
            "EVALUATE TREATAS(@Types, 'Account'[Account Type])",
            &json!({ "config": config }),
            Some(&schema)
        )["dax"]
            .is_null()
    );
}

#[test]
fn ignore_hints_and_reserved_names() {
    let dax = concat!(
        "EVALUATE\n",
        "-- @dax-interact: ignore-filters\n",
        "VAR __ix_f1 = [Trend start month]\n",
        r#"RETURN ROW("Sales", [Net sales EUR])"#
    );
    let result = success(
        dax,
        &json!({
            "filters": [{ "kind": "blank", "column": account_type_field(), "operator": "isBlank" }]
        }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("VAR __ix_f1 = [Trend start month]"));
    assert!(out.contains("VAR __ix_f2 = FILTER("));
}

#[test]
fn add_columns_sort_uses_source_inside_cap() {
    let dax = r#"EVALUATE ADDCOLUMNS(TOPN(10, 'Invoices', 'Invoices'[Billing Date], ASC), "Sales", [Invoice line sales EUR])"#;
    let result = success(
        dax,
        &json!({ "orderBy": [{ "alias": "Sales", "direction": "desc" }] }),
        None,
    );
    let out = result["dax"].as_str().unwrap();
    assert!(out.contains("TOPN(10, 'Invoices', [Invoice line sales EUR], DESC)"));
    assert!(out.ends_with("ORDER BY [Sales] DESC"));
}

#[test]
fn invalid_inputs_omit_dax_at_json_boundary() {
    let schema = schema_value();
    let bad = run_rewrite(
        KPI,
        &json!({
            "filters": [{
                "kind": "set",
                "column": account_type_field(),
                "values": [[1, 2]]
            }]
        }),
        Some(&schema),
    );
    assert_eq!("refused", bad["status"]);
    assert!(bad.get("dax").is_none());
    assert!(bad.get("highlightDax").is_none());

    let unknown_field = parse_json(&rewrite(KPI, r#"{"filtres":[]}"#, Some(&schema_json())));
    assert_eq!("refused", unknown_field["status"]);
    assert!(has_diag(&unknown_field, "DAXR1004_INVALID_REQUEST"));
    assert!(unknown_field.get("dax").is_none());
}

#[test]
fn syntax_diagnostics_use_dax_core_contract() {
    let schema = schema_value();
    let result = run_rewrite("EVALUATE ROW(", &account_request(), Some(&schema));
    assert_eq!("refused", result["status"]);
    let diag = diagnostics(&result)
        .iter()
        .find(|d| d["code"] == "DAXR1000_PARSE")
        .expect("DAXR1000_PARSE diagnostic");
    assert_eq!("error", diag["severity"]);
    assert_eq!(1, diag["span"]["line"]);
    assert!(diag["span"]["col"].as_u64().unwrap() >= 1);
    assert!(!diag["message"].as_str().unwrap_or_default().is_empty());
    assert!(!diag["fixHint"].as_str().unwrap_or_default().is_empty());
    // Ensure parser tree nodes are accessible too.
    let tree = parse_query_ok(KPI);
    let root = tree.root().unwrap();
    assert!(
        tree.children(root)
            .iter()
            .filter_map(|c| c.node())
            .any(|n| tree.nodes[n.index()].kind == NodeKind::EvaluateStatement)
    );
}
