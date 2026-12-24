use serde_json::{Value, json};
use std::{env, fs, path::Path, process::Command};

const FIXTURES: &str = "../dax-interact-core/tests/fixtures";

fn run(dir: &Path, args: &[&str], exit: i32) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_dax-interact"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{args:?}: {stdout} {stderr}"
    );
    (stdout, stderr)
}

fn json_output(args: &[&str], exit: i32) -> Value {
    let (stdout, stderr) = run(Path::new(FIXTURES), args, exit);
    assert!(stderr.is_empty(), "{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

#[test]
fn init_matches_models_directories_using_platform_casing() {
    let dir = env::temp_dir().join(format!("dax-init-case-{}", std::process::id()));
    fs::create_dir_all(dir.join("Models")).unwrap();
    let path = "Models/stock.json";
    fs::copy(Path::new(FIXTURES).join("schema.json"), dir.join(path)).unwrap();
    let (report, _) = run(&dir, &["init"], 0);
    let project: Value =
        serde_json::from_slice(&fs::read(dir.join("dax-interact.config.json")).unwrap()).unwrap();
    if cfg!(windows) {
        assert_eq!(project["models"][path]["schema"], path);
        assert!(report.contains("Named model: Models/stock.json"));
    } else {
        assert!(project.get("models").is_none());
        assert!(!report.contains(path));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn init_discovers_local_inputs_without_assigning_models_or_overwriting_settings() {
    let dir = env::temp_dir().join(format!("dax-init-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let config = dir.join("dax-interact.config.json");
    let app = dir.join("app.ts");
    fs::write(&app, "const query = 'EVALUATE @Missing';").unwrap();
    let (empty, _) = run(&dir, &["init"], 0);
    assert!(empty.contains("No .dax") && empty.contains("No model snapshot"));
    assert!(run(&dir, &["check"], 2).1.contains("No .dax"));

    let settings = r#"{"strict":true}"#;
    fs::write(&config, settings).unwrap();
    for args in [
        &["init"][..],
        &["init", "--force", "--force"],
        &["init", "--unknown"],
    ] {
        assert!(run(&dir, args, 2).0.is_empty());
        assert_eq!(fs::read_to_string(&config).unwrap(), settings);
    }
    let dax = r#"EVALUATE ROW("Value", 1)"#;
    fs::write(dir.join("q.dax"), dax).unwrap();
    fs::copy(
        Path::new(FIXTURES).join("schema.json"),
        dir.join("schema.json"),
    )
    .unwrap();
    let force = ["init", "--force"];
    let (simple, _) = run(&dir, &force, 0);
    assert!(simple.contains("Named model: schema.json"));
    let raw = fs::read_to_string(&config).unwrap();
    let resolved =
        dax_interact_core::resolve_project(&raw, &["q.dax".into()], false, cfg!(windows)).unwrap();
    assert!(resolved[0].schema.is_none() && resolved[0].config.is_none());
    assert_eq!(run(&dir, &force, 0).0, simple);
    assert_eq!(fs::read_to_string(&config).unwrap(), raw);
    run(&dir, &["check"], 0);

    for folder in [
        "models",
        "queries",
        "queries/node_modules",
        ".schema/models/id",
    ] {
        fs::create_dir_all(dir.join(folder)).unwrap();
    }
    fs::copy(dir.join("schema.json"), dir.join("models/other.json")).unwrap();
    fs::write(dir.join("models/bad.json"), [0xff]).unwrap();
    fs::write(dir.join("models/incomplete.json"), "{}").unwrap();
    fs::write(dir.join(".schema/models/id/model.sqlite"), "not opened").unwrap();
    fs::write(dir.join("queries/b.dax"), dax).unwrap();
    fs::write(
        dir.join("queries/node_modules/ignored.dax"),
        "EVALUATE @Missing",
    )
    .unwrap();
    let (multi, _) = run(&dir, &force, 0);
    assert!(
        multi.contains("Skipped models/bad.json: expected UTF-8\nSkipped models/incomplete.json")
    );
    assert!(multi.contains("Query: q.dax\nQuery: queries/b.dax") && !multi.contains("ignored"));
    assert!(
        multi.contains("Skipped models/incomplete.json")
            && multi.contains("schema import --catalog")
    );
    let raw = fs::read_to_string(&config).unwrap();
    let project: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        project["models"],
        json!({
            "schema.json": {"schema": "schema.json"},
            "models/other.json": {"schema": "models/other.json"}
        })
    );
    assert!(project.get("schema").is_none() && project.get("queries").is_none());
    let result: Value = serde_json::from_str(&run(&dir, &["check", "--json"], 0).0).unwrap();
    assert_eq!(result.as_array().unwrap().len(), 2);
    assert_eq!(
        fs::read_to_string(&app).unwrap(),
        "const query = 'EVALUATE @Missing';"
    );
    assert_eq!(fs::read_to_string(dir.join("q.dax")).unwrap(), dax);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn schema_import_validates_before_replacing_a_snapshot() {
    let dir = env::temp_dir().join(format!("dax-import-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let args = [
        "schema",
        "import",
        "--tables",
        "tables",
        "--columns",
        "columns",
        "--relationships",
        "relationships",
        "--measures",
        "measures",
        "--output",
        "schema.json",
        "--case-sensitive",
        "false",
    ];
    let (out, err) = run(&dir, &args[..12], 2);
    assert!(out.is_empty() && err.contains(r#"EVALUATE ROW("Insensitive", "a" = "A")"#));
    fs::write(
        dir.join("tables"),
        r#"[{"Name":"T","IsHidden":false,"CalculationGroupPrecedence":null}]"#,
    )
    .unwrap();
    fs::write(dir.join("columns"), r#"[{"Table":"T","Name":"N","DataType":"Integer","SortByColumn":null,"IsKey":true,"IsHidden":false}]"#).unwrap();
    fs::write(dir.join("relationships"), "[]").unwrap();
    fs::write(dir.join("measures"), "[]").unwrap();
    fs::write(dir.join("schema.json"), "old").unwrap();
    assert_eq!(run(&dir, &args, 0), (String::new(), String::new()));
    let snapshot = fs::read_to_string(dir.join("schema.json")).unwrap();
    let schema: Value = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(schema["caseSensitive"], false);
    assert_eq!(schema["columns"][0]["dataType"], "int64");
    fs::write(dir.join("query.dax"), "EVALUATE VALUES('T'[N])").unwrap();
    run(&dir, &["check", "query.dax", "--schema", "schema.json"], 0);
    for bad in [
        r#"{"truncated":true,"truncated":false,"rows":[]}"#,
        r#"{"table":{"rows":[],"error":{"category":"overflow"}}}"#,
        r#"[{"Table":"Missing","Name":"M"}]"#,
        r#"[{"Table":"T","Name":"M"},{"Table":"T","Name":"m"}]"#,
        r#"{"rows":[{"Table":"T","Name":"M"}],"totalRows":2}"#,
        r#"{"rows":["#,
    ] {
        fs::write(dir.join("measures"), bad).unwrap();
        assert!(run(&dir, &args, 2).0.is_empty());
        assert_eq!(
            fs::read_to_string(dir.join("schema.json")).unwrap(),
            snapshot
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn explain_accepts_a_code_without_a_query_and_rejects_unknown_codes() {
    let code = "DAXR1002_UNKNOWN_REFERENCE";
    let (text, err) = run(Path::new(FIXTURES), &["explain", code], 0);
    assert!(err.is_empty());
    let entry = json_output(&["explain", "DAXR1002", "--json"], 0);
    assert_eq!(entry["code"], code);
    for key in ["severity", "cause", "fix", "escapeHatch"] {
        assert!(text.contains(entry[key].as_str().unwrap()));
    }
    assert!(text.contains(entry["example"]["dax"].as_str().unwrap()));
    let (out, err) = run(Path::new(FIXTURES), &["explain", "DAXR1002_WRONG"], 2);
    assert!(out.is_empty() && err.contains("Unknown diagnostic code: DAXR1002_WRONG"));
    run(Path::new(FIXTURES), &["explain"], 2);
    run(Path::new(FIXTURES), &["explain", code, "--strict"], 2);
}

#[test]
fn schema_diff_reports_changed_objects_and_only_changed_queries() {
    let dir = env::temp_dir().join(format!("dax-diff-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let old = json!({
        "tables":[{"name":"T"}, {"name":"U"}],
        "columns":[{"table":"T","name":"K"}, {"table":"T","name":"X","dataType":"int64"}],
        "measures":[{"table":"T","name":"M"}], "relationships":[], "caseSensitive":false
    });
    let new = json!({
        "tables":[{"name":"U"}, {"name":"T"}, {"name":"V"}],
        "columns":[{"table":"T","name":"X","dataType":"double"}, {"table":"T","name":"K"}],
        "measures":[], "relationships":[], "caseSensitive":true
    });
    fs::write(dir.join("old"), old.to_string()).unwrap();
    fs::write(dir.join("new"), new.to_string()).unwrap();
    let args = ["schema", "diff", "old", "new", ".", "--json"];
    assert!(run(&dir, &args, 2).0.is_empty());
    fs::create_dir(dir.join("sub")).unwrap();
    let sales = Path::new(".").join("sub").join("sales.dax");
    fs::write(dir.join(&sales), r#"EVALUATE ROW("Sales", [M])"#).unwrap();
    fs::write(dir.join("same.dax"), "EVALUATE VALUES('T'[K])").unwrap();
    fs::write(dir.join("invalid.dax"), "EVALUATE (").unwrap();
    fs::write(
        dir.join("already.dax"),
        r#"EVALUATE ROW("N", [Missing] + [M])"#,
    )
    .unwrap();
    let (out, err) = run(&dir, &args, 1);
    assert!(err.is_empty());
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["breaking"], true);
    assert_eq!(report["objects"].as_array().unwrap().len(), 4);
    assert_eq!(report["objects"][0]["kind"], "model");
    assert_eq!(report["objects"][1]["new"], new["tables"][2]);
    assert_eq!(
        report["objects"][2],
        json!({
            "kind":"column", "change":"modified", "old":old["columns"][1], "new":new["columns"][0]
        })
    );
    assert_eq!(
        report["objects"][3],
        json!({
            "kind":"measure", "change":"removed", "old":old["measures"][0], "new":null
        })
    );
    let queries = report["queries"].as_array().unwrap();
    assert_eq!(queries.len(), 2);
    assert_eq!(queries[0]["breaking"], false);
    assert_eq!(queries[0]["old"]["tier"], "Incompatible");
    assert_eq!(queries[1]["breaking"], true);
    assert_eq!(queries[1]["old"]["tier"], "Canonical");
    assert_eq!(queries[1]["new"]["tier"], "Incompatible");
    assert_eq!(
        queries[1]["new"]["diagnostics"][0]["code"],
        "DAXR1002_UNKNOWN_REFERENCE"
    );
    let (text, _) = run(&dir, &args[..5], 1);
    assert!(text.contains("removed measure") && text.contains("DAXR1002_UNKNOWN_REFERENCE"));
    assert!(text.contains(&format!(
        "BREAK {}: Canonical -> Incompatible",
        sales.display()
    )));
    let (fixed, _) = run(&dir, &["schema", "diff", "new", "old", "."], 0);
    assert!(fixed.contains("Incompatible -> Canonical"));
    fs::write(dir.join("new"), "{}").unwrap();
    assert!(run(&dir, &args, 2).0.is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn schema_diff_flags_a_weaker_supported_tier_with_a_single_query_config() {
    let dir = env::temp_dir().join(format!("dax-tier-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut schema = json!({
        "tables":[{"name":"T"}, {"name":"U"}], "relationships":[],
        "columns":[{"table":"T","name":"K"}, {"table":"T","name":"Flag"}],
        "measures":[{"table":"T","name":"Amount"}]
    });
    fs::write(dir.join("old"), schema.to_string()).unwrap();
    schema["measures"][0]["table"] = json!("U");
    fs::write(dir.join("new"), schema.to_string()).unwrap();
    fs::write(
        dir.join("config"),
        r#"{"parameters":{"N":{"kind":"scalar"}}}"#,
    )
    .unwrap();
    fs::write(dir.join("query.dax"), r#"DEFINE VAR n = @N
EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[K], "V", CALCULATE([Amount], 'T'[Flag] = "a")), 'T'[Flag] IN { "a", "b" }), NOT ISBLANK([V]))"#).unwrap();
    for snapshot in ["old", "new"] {
        run(
            &dir,
            &[
                "check",
                "query.dax",
                "--schema",
                snapshot,
                "--config",
                "config",
            ],
            0,
        );
    }
    let (text, _) = run(
        &dir,
        &[
            "schema",
            "diff",
            "old",
            "new",
            "query.dax",
            "--config",
            "config",
        ],
        1,
    );
    assert!(
        text.contains("BREAK query.dax: Hybrid -> Parameterized"),
        "{text}"
    );
    run(
        &dir,
        &["schema", "diff", "old", "new", ".", "--config", "config"],
        2,
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_separates_text_diagnostics_and_applies_strict_only_to_warnings() {
    let (stdout, stderr) = run(Path::new(FIXTURES), &["check", "invoice-lines.dax"], 0);
    assert_eq!(
        stdout.trim_end(),
        "invoice-lines.dax: Canonical Capabilities { CrossFilter = True, SingleQueryHighlight = False, DynamicSort = True, TopNPaging = False }"
    );
    assert!(stderr.starts_with("1:1 warning DAXR3001_SCHEMA_UNAVAILABLE: Using syntax-only analysis. Supply a model schema for relationship propagation."));
    assert!(stderr.contains("dax-interact explain DAXR3001_SCHEMA_UNAVAILABLE"));
    let result = json_output(&["check", "invoice-lines.dax", "--strict", "--json"], 1);
    assert_eq!(result[0]["path"], "invoice-lines.dax");
    let warning = &result[0]["analysis"]["diagnostics"][0];
    assert_eq!(warning["code"], "DAXR3001_SCHEMA_UNAVAILABLE");
    assert_eq!(warning["severity"], "warning");
    assert_eq!(warning["span"]["line"], 1);
    assert!(warning["fixHint"].is_string());
    let result = json_output(
        &[
            "check",
            "invoice-lines.dax",
            "--strict",
            "--json",
            "--schema",
            "schema.json",
            "--config",
            "empty-config.json",
        ],
        0,
    );
    assert_eq!(
        result[0]["analysis"]["capabilities"]["singleQueryHighlight"],
        true
    );
}

#[test]
fn check_project_binds_typed_defaults_and_keeps_explicit_file_precedence() {
    let dir = env::temp_dir().join(format!("dax-project-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("dax-interact.config.json"),
        r#"{
            "include":["active.dax"],
            "parameters":{"Types":{"kind":"filterValues","column":{"table":"T","column":"Type"},
                "onEmpty":"useDefault","default":["Retail"]}},
            "queries":{"active.dax":{"parameters":{"Limit":{"kind":"scalar","default":5}}}}
        }"#,
    )
    .unwrap();
    fs::write(
        dir.join("active.dax"),
        r#"EVALUATE CALCULATETABLE(ROW("N", @Limit), TREATAS(@Types, 'T'[Type]))"#,
    )
    .unwrap();
    fs::write(dir.join("ignored.dax"), "EVALUATE @Missing").unwrap();
    let (out, _) = run(&dir, &["check", "--json"], 0);
    let rows: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["path"], dir.join("active.dax").to_str().unwrap());
    run(&dir, &["check", "ignored.dax"], 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_recurses_in_ordinal_order_and_reports_incompatible_queries() {
    let dir = env::temp_dir().join(format!("dax-check-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(dir.join("A")).unwrap();
    run(&dir, &["check", "."], 2);
    fs::write(dir.join("z.dax"), "EVALUATE (").unwrap();
    fs::write(dir.join("ignore.txt"), "not DAX").unwrap();
    fs::copy(
        Path::new(FIXTURES).join("invoice-lines.dax"),
        dir.join("A/first.dax"),
    )
    .unwrap();
    let (out, err) = run(&dir, &["check", ".", "--json"], 1);
    fs::remove_dir_all(dir).unwrap();
    assert!(err.is_empty());
    let result: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(result.as_array().unwrap().len(), 2);
    assert_eq!(
        result[0]["path"],
        Path::new(".").join("A").join("first.dax").to_str().unwrap()
    );
    assert_eq!(result[1]["analysis"]["tier"], "Incompatible");
    assert!(
        result[1]["analysis"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == "error")
    );
}

#[test]
#[cfg(any(unix, windows))]
fn check_follows_each_directory_alias_but_not_ancestor_cycles() {
    fn link(target: &Path, alias: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, alias).unwrap();
        #[cfg(windows)]
        assert!(
            Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(alias)
                .arg(target)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let dir = env::temp_dir().join(format!("dax-links-{}", std::process::id()));
    let queries = dir.join("queries");
    let other = dir.join("other");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&queries).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(queries.join("good.dax"), "EVALUATE ROW(\"N\", 1)").unwrap();
    fs::write(other.join("bad.dax"), "EVALUATE (").unwrap();
    link(&other, &queries.join("z"));
    link(&other, &queries.join("a"));
    link(&queries, &other.join("back"));
    let (out, _) = run(&dir, &["check", "queries", "--json"], 1);
    fs::remove_dir_all(dir).unwrap();
    let results: Value = serde_json::from_str(&out).unwrap();
    let paths: Vec<_> = results
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    assert_eq!(
        paths,
        ["queries/a/bad.dax", "queries/good.dax", "queries/z/bad.dax"]
    );
}

#[test]
fn rewrite_returns_dax_strategy_and_metrics_or_refusal_without_dax() {
    let result = json_output(
        &[
            "rewrite",
            "invoice-lines.dax",
            "--request",
            "sort.json",
            "--schema",
            "schema.json",
            "--config",
            "empty-config.json",
            "--json",
        ],
        0,
    );
    assert_eq!(result["status"], "ok");
    assert_eq!(result["appliedStrategy"]["usedSchema"], true);
    assert!(
        result["dax"]
            .as_str()
            .unwrap()
            .contains("ORDER BY [Sales] DESC, [RowId] ASC")
    );
    assert!(result["metrics"]["rewriteMs"].is_number());
    assert!(result["stateHash"].is_string());
    let result = json_output(
        &[
            "rewrite",
            "invoice-kpis.dax",
            "--request",
            "sort.json",
            "--schema",
            "schema.json",
            "--json",
        ],
        1,
    );
    assert_eq!(result["status"], "refused");
    assert!(result.get("dax").is_none());
    assert_eq!(result["diagnostics"][0]["severity"], "error");
    assert_eq!(result["diagnostics"][0]["code"], "DAXR2030_SORT");
}

#[test]
fn text_rewrite_labels_the_second_query_and_reads_bom_encoded_files() {
    let dir = env::temp_dir().join(format!("dax-highlight-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let query = fs::read_to_string(Path::new(FIXTURES).join("invoice-lines.dax")).unwrap();
    let utf16: Vec<_> = format!("\u{feff}{query}")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(dir.join("query.dax"), utf16).unwrap();
    let request = "\u{feff}".to_owned()
        + r#"{"highlightMode":"dualQuery","highlightOutputs":[{"name":"Sales"}],"highlights":[{"kind":"set","column":{"table":"Account","column":"Account Type"},"values":["Key Account"]}]}"#;
    let utf32: Vec<_> = request
        .chars()
        .flat_map(|c| (c as u32).to_be_bytes())
        .collect();
    fs::write(dir.join("request.json"), utf32).unwrap();
    let (out, _) = run(
        &dir,
        &["rewrite", "query.dax", "--request", "request.json"],
        0,
    );
    fs::remove_dir_all(dir).unwrap();
    let (baseline, highlight) = out.split_once("-- Highlight query\n").unwrap();
    assert!(!baseline.contains("\"Key Account\""));
    assert!(highlight.contains("\"Key Account\""));
}

#[test]
fn malformed_text_uses_replacement_characters_not_a_legacy_codepage() {
    let dir = env::temp_dir().join(format!("dax-decoding-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("request.json"), "{}").unwrap();
    let query = "EVALUATE ROW(\"N\", 1) // caf";
    let mut utf16: Vec<_> = format!("\u{feff}{query}")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    utf16.extend([0x00, 0xd8]);
    let mut utf32: Vec<_> = format!("\u{feff}{query}")
        .chars()
        .flat_map(|c| (c as u32).to_be_bytes())
        .collect();
    utf32.push(0);
    for bytes in [[query.as_bytes(), &[0xe9]].concat(), utf16, utf32] {
        fs::write(dir.join("query.dax"), bytes).unwrap();
        let (out, _) = run(
            &dir,
            &[
                "rewrite",
                "query.dax",
                "--request",
                "request.json",
                "--json",
            ],
            0,
        );
        let result: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(result["dax"], format!("{query}\u{fffd}"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn request_checks_discarded_fields_before_using_the_last_value() {
    let dir = env::temp_dir().join(format!("dax-duplicates-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("query.dax"), "EVALUATE ROW(\"N\", 1)").unwrap();
    for request in [
        r#"{"filters":false,"filters":[]}"#,
        r#"{"config":{"parameters":1},"config":{}}"#,
    ] {
        fs::write(dir.join("request.json"), request).unwrap();
        for command in ["rewrite", "bench"] {
            let (out, err) = run(
                &dir,
                &[command, "query.dax", "--request", "request.json", "--json"],
                2,
            );
            assert!(out.is_empty() && err.contains("request.json"));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn embedded_config_is_used_once_and_numeric_spelling_survives() {
    let dir = env::temp_dir().join(format!("dax-request-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("query.dax"), "\u{feff}EVALUATE ROW(\"N\", @N)").unwrap();
    fs::write(
        dir.join("request.json"),
        r#"{"config":{"parameters":{"N":{"kind":"scalar","default":0}}},"parameters":{"N":1},"parameters":{"N":2E3}}"#,
    )
    .unwrap();
    let (out, err) = run(
        &dir,
        &["rewrite", "query.dax", "--request", "request.json"],
        0,
    );
    assert_eq!(out.trim_end(), r#"EVALUATE ROW("N", 2E3)"#);
    assert!(err.contains("DAXR3001_SCHEMA_UNAVAILABLE"));
    let (out, _) = run(
        &dir,
        &[
            "bench",
            "query.dax",
            "--request",
            "request.json",
            "--iterations",
            "1",
        ],
        0,
    );
    let stats: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(stats["p50Ms"], stats["meanMs"]);
    let (_, err) = run(
        &dir,
        &[
            "rewrite",
            "query.dax",
            "--request",
            "request.json",
            "--config",
            "request.json",
        ],
        2,
    );
    assert!(err.contains("Supply config only once."));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bench_reports_warm_samples_and_prints_refusals_to_stderr_even_with_json() {
    let stats = json_output(
        &[
            "bench",
            "04-round-2.dax",
            "--request",
            "request.json",
            "--schema",
            "schema.json",
            "--iterations",
            "3",
            "--json",
        ],
        0,
    );
    assert_eq!(stats["iterations"], json!(3));
    assert_eq!(stats.as_object().unwrap().len(), 5);
    for key in ["prepareMs", "p50Ms", "p95Ms", "meanMs"] {
        assert!(stats[key].as_f64().unwrap() >= 0.0);
    }
    assert!(stats["p50Ms"].as_f64() <= stats["p95Ms"].as_f64());
    let (out, err) = run(
        Path::new(FIXTURES),
        &[
            "bench",
            "invoice-kpis.dax",
            "--request",
            "sort.json",
            "--schema",
            "schema.json",
            "--json",
        ],
        1,
    );
    assert!(out.is_empty());
    assert!(err.contains("3:5 error DAXR2030_SORT"));
}

#[test]
fn usage_io_and_invalid_documents_exit_two_without_stdout() {
    let cases: &[&[&str]] = &[
        &[],
        &["noop", "."],
        &["check", "missing.dax"],
        &["check", ".", "--config", "empty-config.json"],
        &["check", ".", "--request", "request.json"],
        &["check", ".", "--json", "--json"],
        &["check", ".", "--schema"],
        &["check", "invoice-lines.dax", "--schema", "sort.json"],
        &["rewrite", "invoice-lines.dax"],
        &[
            "rewrite",
            "invoice-lines.dax",
            "--strict",
            "--request",
            "sort.json",
        ],
        &[
            "rewrite",
            "invoice-lines.dax",
            "--request",
            "invoice-lines.dax",
        ],
        &["rewrite", "invoice-lines.dax", "--request", "schema.json"],
        &["bench", "invoice-lines.dax", "--request", "schema.json"],
        &[
            "bench",
            "invoice-lines.dax",
            "--request",
            "sort.json",
            "--iterations",
            "0",
        ],
        &[
            "bench",
            "invoice-lines.dax",
            "--request",
            "sort.json",
            "--iterations",
            "2147483648",
        ],
    ];
    for args in cases {
        let (out, err) = run(Path::new(FIXTURES), args, 2);
        assert!(out.is_empty() && !err.is_empty(), "{args:?}");
    }
}
