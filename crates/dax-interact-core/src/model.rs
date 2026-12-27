use crate::*;
use dax_core::{quote_bracketed_name, quote_table_name};
use std::collections::VecDeque;

pub(crate) const SCHEMA_KEYS: &[(&str, &[&str])] = &[
    ("tables", &["name"]),
    ("columns", &["table", "name"]),
    ("measures", &["table", "name"]),
    (
        "relationships",
        &["fromTable", "fromColumn", "toTable", "toColumn"],
    ),
];

pub fn known_data_type(ty: Option<&str>) -> Option<&str> {
    let ty = ty?;
    match ty.to_ascii_lowercase().as_str() {
        "text" => Some("string"),
        "integer" => Some("int64"),
        "true/false" => Some("boolean"),
        "date" | "datetime" | "date/time" | "string" | "int64" | "double" | "decimal"
        | "boolean" | "number" | "currency" | "binary" => Some(ty),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct Model {
    pub schema: Value,
    reachable: HashMap<String, HashSet<String>>,
    related: HashMap<String, Vec<String>>,
    reverse_lookups: HashMap<String, Vec<String>>,
}

fn is_one(r: &Value, name: &str, default: bool) -> bool {
    r.get(name).map_or(default, |v| {
        v == "1" || v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("one"))
    })
}

impl Model {
    pub fn new(schema: &Value) -> Result<Self, String> {
        let mut model = Self {
            schema: schema.clone(),
            reachable: HashMap::new(),
            related: HashMap::new(),
            reverse_lookups: HashMap::new(),
        };
        if schema.is_null() {
            return Ok(model);
        }
        if ["tables", "columns", "measures", "relationships"]
            .iter()
            .any(|&k| !schema[k].is_array())
        {
            return Err(
                "Model schema requires tables, columns, measures and relationships arrays. (Parameter 'schema')".into(),
            );
        }
        let reach = &mut model.reachable;
        for table in list(&schema["tables"]) {
            let name = table["name"].as_str().unwrap_or_default();
            if name.trim().is_empty() || reach.insert(key(name), HashSet::new()).is_some() {
                return Err("Expected unique nonempty table names. (Parameter 'schema')".into());
            }
        }
        let valid = |v: &Value| v.as_str().is_some_and(|s| reach.contains_key(&key(s)));
        if list(&schema["columns"])
            .iter()
            .chain(list(&schema["measures"]))
            .any(|member| {
                !valid(&member["table"])
                    || member["name"].as_str().is_none_or(|s| s.trim().is_empty())
            })
            || list(&schema["relationships"])
                .iter()
                .any(|r| !valid(&r["fromTable"]) || !valid(&r["toTable"]))
        {
            return Err(
                "Model metadata references a missing table or member name. (Parameter 'schema')"
                    .into(),
            );
        }
        // RELATED follows the lookup side, independently of filter propagation.
        for r in list(&schema["relationships"])
            .iter()
            .filter(|r| r["isActive"] != false)
        {
            let from = key(r["fromTable"].as_str().unwrap());
            let to = key(r["toTable"].as_str().unwrap());
            let both = matches!(
                key(r["crossFilterBehavior"].as_str().unwrap_or_default()).as_str(),
                "BOTH" | "BOTHDIRECTIONS"
            );
            let from_one = is_one(r, "fromCardinality", false);
            let to_one = is_one(r, "toCardinality", true);
            if both || !from_one || to_one {
                reach.get_mut(&to).unwrap().insert(from.clone());
            }
            if both || from_one {
                reach.get_mut(&from).unwrap().insert(to.clone());
            }
            if to_one {
                model
                    .related
                    .entry(from.clone())
                    .or_default()
                    .push(to.clone());
                if from_one {
                    model.related.entry(to).or_default().push(from);
                }
            } else if from_one {
                model.reverse_lookups.entry(to).or_default().push(from);
            }
        }
        for table in list(&schema["tables"]) {
            let via = key(table["name"].as_str().unwrap());
            let indirect = reach[&via].clone();
            for targets in reach.values_mut().filter(|t| t.contains(&via)) {
                targets.extend(indirect.iter().cloned());
            }
        }
        Ok(model)
    }

    pub fn column(&self, table: &str, column: &str) -> Option<&Value> {
        list(&self.schema["columns"])
            .iter()
            .find(|c| same(&c["table"], table) && same(&c["name"], column))
    }

    pub fn unique_column(&self, table: &str, column: &str) -> Option<&Value> {
        let mut matches = list(&self.schema["columns"])
            .iter()
            .filter(|c| same(&c["table"], table) && same(&c["name"], column));
        let found = matches.next()?;
        (matches.next().is_none() && !self.is_measure(column, Some(table))).then_some(found)
    }

    pub fn is_measure(&self, name: &str, table: Option<&str>) -> bool {
        list(&self.schema["measures"])
            .iter()
            .any(|m| same(&m["name"], name) && table.is_none_or(|t| same(&m["table"], t)))
    }

    pub fn suggest_table(&self, name: &str) -> Option<String> {
        let name = key(name);
        let mut matches = list(&self.schema["tables"])
            .iter()
            .filter_map(|t| t["name"].as_str())
            .filter(|candidate| Self::close_name(&name, candidate));
        let first = matches.next()?;
        matches.next().is_none().then(|| quote_table_name(first))
    }

    pub fn suggest_member(
        &self,
        table: Option<&str>,
        name: &str,
        columns_only: bool,
    ) -> Option<String> {
        let name = key(name);
        let unknown_table = table
            .filter(|t| {
                !list(&self.schema["tables"])
                    .iter()
                    .any(|v| same(&v["name"], t))
            })
            .map(key);
        // Correct one component only. A valid qualifier always restricts the search.
        let measures = if columns_only {
            &[][..]
        } else {
            list(&self.schema["measures"])
        };
        let mut matches = list(&self.schema["columns"])
            .iter()
            .chain(measures)
            .filter(|m| {
                if let Some(t) = &unknown_table {
                    same(&m["name"], &name) && Self::close_name(t, m["table"].as_str().unwrap())
                } else {
                    table.is_none_or(|t| same(&m["table"], t))
                        && Self::close_name(&name, m["name"].as_str().unwrap())
                }
            });
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let member = quote_bracketed_name(first["name"].as_str().unwrap());
        Some(if table.is_some() {
            quote_table_name(first["table"].as_str().unwrap()) + &member
        } else {
            member
        })
    }

    pub fn reaches(&self, source: &str, target: &str) -> bool {
        let (source, target) = (key(source), key(target));
        source == target
            || self
                .reachable
                .get(&source)
                .is_some_and(|set| set.contains(&target))
    }

    // One insertion, deletion, substitution or adjacent transposition, never a short-name guess.
    fn close_name(folded: &str, candidate: &str) -> bool {
        let candidate = key(candidate);
        let n = folded.chars().count();
        let m = candidate.chars().count();
        if n.min(m) < 3 || n.abs_diff(m) > 1 {
            return false;
        }
        let mut a = folded.chars();
        let mut b = candidate.chars();
        loop {
            let (x, y) = (a.next(), b.next());
            if x != y {
                return match n.cmp(&m) {
                    std::cmp::Ordering::Less => x.into_iter().chain(a).eq(b),
                    std::cmp::Ordering::Greater => y.into_iter().chain(b).eq(a),
                    std::cmp::Ordering::Equal => {
                        a.as_str() == b.as_str() || a.next() == y && b.next() == x && a.eq(b)
                    }
                };
            }
            if x.is_none() {
                return false;
            }
        }
    }

    pub fn can_relate(&self, source: &str, target: &str) -> bool {
        let target = key(target);
        let source = key(source);
        let mut pending = VecDeque::from([&source]);
        let mut seen = HashSet::new();
        while let Some(table) = pending.pop_front() {
            if !seen.insert(table) {
                continue;
            }
            for next in self.related.get(table).into_iter().flatten() {
                if *next == target {
                    return true;
                }
                pending.push_back(next);
            }
        }
        false
    }

    // Expanded tables include every active lookup, even when the relationship
    // is stored one-to-many. Keep RELATED sort generation independent of this.
    pub fn expanded_tables(&self, base: &str) -> HashSet<String> {
        let mut expanded = HashSet::new();
        let mut pending = vec![key(base)];
        while let Some(table) = pending.pop() {
            if !expanded.insert(table.clone()) {
                continue;
            }
            for lookups in [&self.related, &self.reverse_lookups] {
                pending.extend(lookups.get(&table).into_iter().flatten().cloned());
            }
        }
        expanded
    }

    pub fn inactive_lookup(&self, base: (&str, &str), lookup: (&str, &str)) -> bool {
        list(&self.schema["relationships"]).iter().any(|r| {
            let connects = |from: (&str, &str), to: (&str, &str)| {
                same(&r["fromTable"], from.0)
                    && same(&r["fromColumn"], from.1)
                    && same(&r["toTable"], to.0)
                    && same(&r["toColumn"], to.1)
            };
            r["isActive"] == false
                && (is_one(r, "toCardinality", true) && connects(base, lookup)
                    || is_one(r, "fromCardinality", false) && connects(lookup, base))
        })
    }
}

pub(crate) fn same(v: &Value, expected: &str) -> bool {
    v.as_str().is_some_and(|s| {
        s.eq_ignore_ascii_case(expected)
            || ((!s.is_ascii() || !expected.is_ascii()) && key(s) == key(expected))
    })
}

struct Row(HashMap<String, String>);

impl Row {
    fn get(&self, name: &str) -> Option<&str> {
        self.0.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    fn required(&self, name: &str) -> Result<&str, String> {
        self.get(name)
            .ok_or_else(|| format!("Missing INFO.VIEW field '{name}'."))
    }

    fn flag(&self, name: &str, fallback: bool) -> Result<bool, String> {
        match self.get(name) {
            None => Ok(fallback),
            Some("1") => Ok(true),
            Some("0") => Ok(false),
            Some(s) if s.trim().eq_ignore_ascii_case("true") => Ok(true),
            Some(s) if s.trim().eq_ignore_ascii_case("false") => Ok(false),
            Some(_) => Err(format!("Expected a boolean for '{name}'.")),
        }
    }
}

pub(crate) fn info_field(key: &str) -> String {
    key.rsplit('[')
        .next()
        .unwrap()
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

fn rows(
    payload: &Value,
    convert: impl Fn(Row) -> Result<Value, String>,
) -> Result<Vec<Value>, String> {
    let table = payload.get("table").unwrap_or(payload);
    let rows = table
        .get("rows")
        .unwrap_or(table)
        .as_array()
        .ok_or("Expected INFO.VIEW rows.")?;
    rows.iter()
        .map(|row| {
            let mut values = HashMap::new();
            for (key, value) in row.as_object().ok_or("Expected an INFO.VIEW row object.")? {
                if value.is_null() {
                    continue;
                }
                let name = info_field(key);
                let text = match value {
                    Value::String(s) => s.clone(),
                    Value::Bool(true) => "True".into(),
                    Value::Bool(false) => "False".into(),
                    _ => value.to_string(),
                };
                if values.insert(name, text).is_some() {
                    return Err(format!("Duplicate INFO.VIEW field '{key}'."));
                }
            }
            convert(Row(values))
        })
        .collect()
}

pub fn from_info_views(
    tables: &Value,
    columns: &Value,
    relationships: &Value,
    measures: &Value,
    case_sensitive: bool,
    collation: Option<&str>,
) -> Result<Value, String> {
    let tables = rows(tables, |r| {
        Ok(json!({
            "name": r.required("Name")?,
            "isHidden": r.flag("IsHidden", false)?,
            "isCalculationGroup": r.flag("IsCalculationGroup", r.get("CalculationGroupPrecedence").is_some())?
        }))
    })?;
    let columns = rows(columns, |r| {
        let mut column = json!({
            "table": r.required("Table")?,
            "name": r.required("Name")?
        });
        if let Some(ty) = r.get("dataType") {
            column["dataType"] = known_data_type(Some(ty)).unwrap_or(ty).into();
        }
        if let Some(value) = r.get("sortByColumn") {
            column["sortByColumn"] = value.into();
        }
        column["isKey"] = r.flag("IsKey", false)?.into();
        column["isHidden"] = r.flag("IsHidden", false)?.into();
        Ok(column)
    })?;
    let relationships = rows(relationships, |r| {
        Ok(json!({
            "fromTable": r.required("FromTable")?,
            "fromColumn": r.required("FromColumn")?,
            "toTable": r.required("ToTable")?,
            "toColumn": r.required("ToColumn")?,
            "fromCardinality": r.get("FromCardinality").unwrap_or("many"),
            "toCardinality": r.get("ToCardinality").unwrap_or("one"),
            "crossFilterBehavior": r.get("CrossFilteringBehavior").or_else(|| r.get("CrossFilterBehavior")).unwrap_or("oneDirection"),
            "isActive": r.flag("IsActive", true)?
        }))
    })?;
    let measures = rows(measures, |r| {
        let mut measure = json!({
            "table": r.required("Table")?,
            "name": r.required("Name")?
        });
        if let Some(ty) = known_data_type(r.get("dataType")) {
            measure["dataType"] = ty.into();
        }
        Ok(measure)
    })?;
    let mut schema = json!({
        "tables": tables,
        "columns": columns,
        "relationships": relationships,
        "measures": measures,
        "caseSensitive": case_sensitive
    });
    if let Some(value) = collation {
        schema["collation"] = value.into();
    }
    Model::new(&schema)?;
    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_views_distinguish_filter_reachability_from_lookup() {
        let schema = from_info_views(
            &json!({"table":{"rows":[{"[Name]":"A"},{"[Name]":"B"},{"[Name]":"C","CalculationGroupPrecedence":0}]}}),
            &json!([]),
            &json!([
                {"FromTable":"A","FromColumn":"X","ToTable":"B","ToColumn":"Y"},
                {"FromTable":"B","FromColumn":"Z","ToTable":"C","ToColumn":"W","ToCardinality":"many"}
            ]),
            &json!([]),
            false,
            None,
        )
        .unwrap();
        assert_eq!(schema["tables"][2]["isCalculationGroup"], true);
        let model = Model::new(&schema).unwrap();
        assert!(model.reaches("c", "A"));
        assert!(!model.reaches("A", "C"));
        assert!(model.can_relate("a", "B"));
        assert!(!model.can_relate("a", "C"));
    }
}
