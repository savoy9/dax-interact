use dax_interact_core::{
    PreparedQueryRegistry, analyze_query, check_failed, diff_schema, request_fields, rewrite,
};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, env, fs, process::ExitCode, time::Instant};

mod explain;
mod project;
mod schema;

const USAGE: &str = "Usage: dax-interact check [PATH] [--config FILE] [--schema FILE] [--strict] [--json]
       dax-interact init [--force]
       dax-interact rewrite|bench PATH [--request FILE] [--config FILE] [--schema FILE] [--json] [--iterations N]
       dax-interact explain CODE [--json]
       dax-interact schema import --tables FILE --columns FILE --relationships FILE --measures FILE --case-sensitive true|false [--output FILE]
       dax-interact schema diff OLD NEW PATH [--config FILE] [--strict] [--json]";

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<u8, String> {
    let mut args = env::args().skip(1);
    let command = args.next().ok_or(USAGE)?;
    let diff = match command.as_str() {
        "init" => return project::init(args),
        "explain" => return explain::run(args),
        "schema" => match args.next().as_deref() {
            Some("import") => return schema::import(args),
            Some("diff") => Some((args.next().ok_or(USAGE)?, args.next().ok_or(USAGE)?)),
            _ => return Err(USAGE.into()),
        },
        "check" | "rewrite" | "bench" => None,
        _ => return Err(USAGE.into()),
    };
    let checking = command == "check" || diff.is_some();
    let mut args = args.peekable();
    let path = if command == "check" {
        args.next_if(|arg| !arg.starts_with("--"))
    } else {
        let path = args.next().ok_or(USAGE)?;
        if let Some((old, new)) = &diff
            && [old, new, &path]
                .iter()
                .any(|p| p.is_empty() || p.starts_with("--"))
        {
            return Err(USAGE.into());
        }
        Some(path)
    };
    let mut options = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = match key.as_str() {
            "--json" => Some(String::new()),
            "--strict" if checking => Some(String::new()),
            "--config" => args.next(),
            "--schema" if diff.is_none() => args.next(),
            "--request" if !checking => args.next(),
            "--iterations" if command == "bench" => args.next(),
            _ => None,
        }
        .ok_or_else(|| format!("Invalid or incomplete option: {key}"))?;
        if options.contains_key(&key) {
            return Err(format!(
                "An item with the same key has already been added. Key: {key}"
            ));
        }
        options.insert(key, value);
    }

    let json = options.contains_key("--json");
    let document = |key: &str| options.get(key).map(|path| read_document(path)).transpose();
    let schema = document("--schema")?;
    let schema = schema.as_deref().map(RawValue::get);
    let config = document("--config")?;
    if checking {
        let config = config.as_deref().map(RawValue::get);
        let strict = options.contains_key("--strict");
        if let Some((old, new)) = diff {
            let paths = project::query_paths(path.as_deref().ok_or(USAGE)?, config.is_some())?;
            let (breaking, output) = diff_schema(
                &read(&old)?,
                &read(&new)?,
                paths
                    .into_iter()
                    .map(|path| read(&path).map(|dax| (path, dax)))
                    .collect::<Result<_, _>>()?,
                config,
                strict,
                json,
            )?;
            println!("{output}");
            return Ok(u8::from(breaking));
        }
        return check(path.as_deref(), config, schema, json, strict);
    }

    let path = path.ok_or(USAGE)?;
    let file = options.get("--request").ok_or("--request is required.")?;
    let mut request = request_fields(&read(file)?).map_err(|e| format!("{file}: {e}"))?;
    let embedded = request.remove("config").filter(|v| v.get() != "null");
    if config.is_some() && embedded.is_some() {
        return Err("Supply config only once.".into());
    }
    let config = config.or(embedded);
    let dax = read(&path)?;
    if command == "bench" {
        let iterations = options
            .get("--iterations")
            .map_or("1000", String::as_str)
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("Expected a positive iteration count.")?;
        let request = serde_json::to_string(&request).map_err(|e| e.to_string())?;
        return bench(
            &dax,
            &request,
            config.as_deref().map(RawValue::get),
            schema,
            iterations as usize,
        );
    }
    if let Some(config) = config {
        request.insert("config".into(), config);
    }
    let request = serde_json::to_string(&request).map_err(|e| e.to_string())?;
    let result = decode(&rewrite(&dax, &request, schema))?;
    if json {
        println!("{result}");
    } else {
        diagnostics(&result);
        if let Some(query) = result["dax"].as_str() {
            println!("{query}");
        }
        if let Some(query) = result["highlightDax"].as_str() {
            println!("-- Highlight query\n{query}");
        }
    }
    Ok(u8::from(result["status"] == "refused"))
}

