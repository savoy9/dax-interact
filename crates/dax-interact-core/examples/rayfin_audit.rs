//! Offline rewrite coverage, not an execution or numerical parity check.
use dax_interact_core::{PreparedQueryRegistry, check_failed};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::{env, fs};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn queries(root: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            queries(&path, files)?;
        } else if path.extension().is_some_and(|ext| ext == "dax") {
            files.push(path);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(
        args.next()
            .ok_or("Expected the Query Reduction directory")?,
    );
    let mut configs: BTreeMap<String, Value> = match args.next() {
        Some(path) => serde_json::from_str(&fs::read_to_string(path)?)?,
        None => BTreeMap::new(),
    };
    let mut files = vec![];
    queries(&root, &mut files)?;
    if files.len() != 199 {
        return Err(format!("Expected 199 queries; found {}", files.len()).into());
    }
    files.sort();
    let schema = include_str!("rayfin/adventure_works.json");
    let slicer = json!({"kind":"set","column":{"table":"DimDate","column":"YearMonth"},"values":["2013-12"]});
    let cross = json!({"kind":"set","column":{"table":"DimSalesTerritory","column":"SalesTerritoryCountry"},"values":["United States"]});
    let registry = PreparedQueryRegistry::new(1);
    let mut totals = BTreeMap::new();
    for file in files {
        let name = file
            .strip_prefix(&root)?
            .to_string_lossy()
            .replace('\\', "/");
        let dax = fs::read_to_string(&file)?;
        let config = configs.remove(&name).map(|value| value.to_string());
        for cfg in std::iter::once(None).chain(config.as_deref().map(Some)) {
            let plan: Value = serde_json::from_str(&registry.prepare_query(
                Some(dax.trim_start_matches('\u{feff}')),
                cfg,
                Some(schema),
            ))?;
            let handle = i32::try_from(
                plan["handle"]
                    .as_i64()
                    .ok_or_else(|| format!("{name}: {plan}"))?,
            )?;
            let analysis = &plan["analysis"];
            let rewrite = |request: Value| {
                registry
                    .bind_request(handle, &request.to_string())
                    .map(|run| run())
            };
            let check = if check_failed(analysis, false) {
                "incompatible"
            } else {
                "ok"
            };
            let month = rewrite(json!({"filters":[slicer]}))?;
            let country = rewrite(json!({"filters":[cross]}))?;
            let statuses = [
                ("check", check),
                (
                    "slicer",
                    month["status"].as_str().ok_or("Missing slicer status")?,
                ),
                (
                    "cross",
                    country["status"]
                        .as_str()
                        .ok_or("Missing cross-filter status")?,
                ),
            ];
            let pass = statuses.iter().all(|(_, s)| *s == "ok");
            if !pass && cfg.is_none() && config.is_some() {
                continue;
            }
            // Coverage is existential: at least one explicitly selected output.
            let mut highlight = "no-output";
            for column in analysis["outputColumns"]
                .as_array()
                .ok_or("Missing outputs")?
            {
                let reference = if column["ordinal"].is_number() {
                    json!({"ordinal":column["ordinal"]})
                } else {
                    json!({"name":column["name"]})
                };
                let result = rewrite(json!({"highlights":[cross],"highlightOutputs":[reference]}))?;
                if result["status"] == "refused" {
                    highlight = "refused";
                    continue;
                }
                highlight = match result["appliedStrategy"]["highlightMode"].as_str() {
                    Some("singleQuery") => "singleQuery",
                    Some("dualQuery") => "dualQuery",
                    other => {
                        return Err(
                            format!("{name}: unexpected highlight strategy {other:?}").into()
                        );
                    }
                };
                break;
            }
            let kind = if cfg.is_some() {
                "configured"
            } else {
                "automatic"
            };
            let outcome = if pass {
                "ok"
            } else if statuses.iter().any(|(_, s)| *s == "refused") {
                "refused"
            } else {
                "failed"
            };
            for (probe, status) in statuses
                .into_iter()
                .chain([("filtering", outcome), ("highlight", highlight)])
            {
                *totals
                    .entry(format!("{kind}.{probe}.{status}"))
                    .or_insert(0) += 1;
            }
            if !pass {
                eprintln!("{name}: {statuses:?}");
            }
            break;
        }
    }
    if let Some(path) = configs.keys().next() {
        return Err(format!("Configuration names an unknown corpus file: {path}").into());
    }
    println!("{}", serde_json::to_string_pretty(&totals)?);
    Ok(())
}
