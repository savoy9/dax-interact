use crate::{contracts, filters, key, model::Model, parameters};
use glob::{MatchOptions, Pattern};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

// Optional settings may be absent, but null must not silently inherit a value.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(de: D) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

type Parameters = BTreeMap<String, Value>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    #[serde(rename = "$schema", default, deserialize_with = "present")]
    _schema_uri: Option<String>,
    #[serde(default, deserialize_with = "present")]
    version: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    include: Option<Vec<String>>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    schema: Option<String>,
    #[serde(default)]
    models: BTreeMap<String, NamedModel>,
    #[serde(default)]
    strict: bool,
    #[serde(default)]
    parameters: Parameters,
    #[serde(default)]
    queries: BTreeMap<String, Settings>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedModel {
    schema: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default, deserialize_with = "present")]
    model: Option<String>,
    #[serde(default, deserialize_with = "present")]
    strict: Option<bool>,
    #[serde(default)]
    parameters: Parameters,
    #[serde(default, deserialize_with = "present")]
    bindings: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    targets: Option<Value>,
    #[serde(rename = "expectedOutputs", default, deserialize_with = "present")]
    expected_outputs: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct ProjectQuery {
    pub path: String,
    pub schema: Option<String>,
    pub strict: bool,
    // Keep parameter defaults in JSON text across the JS boundary.
    pub config: Option<String>,
}

/// Build a starter from local, project-relative paths. A snapshot's presence
/// never establishes which queries use it, even if there is only one.
/// A `None` snapshot marks a file that was read but was not valid UTF-8.
pub fn init_project(
    mut queries: Vec<String>,
    snapshots: BTreeMap<String, Option<String>>,
    mut catalogs: Vec<String>,
    windows: bool,
) -> Result<(String, String), String> {
    queries.sort();
    catalogs.sort();
    let mut project = json!({
        "version": 1,
        "include": ["**/*.dax"],
        "exclude": ["**/.git/**", "**/node_modules/**", "**/dist/**", "**/target/**"],
    });
    let mut lines = vec!["Created dax-interact.config.json".to_owned()];
    for path in &queries {
        lines.push(format!("Query: {path}"));
    }
    if queries.is_empty() {
        lines.push("No .dax files found. Add a query before running check.".into());
    }
    for (path, raw) in snapshots {
        let Some(raw) = raw else {
            lines.push(format!("Skipped {path}: expected UTF-8"));
            continue;
        };
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        match contracts::read_json(raw, "schema").and_then(|value| Model::new(&value)) {
            Ok(_) => {
                project["models"][&path] = json!({"schema": path});
                lines.push(format!("Named model: {path}"));
            }
            Err(error) => lines.push(format!("Skipped {path}: {error}")),
        }
    }
    for path in &catalogs {
        lines.push(format!("Rayfin catalog (not imported): {path}"));
    }
    if !catalogs.is_empty() {
        lines.push("Confirm case sensitivity, then use the Node CLI's schema import --catalog with --case-sensitive and --output.".into());
    } else if project.get("models").is_none() {
        lines.push("No model snapshot found. Supply a Model Schema or use schema import with saved INFO.VIEW results.".into());
    }
    lines.push("Syntax-only: set schema for a shared snapshot or assign models explicitly with queries.<pattern>.model.".into());
    lines.push("Declare required parameters and choose highlight outputs explicitly. Run dax-interact check.".into());

    let config = format!("{project:#}\n");
    // With no files, validate settings without requiring an include match.
    resolve_project(&config, &queries, queries.is_empty(), windows)?;
    Ok((config, lines.join("\n")))
}

fn field(value: &Value) -> bool {
    ["table", "column"]
        .iter()
        .all(|k| value[k].as_str().is_some_and(|s| !s.trim().is_empty()))
        && value.get("dataType").is_none_or(Value::is_string)
}