fn read(path: &str) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("File not found: {path}"),
        _ => format!("{path}: {e}"),
    })?;
    // File.ReadAllText defaults to UTF-8 and replaces malformed sequences, even after a BOM.
    Ok(match bytes.as_slice() {
        [0xff, 0xfe, 0, 0, rest @ ..] | [0, 0, 0xfe, 0xff, rest @ ..] => {
            let decode = if bytes[0] == 0xff {
                u32::from_le_bytes
            } else {
                u32::from_be_bytes
            };
            rest.chunks(4)
                .map(|chunk| {
                    chunk
                        .try_into()
                        .ok()
                        .map(decode)
                        .and_then(char::from_u32)
                        .unwrap_or(char::REPLACEMENT_CHARACTER)
                })
                .collect()
        }
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            let decode = if bytes[0] == 0xff {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            };
            let (units, trailing) = rest.as_chunks::<2>();
            char::decode_utf16(units.iter().copied().map(decode))
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .chain((!trailing.is_empty()).then_some(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        _ => String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
            .into_owned(),
    })
}

fn read_document(path: &str) -> Result<Box<RawValue>, String> {
    serde_json::from_str::<Option<Box<RawValue>>>(&read(path)?)
        .map_err(|e| format!("{path}: {e}"))?
        .ok_or_else(|| format!("Empty document: {path}"))
}

fn decode(raw: &str) -> Result<Value, String> {
    let result: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    // The JSON API reports contract errors as refusals; CLI input errors exit 2.
    let first = &result["diagnostics"][0];
    if first["code"] == "DAXR1004_INVALID_REQUEST" {
        return Err(format!(
            "{} (dax-interact explain DAXR1004_INVALID_REQUEST)",
            first["message"].as_str().unwrap()
        ));
    }
    Ok(result)
}

fn diagnostics(result: &Value) {
    for diagnostic in result["diagnostics"].as_array().unwrap() {
        let span = &diagnostic["span"];
        let code = diagnostic["code"].as_str().unwrap();
        eprintln!(
            "{}:{} {} {code}: {} {} (dax-interact explain {code})",
            span["line"],
            span["col"],
            diagnostic["severity"].as_str().unwrap(),
            diagnostic["message"].as_str().unwrap(),
            diagnostic["fixHint"].as_str().unwrap()
        );
    }
}

fn check(
    path: Option<&str>,
    config: Option<&str>,
    schema: Option<&str>,
    json: bool,
    strict: bool,
) -> Result<u8, String> {
    let queries = project::queries(path, config.is_some())?;
    let mut schemas = BTreeMap::new();
    let mut results = Vec::new();
    let mut failed = false;
    for query in queries {
        let path = query.path;
        let schema = match (schema, query.schema) {
            (None, Some(file)) => {
                if !schemas.contains_key(&file) {
                    schemas.insert(file.clone(), read(&file)?);
                }
                Some(schemas[&file].as_str())
            }
            _ => schema,
        };
        let config = config.or(query.config.as_deref());
        let analysis = decode(&analyze_query(&read(&path)?, config, schema))?;
        failed |= check_failed(&analysis, strict || query.strict);
        results.push(json!({"path":path,"analysis":analysis}));
    }
    if json {
        println!("{}", Value::Array(results));
    } else {
        for item in results {
            let analysis = &item["analysis"];
            let flag = |name: &str| {
                if analysis["capabilities"][name] == true {
                    "True"
                } else {
                    "False"
                }
            };
            println!(
                "{}: {} Capabilities {{ CrossFilter = {}, SingleQueryHighlight = {}, DynamicSort = {}, TopNPaging = {} }}",
                item["path"].as_str().unwrap(),
                analysis["tier"].as_str().unwrap(),
                flag("crossFilter"),
                flag("singleQueryHighlight"),
                flag("dynamicSort"),
                flag("topNPaging")
            );
            diagnostics(analysis);
        }
    }
    Ok(u8::from(failed))
}

fn bench(
    dax: &str,
    request: &str,
    config: Option<&str>,
    schema: Option<&str>,
    iterations: usize,
) -> Result<u8, String> {
    let registry = PreparedQueryRegistry::default();
    let prepared = decode(&registry.prepare_query(Some(dax), config, schema))?;
    let handle = prepared["handle"].as_i64().unwrap() as i32;
    let rewrite = registry.bind_request(handle, request)?;
    let mut times = Vec::with_capacity(iterations);
    for i in 0..iterations + 50 {
        let start = Instant::now();
        let result = rewrite();
        if result["status"] == "refused" {
            diagnostics(&result);
            return Ok(1);
        }
        if i >= 50 {
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    times.sort_unstable_by(f64::total_cmp);
    let percentile = |p: f64| times[(iterations as f64 * p).ceil() as usize - 1];
    println!(
        "{}",
        json!({
            "prepareMs": prepared["metrics"]["prepareMs"],
            "iterations": iterations,
            "p50Ms": percentile(0.50),
            "p95Ms": percentile(0.95),
            "meanMs": times.iter().sum::<f64>() / iterations as f64,
        })
    );
    Ok(0)
}
