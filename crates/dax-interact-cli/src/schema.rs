use std::{collections::BTreeMap, fs, io::Write, path::Path, process};

const CASE_HINT: &str = "--case-sensitive true|false is required. Confirm the model setting. Suggested probe (unverified on case-sensitive models): EVALUATE ROW(\"Insensitive\", \"a\" = \"A\")";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<u8, String> {
    if args.next().as_deref() != Some("import") {
        return Err(super::USAGE.into());
    }
    let mut options = BTreeMap::new();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--tables" | "--columns" | "--relationships" | "--measures" | "--case-sensitive"
            | "--output" => {}
            "--catalog" => return Err("SQLite catalogs require the Node CLI.".into()),
            _ => return Err(format!("Invalid option: {flag}")),
        }
        let value = args
            .next()
            .filter(|s| !s.is_empty() && !s.starts_with("--"))
            .ok_or_else(|| format!("Incomplete option: {flag}"))?;
        if options.insert(flag.clone(), value).is_some() {
            return Err(format!("Duplicate option: {flag}"));
        }
    }
    let case_sensitive = match options.get("--case-sensitive").map(String::as_str) {
        Some("true") => true,
        Some("false") => false,
        _ => return Err(CASE_HINT.into()),
    };
    let output = options.get("--output").map(Path::new);
    let target = match output {
        Some(path) if path.exists() => Some(
            path.canonicalize()
                .map_err(|e| format!("{}: {e}", path.display()))?,
        ),
        _ => None,
    };
    let read = |flag: &str| {
        let path = options
            .get(flag)
            .ok_or_else(|| format!("{flag} is required."))?;
        if let Some(target) = &target
            && Path::new(path)
                .canonicalize()
                .map_err(|e| format!("{path}: {e}"))?
                == *target
        {
            return Err("--output must not replace an input file.".into());
        }
        fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
    };
    let schema = dax_interact_core::import_schema(
        &read("--tables")?,
        &read("--columns")?,
        &read("--relationships")?,
        &read("--measures")?,
        case_sensitive,
    )?;
    if let Some(path) = output {
        publish(path, &schema).map_err(|e| format!("{}: {e}", path.display()))?;
    } else {
        std::io::stdout()
            .write_all(schema.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    Ok(0)
}

fn publish(path: &Path, schema: &str) -> std::io::Result<()> {
    let temp = path.with_file_name(format!(".dax-schema-{}.tmp", process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let result = file
        .write_all(schema.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        fs::remove_file(temp)?;
    }
    result
}