fn validate_binding(binding: &Value) -> Result<(), String> {
    contracts::validate_contract(binding, "binding")?;
    let kind = binding["kind"].as_str();
    if !matches!(
        kind,
        Some("scalar" | "filterValues" | "filterSlot" | "filterTable")
    ) || binding
        .get("onEmpty")
        .is_some_and(|v| !matches!(v.as_str(), Some("elide" | "error" | "useDefault")))
    {
        return Err("Invalid kind or onEmpty.".into());
    }
    let width = match (binding.get("column"), binding.get("columns")) {
        (Some(f), None) if field(f) => 1,
        (None, Some(Value::Array(fs)))
            if kind != Some("scalar") && !fs.is_empty() && fs.iter().all(field) =>
        {
            fs.len()
        }
        (None, None) if kind != Some("filterValues") => 0,
        _ => return Err("Invalid binding fields.".into()),
    };
    let scalar = |v: &Value| !v.is_array() && !v.is_object();
    match binding.get("default") {
        None => Ok(()),
        Some(v) if kind == Some("scalar") && scalar(v) => Ok(()),
        Some(Value::Array(rows))
            if kind != Some("scalar")
                && rows.iter().all(|row| {
                    row.as_array().map_or_else(
                        || width == 1 && scalar(row),
                        |tuple| width > 0 && tuple.len() == width && tuple.iter().all(scalar),
                    )
                }) =>
        {
            Ok(())
        }
        Some(v) if matches!(kind, Some("filterSlot" | "filterTable")) && v.is_object() => {
            contracts::validate_contract(v, "predicate")?;
            let fields = filters::fields(v);
            if fields.is_empty() || !fields.iter().all(field) {
                return Err("A predicate default requires valid fields.".into());
            }
            if parameters::empty(v) {
                return Ok(());
            }
            if width != 0 && width != fields.len() {
                return Err("Default predicate width must match the binding.".into());
            }
            filters::compile(&Model::new(&Value::Null)?, v, None, None)
                .map(|_| ())
                .map_err(|e| e.message)
        }
        _ => Err("Invalid binding default.".into()),
    }
}

fn validate_parameters(source: &str, values: &Parameters) -> Result<(), String> {
    let mut names = BTreeSet::new();
    for (name, binding) in values {
        if name.trim().is_empty() || !names.insert(key(name)) {
            return Err(format!("{source}: empty or duplicate parameter '{name}'."));
        }
        validate_binding(binding).map_err(|e| format!("{source}: parameter @{name}: {e}"))?;
    }
    Ok(())
}

struct Selector {
    pattern: Pattern,
    matched: bool,
}

impl Selector {
    fn is_glob(&self) -> bool {
        self.pattern.as_str().contains(['*', '?', '['])
    }

    // Pattern::escape quotes metacharacters as singleton classes. These name
    // one file without changing the priority of existing glob settings.
    fn is_literal(&self) -> bool {
        let mut chars = self.pattern.as_str().chars();
        while let Some(ch) = chars.next() {
            match ch {
                '*' | '?' => return false,
                '[' if !matches!(chars.next(), Some('[' | ']' | '*' | '?'))
                    || chars.next() != Some(']') =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    fn new(source: &str) -> Result<Self, String> {
        let path = source.strip_prefix("./").unwrap_or(source);
        if path.contains('\\')
            || path.contains(':')
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(format!("Expected a project-relative pattern: '{source}'."));
        }
        let pattern = Pattern::new(path).map_err(|e| format!("Invalid pattern '{source}': {e}"))?;
        Ok(Self {
            pattern,
            matched: false,
        })
    }

    fn matches(&mut self, path: &str, options: MatchOptions) -> bool {
        let matched = self.pattern.matches_with(path, options);
        self.matched |= matched;
        matched
    }
}

#[derive(Default)]
struct Layer<'a> {
    model: Option<&'a str>,
    strict: Option<bool>,
    parameters: BTreeMap<String, (&'a str, &'a Value)>,
    bindings: Option<BTreeMap<&'a str, &'a Value>>,
    targets: BTreeMap<&'a str, &'a Value>,
    expected_outputs: Option<&'a Value>,
}

impl<'a> Layer<'a> {
    fn merge(&mut self, other: &'a Settings, path: &str, source: &str) -> Result<(), String> {
        let conflict =
            |name: &str| format!("{path}: conflicting {name} declarations at '{source}'.");
        if let Some(model) = other.model.as_deref()
            && self
                .model
                .replace(model)
                .is_some_and(|previous| previous != model)
        {
            return Err(conflict("model"));
        }
        if let Some(strict) = other.strict
            && self
                .strict
                .replace(strict)
                .is_some_and(|previous| previous != strict)
        {
            return Err(conflict("strict"));
        }
        for (name, binding) in &other.parameters {
            if self
                .parameters
                .insert(key(name), (name, binding))
                .is_some_and(|(_, previous)| previous != binding)
            {
                return Err(conflict(&format!("parameter @{name}")));
            }
        }
        Ok(())
    }

