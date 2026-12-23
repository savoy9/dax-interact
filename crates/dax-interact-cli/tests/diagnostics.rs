use dax_interact_core::{
    PreparedQueryRegistry, analyze_query, build_slicer_query, rewrite, suggest_bindings,
};
use serde_json::Value;
use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

fn catalog() -> Vec<Value> {
    serde_json::from_str(include_str!("../src/diagnostics.json")).unwrap()
}

fn collect_codes(dir: &Path, codes: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_codes(&path, codes);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("rs" | "ts")) {
            let source = fs::read_to_string(path).unwrap();
            for word in source.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                if word.starts_with("DAXR")
                    && word.contains('_')
                    && word.as_bytes().get(4).is_some_and(u8::is_ascii_digit)
                {
                    codes.insert(word.to_owned());
                }
            }
        }
    }
}

#[test]
fn every_diagnostic_has_one_explanation() {
    let mut emitted = BTreeSet::new();
    for dir in [
        "../dax-interact-core/src",
        "../dax-interact-wasm/src",
        "src",
        "../../packages/dax-interact/src",
    ] {
        collect_codes(Path::new(dir), &mut emitted);
    }
    let mut ids = BTreeSet::new();
    let mut documented = BTreeSet::new();
    for entry in catalog() {
        let code = entry["code"].as_str().unwrap();
        assert!(
            ids.insert(code.split_once('_').unwrap().0.to_owned()),
            "duplicate ID: {code}"
        );
        for key in ["cause", "fix", "escapeHatch"] {
            assert!(
                !entry[key].as_str().unwrap().trim().is_empty(),
                "{code}: {key}"
            );
        }
        documented.insert(code.to_owned());
    }
    assert_eq!(emitted, documented);
}

fn exercise(example: &Value) -> Value {
    let dax = || example["dax"].as_str().unwrap();
    let config = example.get("config").map(Value::to_string);
    let schema = example.get("schema").map(Value::to_string);
    let raw = match example["operation"].as_str().unwrap() {
        "check" => analyze_query(dax(), config.as_deref(), schema.as_deref()),
        "suggestBindings" => suggest_bindings(dax(), config.as_deref(), schema.as_deref()),
        "rewritePrepared" => PreparedQueryRegistry::default().rewrite_prepared(
            example["handle"].as_i64().unwrap().try_into().unwrap(),
            &example["request"].to_string(),
        ),
        "rewrite" => {
            let mut request = example["request"].clone();
            if request["startAt"]["stateHash"] == "<current>" {
                let first: Value =
                    serde_json::from_str(&rewrite(dax(), "{}", schema.as_deref())).unwrap();
                request["startAt"]["stateHash"] = first["stateHash"].as_str().unwrap().into();
            }
            rewrite(dax(), &request.to_string(), schema.as_deref())
        }
        other => panic!("unsupported example operation: {other}"),
    };
    serde_json::from_str(&raw).unwrap()
}

#[test]
fn examples_still_emit_the_documented_code_and_severity() {
    for entry in catalog() {
        let result = exercise(&entry["example"]);
        let severity = entry["severity"].as_str().unwrap();
        let diagnostics = result["diagnostics"].as_array().unwrap();
        assert!(
            diagnostics
                .iter()
                .all(|d| d["severity"] != "error" || d["code"] == entry["code"]),
            "unrelated error in example for {}: {result}",
            entry["code"]
        );
        assert!(
            diagnostics.iter().any(|d| d["code"] == entry["code"]
                && severity.split(" or ").any(|s| d["severity"] == s)),
            "stale example for {}: {result}",
            entry["code"]
        );
    }
}

#[test]
fn missing_schema_warns_for_analysis_but_refuses_slicer_options() {
    let entry = catalog()
        .into_iter()
        .find(|entry| entry["code"] == "DAXR3001_SCHEMA_UNAVAILABLE")
        .unwrap();
    let analysis = exercise(&entry["example"]);
    let slicer: Value = serde_json::from_str(&build_slicer_query(
        r#"{"field":{"table":"T","column":"K"}}"#,
        None,
    ))
    .unwrap();
    assert_eq!(slicer["status"], "refused");
    for (result, severity) in [(analysis, "warning"), (slicer, "error")] {
        assert!(
            result["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == entry["code"] && d["severity"] == severity)
        );
        assert!(
            entry["severity"]
                .as_str()
                .unwrap()
                .split(" or ")
                .any(|s| s == severity)
        );
    }
}

#[test]
fn diagnostic_reference_is_current() {
    let mut doc = String::from(
        "# Diagnostic reference\n\n\
         Generated from the [CLI catalog](../crates/dax-interact-cli/src/diagnostics.json). \
         Run `dax-interact explain CODE` for one entry or add `--json` for structured data.\n\n\
         Examples show the operation and its inputs. `check` uses query analysis; `suggestBindings` \
         and `rewritePrepared` are engine operations. `<current>` means the stateHash from rewriting \
         the same query without startAt. Informational diagnostics alone never fail `check --strict`.\n",
    );
    for entry in catalog() {
        let text = |key: &str| entry[key].as_str().unwrap();
        writeln!(
            doc,
            "\n## {}\n\n**Severity:** {}\n\n{}",
            text("code"),
            text("severity"),
            text("cause")
        )
        .unwrap();
        let example = &entry["example"];
        writeln!(
            doc,
            "\n**Example** (`{}`)",
            example["operation"].as_str().unwrap()
        )
        .unwrap();
        for (key, value) in example.as_object().unwrap() {
            match key.as_str() {
                "operation" => continue,
                "dax" => writeln!(doc, "\n```dax\n{}\n```", value.as_str().unwrap()).unwrap(),
                _ => writeln!(doc, "\n`{key}`: `{value}`").unwrap(),
            }
        }
        writeln!(
            doc,
            "\n**Fix:** {}\n\n**Escape hatch:** {}",
            text("fix"),
            text("escapeHatch")
        )
        .unwrap();
    }
    let path = "../../docs/diagnostics.md";
    if std::env::var("UPDATE_DIAGNOSTICS").as_deref() == Ok("1") {
        fs::write(path, &doc).unwrap();
    }
    assert_eq!(fs::read_to_string(path).unwrap().replace("\r\n", "\n"), doc);
}
