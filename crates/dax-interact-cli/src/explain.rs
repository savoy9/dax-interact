use serde_json::Value;

const USAGE: &str = "Usage: dax-interact explain CODE [--json]";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<u8, String> {
    let code = args
        .next()
        .filter(|s| !s.is_empty() && !s.starts_with('-'))
        .ok_or(USAGE)?;
    let json = match args.next().as_deref() {
        None => false,
        Some("--json") if args.next().is_none() => true,
        _ => return Err(USAGE.into()),
    };
    let catalog: Vec<Value> =
        serde_json::from_str(include_str!("diagnostics.json")).expect("valid diagnostic catalog");
    let entry = catalog
        .iter()
        .find(|entry| {
            let name = entry["code"].as_str().unwrap();
            name == code || name.split_once('_').is_some_and(|(id, _)| id == code)
        })
        .ok_or_else(|| format!("Unknown diagnostic code: {code}"))?;
    if json {
        println!("{entry}");
    } else {
        let field = |key: &str| entry[key].as_str().unwrap();
        println!("{} ({})", field("code"), field("severity"));
        println!("Cause: {}", field("cause"));
        let example = &entry["example"];
        println!("Example ({}):", example["operation"].as_str().unwrap());
        for (key, value) in example.as_object().unwrap() {
            match key.as_str() {
                "operation" => continue,
                "dax" => println!("  {}", value.as_str().unwrap()),
                _ => println!("  {key}: {value}"),
            }
        }
        println!("Fix: {}", field("fix"));
        println!("Escape hatch: {}", field("escapeHatch"));
    }
    Ok(0)
}