    fn merge_outputs(
        &mut self,
        other: &'a Settings,
        path: &str,
        source: &str,
    ) -> Result<(), String> {
        if let Some(bindings) = other.bindings.as_ref().and_then(Value::as_object) {
            self.bindings
                .get_or_insert_default()
                .extend(bindings.iter().map(|(k, v)| (k.as_str(), v)));
        }
        if let Some(targets) = other.targets.as_ref().and_then(Value::as_object) {
            for (id, selectors) in targets {
                if self
                    .targets
                    .insert(id, selectors)
                    .is_some_and(|old| old != selectors)
                {
                    return Err(format!("{path}: conflicting target '{id}' at '{source}'."));
                }
            }
        }
        if let Some(expected) = &other.expected_outputs
            && self
                .expected_outputs
                .replace(expected)
                .is_some_and(|previous| previous != expected)
        {
            return Err(format!(
                "{path}: conflicting expectedOutputs declarations at '{source}'."
            ));
        }
        Ok(())
    }
}

/// Resolve an inventory of slash-separated, project-relative query paths. Explicit
/// files bypass discovery filters and don't require a full project inventory.
pub fn resolve_project(
    raw: &str,
    paths: &[String],
    explicit_file: bool,
    windows: bool,
) -> Result<Vec<ProjectQuery>, String> {
    let document = contracts::read_metadata(raw).map_err(|e| e.to_string())?;
    // Serde's derived struct reader also accepts positional arrays.
    if !document.is_object() {
        return Err("Expected a project object.".into());
    }
    for section in ["models", "queries"] {
        if let Some(entries) = document[section].as_object() {
            for (name, entry) in entries {
                if !entry.is_object() {
                    return Err(format!("Expected an object for {section}['{name}']."));
                }
            }
        }
    }
    let project: Project = serde_json::from_value(document).map_err(|e| e.to_string())?;
    if project.version.is_some_and(|v| v != 1) {
        return Err("Expected project version 1.".into());
    }
    if project.schema.as_ref().is_some_and(|s| s.trim().is_empty())
        || project
            .models
            .iter()
            .any(|(name, m)| name.trim().is_empty() || m.schema.trim().is_empty())
    {
        return Err("Model names and schema paths must not be empty.".into());
    }
    let selectors = |items: Vec<String>| {
        items
            .iter()
            .map(|s| Selector::new(s))
            .collect::<Result<Vec<_>, _>>()
    };
    let mut include = selectors(project.include.unwrap_or_else(|| vec!["**/*.dax".into()]))?;
    if include.is_empty() {
        return Err("Expected at least one include pattern.".into());
    }
    let mut exclude = selectors(project.exclude)?;
    validate_parameters("project", &project.parameters)?;
    let defaults: BTreeMap<_, _> = project
        .parameters
        .iter()
        .map(|(k, v)| (key(k), (k.as_str(), v)))
        .collect();
    let mut rules = Vec::new();
    let mut binding_ids = BTreeSet::new();
    for (source, settings) in project.queries {
        if let Some(name) = &settings.model
            && !project.models.contains_key(name)
        {
            return Err(format!("{source}: unknown model '{name}'."));
        }
        validate_parameters(&source, &settings.parameters)?;
        let selector = Selector::new(&source)?;
        if let Some(targets) = &settings.targets {
            if !selector.is_literal() {
                return Err(format!("{source}: targets require an exact query path."));
            }
            contracts::validate_contract(targets, "targetDefinitions")
                .map_err(|e| format!("{source}: {e}"))?;
        }
        if (settings.bindings.is_some() || settings.expected_outputs.is_some())
            && !selector.is_literal()
        {
            return Err(format!(
                "{source}: bindings and expectedOutputs require an exact query path."
            ));
        }
        if let Some(bindings) = &settings.bindings {
            contracts::validate_contract(bindings, "queryBindings")
                .map_err(|e| format!("{source}: {e}"))?;
            for id in bindings.as_object().unwrap().keys() {
                if !binding_ids.insert(id.clone()) {
                    return Err(format!("{source}: duplicate query binding ID '{id}'."));
                }
            }
        }
        if let Some(expected) = &settings.expected_outputs {
            contracts::validate_contract(expected, "[]expectedOutput")
                .map_err(|e| format!("{source}: {e}"))?;
        }
        rules.push((selector, settings));
    }
    let options = MatchOptions {
        case_sensitive: !windows,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let mut result = Vec::new();
    for path in paths {
        if !explicit_file {
            let mut included = false;
            for selector in &mut include {
                included |= selector.matches(path, options);
            }
            if !included || exclude.iter_mut().any(|s| s.matches(path, options)) {
                continue;
            }
        }
        let mut group = Layer::default();
        let mut exact = Layer::default();
        for (selector, settings) in &mut rules {
            if selector.matches(path, options) {
                let source = selector.pattern.as_str();
                let layer = if selector.is_glob() {
                    &mut group
                } else {
                    &mut exact
                };
                layer.merge(settings, path, source)?;
                exact.merge_outputs(settings, path, source)?;
            }
        }
        let schema = exact
            .model
            .or(group.model)
            .map(|name| &project.models[name].schema)
            .or(project.schema.as_ref());
        let mut parameters = defaults.clone();
        parameters.extend(group.parameters);
        parameters.extend(exact.parameters);
        let mut config = json!({});
        if !parameters.is_empty() {
            let bindings: BTreeMap<_, _> = parameters.into_values().collect();
            config["parameters"] = json!(bindings);
        }
        if let Some(bindings) = exact.bindings {
            config["bindings"] = json!(bindings);
        }
        if !exact.targets.is_empty() {
            config["targets"] = json!(exact.targets);
        }
        if let Some(expected) = exact.expected_outputs {
            config["expectedOutputs"] = expected.clone();
        }
        result.push(ProjectQuery {
            path: path.clone(),
            schema: schema.cloned(),
            strict: exact.strict.or(group.strict).unwrap_or(project.strict),
            config: (!config.as_object().unwrap().is_empty()).then(|| config.to_string()),
        });
    }
    if !explicit_file {
        for selector in include.iter().chain(rules.iter().map(|(s, _)| s)) {
            if !selector.matched {
                return Err(format!(
                    "No .dax files matched '{}'.",
                    selector.pattern.as_str()
                ));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_override_individual_settings_without_rewriting_numeric_defaults() {
        let raw = r#"{
            "schema":"base.json", "strict":true, "models":{"other":{"schema":"other.json"}},
            "parameters":{"Region":{"kind":"scalar","default":"North"}},
            "queries":{
                "reports/**/*.dax":{"model":"other","parameters":{"N":{"kind":"scalar","default":2}}},
                "**/q.dax":{"strict":false},
                "./reports/q.dax":{"parameters":{"n":{"kind":"scalar","default":9007199254740993}}}
            }
        }"#;
        let files = [
            "q.dax".into(),
            "reports/q.dax".into(),
            "reports/sub/r.dax".into(),
        ];
        let result = resolve_project(raw, &files, false, false).unwrap();
        assert_eq!(result[0].schema.as_deref(), Some("base.json"));
        assert!(!result[0].strict);
        assert_eq!(result[1].schema.as_deref(), Some("other.json"));
        assert!(!result[1].strict);
        let cfg: Value = serde_json::from_str(result[1].config.as_deref().unwrap()).unwrap();
        assert_eq!(
            cfg["parameters"],
            json!({
                "Region":{"kind":"scalar","default":"North"},
                "n":{"kind":"scalar","default":9007199254740993_u64}
            })
        );
        assert!(result[2].strict);
    }

    #[test]
    fn escaped_literal_queries_bind_only_the_named_file() {
        let settings = json!({
            "bindings":{"sales":{"groupingKeys":[],"highlightOutputs":[{"name":"Sales"}]}},
            "expectedOutputs":[{"ordinal":0,"name":"Sales","role":"unknown","lineage":{"kind":"unknown"}}]
        });
        for (selector, file) in [
            ("reports/[[]Sales].dax", "reports/[Sales].dax"),
            ("reports/[[]Sales[]].dax", "reports/[Sales].dax"),
            ("reports/[?][*].dax", "reports/?*.dax"),
        ] {
            let project = json!({"queries":{(selector):settings}});
            let queries = resolve_project(
                &project.to_string(),
                &[file.into(), "reports/S.dax".into()],
                false,
                false,
            )
            .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(queries[0].config.as_deref().unwrap()).unwrap(),
                settings
            );
            assert!(queries[1].config.is_none());
        }
        for pattern in [
            "reports/[Sales].dax",
            "reports/[[]*.dax",
            "reports/[[]Sales]?.dax",
            "reports/[!a].dax",
        ] {
            let project = json!({"queries":{(pattern):settings}});
            let error = resolve_project(&project.to_string(), &[], true, false).unwrap_err();
            assert!(error.contains("exact query path"), "{pattern}: {error}");
        }
        let project = json!({"queries":{"reports/*.dax":{"strict":true},"reports/[[]Sales].dax":{"strict":false}}});
        let error = resolve_project(
            &project.to_string(),
            &["reports/[Sales].dax".into()],
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("conflicting strict"));
    }

    #[test]
    fn named_uses_are_explicit_and_specific_to_one_template() {
        let binding = json!({"groupingKeys":[],"highlightOutputs":[{"name":"Sales"}]});
        let check = |queries: Value| {
            resolve_project(
                &json!({"queries":queries}).to_string(),
                &["a.dax".into(), "b.dax".into()],
                false,
                false,
            )
        };
        for invalid in [
            json!({"*.dax":{"bindings":{"detail":binding}}}),
            json!({"a.dax":{"bindings":{"same":binding}},"b.dax":{"bindings":{"same":binding}}}),
            json!({"a.dax":{"bindings":{" ":binding}}}),
            json!({"a.dax":{"bindings":{"detail":{"groupingKeys":[]}}}}),
            json!({"a.dax":{"bindings":{"detail":{"groupingKeys":[],"highlightOutputs":[]}}}}),
            json!({"a.dax":{"bindings":{"detail":{"groupingKeys":[],"highlightOutputs":"all"}}}}),
            json!({"a.dax":{"bindings":{"detail":{"groupingKeys":[],"highlightOutputs":[{"name":"*"}]}}}}),
            json!({"a.dax":{"bindings":{"detail":{"groupingKeys":[],"highlightOutputs":[{"name":"Sales","missing":1}]}}}}),
            json!({"a.dax":{"bindings":{"detail":{"groupingKeys":[],"highlightOutputs":[{"name":"Sales"}],"route":"other"}}}}),
        ] {
            assert!(check(invalid.clone()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn invalid_settings_are_rejected_even_when_not_selected() {
        for invalid in [
            r#"[]"#,
            r#"{"models":{"m":["m.json"]}}"#,
            r#"{"queries":{"other.dax":[]}}"#,
            r#"{"typo":1}"#,
            r#"{"version":2}"#,
            r#"{"strict":true,"strict":false}"#,
            r#"{"include":["../outside/**"]}"#,
            r#"{"queries":{"other.dax":{"model":"missing"}}}"#,
            r#"{"queries":{"other.dax":{"strict":null}}}"#,
            r#"{"queries":{"other.dax":{"strcit":true}}}"#,
            r#"{"models":{"m":{"schema":"m.json","route":"other"}}}"#,
            r#"{"parameters":{"N":{"kind":"scalar","default":[]}}}"#,
            r#"{"parameters":{"N":{"kind":"filterValues","column":{"table":"T","column":"C","typo":0}}}}"#,
            r#"{"parameters":{"N":{"kind":"scalar"},"n":{"kind":"scalar"}}}"#,
            r#"{"parameters":{"N":{"kind":"filterSlot","default":{"kind":"set","typo":1}}}}"#,
            r#"{"parameters":{"N":{"kind":"filterTable","default":{"kind":"set"}}}}"#,
        ] {
            assert!(
                resolve_project(invalid, &["q.dax".into()], true, false).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn equal_priority_conflicts_do_not_depend_on_order_or_higher_overrides() {
        for queries in [
            json!({"*.dax":{"strict":true}, "q.*":{"strict":false}, "q.dax":{"strict":false}}),
            json!({"q.dax":{"strict":true}, "./q.dax":{"strict":false}}),
            json!({"*.dax":{"parameters":{"N":{"kind":"scalar"}}}, "q.*":{"parameters":{"n":{"kind":"filterSlot"}}}}),
        ] {
            let err = resolve_project(
                &json!({"queries":queries}).to_string(),
                &["q.dax".into()],
                false,
                false,
            )
            .unwrap_err();
            assert!(err.contains("q.dax: conflicting"), "{err}");
        }
    }
}
