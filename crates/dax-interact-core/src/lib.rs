mod analyzer;
mod ast;
mod contracts;
mod explanation;
mod filters;
mod model;
mod parameters;
mod project;
mod schema_diff;
mod schema_import;
mod slicer;
mod sorting;
mod suggestions;
mod writer;

use analyzer::*;
use ast::*;
pub use contracts::request_fields;
use dax_core::NodeKind;
use explanation::RewriteTrace;
use filters::*;
use indexmap::IndexMap;
use model::*;
pub use project::{ProjectQuery, init_project, resolve_project};
pub use schema_diff::{check_failed, diff_schema};
pub use schema_import::{build_schema_snapshot, import_schema};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use slicer::build_slicer_query;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;
use writer::*;

/// Matches .NET `StringComparer.OrdinalIgnoreCase` simple 1:1 Unicode case folding
/// without multi-character expansions (e.g. `ß` stays `ß` rather than `SS`, so
/// `Maße` and `Masse` remain distinct) and without cross-ASCII folds (`ſ`, `ı`, `K`).
pub(crate) fn key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_uppercase());
        } else if let Some(upper) = match c {
            '\u{1f80}'..='\u{1f87}' | '\u{1f90}'..='\u{1f97}' | '\u{1fa0}'..='\u{1fa7}' => {
                char::from_u32(c as u32 + 8)
            }
            '\u{1fb3}' => Some('\u{1fbc}'),
            '\u{1fc3}' => Some('\u{1fcc}'),
            '\u{1ff3}' => Some('\u{1ffc}'),
            _ => None,
        } {
            // Unicode simple uppercase retains the iota subscript in these
            // Greek pairs; full uppercase instead expands it to a second letter.
            out.push(upper);
        } else {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) if !u.is_ascii() => out.push(u),
                _ => out.push(c),
            }
        }
    }
    out
}

pub(crate) fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

#[derive(Debug)]
pub(crate) struct Refusal {
    pub message: String,
    pub code: &'static str,
    pub node: Option<Id>,
    pub hint: String,
}

impl Refusal {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: "DAXR2001_INVALID_REQUEST",
            node: None,
            hint: "Correct the interaction or bind an explicit parameter.".into(),
        }
    }

    pub fn code(mut self, v: &'static str) -> Self {
        self.code = v;
        self
    }

    pub fn at(mut self, v: Id) -> Self {
        self.node = Some(v);
        self
    }

    pub fn hint(mut self, v: impl Into<String>) -> Self {
        self.hint = v.into();
        self
    }
}

pub const DEFAULT_MAX_PREPARED_QUERIES: usize = 256;

#[derive(Default)]
struct RegistryState {
    next: i32,
    plans: BTreeMap<i32, Arc<Plan>>,
}

pub struct PreparedQueryRegistry {
    max_entries: usize,
    state: Mutex<RegistryState>,
}

impl Default for PreparedQueryRegistry {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_PREPARED_QUERIES)
    }
}

impl PreparedQueryRegistry {
    pub fn new(max_entries: usize) -> Self {
        assert!(max_entries > 0, "max_entries must be greater than zero");
        Self {
            max_entries,
            state: Mutex::new(RegistryState::default()),
        }
    }

    pub fn prepare_query(
        &self,
        dax: Option<&str>,
        config: Option<&str>,
        schema: Option<&str>,
    ) -> String {
        contracts::export_json(|| {
            let config = contracts::read_optional(config, "config")?;
            let schema = contracts::read_optional(schema, "schema")?;
            let start = Instant::now();
            let plan = Arc::new(Plan::new(
                dax.ok_or("Value cannot be null. (Parameter 'dax')")?
                    .to_owned(),
                &config,
                &schema,
            )?);
            let handle = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let handle = state.next.checked_add(1).ok_or("Handle space exhausted.")?;
                state.next = handle;
                if state.plans.len() >= self.max_entries {
                    state.plans.pop_first();
                }
                state.plans.insert(handle, Arc::clone(&plan));
                handle
            };
            Ok(json!({
                "handle": handle,
                "analysis": plan.analysis,
                "metrics": contracts::timing(elapsed_ms(start), 0.0)
            }))
        })
    }

    pub fn rewrite_prepared(&self, handle: i32, request: &str) -> String {
        contracts::export_json(|| self.bind_request(handle, request).map(|rewrite| rewrite()))
    }

    /// Static page coverage, independent of whether the writer can inject a filter.
    /// A calculation can accept context even without a relationship to its inputs.
    pub fn reaches_query(
        &self,
        handle: i32,
        sources: &[String],
        highlights: &[Value],
    ) -> Result<Option<bool>, &'static str> {
        let plan = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.plans.get(&handle).cloned().ok_or("Unknown handle.")?
        };
        plan.reaches_query(sources, highlights)
    }

    /// Parse once for repeated native rewrites. Each call still observes release and eviction.
    pub fn bind_request(
        &self,
        handle: i32,
        request: &str,
    ) -> Result<impl Fn() -> Value + '_, String> {
        let request = contracts::read_json(request, "request")?;
        Ok(move || {
            let plan = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.plans.get(&handle).cloned()
            };
            match plan {
                Some(plan) => run(&plan, &request, 0.0),
                None => contracts::failure(
                    "DAXR1003_HANDLE",
                    "Unknown handle.",
                    "Prepare the query first.",
                ),
            }
        })
    }

    pub fn release_query(&self, handle: i32) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.plans.remove(&handle).is_some()
    }
}

static REGISTRY: LazyLock<PreparedQueryRegistry> = LazyLock::new(PreparedQueryRegistry::default);

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

pub fn prepare_query(dax: Option<&str>, config: Option<&str>, schema: Option<&str>) -> String {
    REGISTRY.prepare_query(dax, config, schema)
}

pub fn release_query(handle: i32) -> bool {
    REGISTRY.release_query(handle)
}

pub fn analyze_query(dax: &str, config: Option<&str>, schema: Option<&str>) -> String {
    contracts::export_json(|| {
        Ok(Plan::new(
            dax.to_owned(),
            &contracts::read_optional(config, "config")?,
            &contracts::read_optional(schema, "schema")?,
        )?
        .analysis)
    })
}

pub fn suggest_bindings(dax: &str, config: Option<&str>, schema: Option<&str>) -> String {
    contracts::export_json(|| {
        suggestions::suggest(
            dax.to_owned(),
            &contracts::read_optional(config, "config")?,
            &contracts::read_optional(schema, "schema")?,
        )
    })
}

pub fn rewrite_prepared(handle: i32, request: &str) -> String {
    REGISTRY.rewrite_prepared(handle, request)
}

pub fn rewrite(dax: &str, request: &str, schema: Option<&str>) -> String {
    contracts::export_json(|| {
        let mut request = contracts::read_json(request, "request")?;
        let schema = contracts::read_optional(schema, "schema")?;
        let start = Instant::now();
        let plan = Plan::new(dax.to_owned(), &request["config"], &schema)?;
        request["config"] = Value::Null;
        Ok(run(&plan, &request, elapsed_ms(start)))
    })
}

pub fn build_schema_from_info_views(
    tables: &str,
    columns: &str,
    relationships: &str,
    measures: &str,
    case_sensitive: bool,
    collation: Option<&str>,
) -> String {
    contracts::export_json(|| {
        from_info_views(
            &contracts::read_json(tables, "json")?,
            &contracts::read_json(columns, "json")?,
            &contracts::read_json(relationships, "json")?,
            &contracts::read_json(measures, "json")?,
            case_sensitive,
            collation,
        )
    })
}

/// Convenience wrapper for callers that already hold `serde_json::Value` documents.
pub fn analyze_value(dax: &str, config: &Value, schema: &Value) -> Result<Value, String> {
    if !config.is_null() {
        contracts::validate_contract(config, "config")?;
    }
    if !schema.is_null() {
        contracts::validate_contract(schema, "schema")?;
    }
    Ok(Plan::new(
        dax.to_owned(),
        &contracts::input_value(config),
        &contracts::input_value(schema),
    )?
    .analysis)
}

/// Convenience wrapper for callers that already hold `serde_json::Value` documents.
pub fn suggest_bindings_value(dax: &str, config: &Value, schema: &Value) -> Result<Value, String> {
    if !config.is_null() {
        contracts::validate_contract(config, "config")?;
    }
    if !schema.is_null() {
        contracts::validate_contract(schema, "schema")?;
    }
    suggestions::suggest(
        dax.to_owned(),
        &contracts::input_value(config),
        &contracts::input_value(schema),
    )
}

/// Convenience wrapper for callers that already hold `serde_json::Value` documents.
pub fn rewrite_value(dax: &str, request: &Value, schema: &Value) -> Result<Value, String> {
    let mut request = contracts::input_value(request);
    contracts::validate_contract(&request, "request")?;
    if !schema.is_null() {
        contracts::validate_contract(schema, "schema")?;
    }
    let schema = contracts::input_value(schema);
    let start = Instant::now();
    let plan = Plan::new(dax.to_owned(), &request["config"], &schema)?;
    request["config"] = Value::Null;
    Ok(run(&plan, &request, elapsed_ms(start)))
}

fn run(plan: &Plan, request: &Value, prepare: f64) -> Value {
    let start = Instant::now();
    let ast = &plan.ast;
    let mut diagnostics = list(&plan.analysis["diagnostics"]).to_vec();
    let mut trace = (request["explain"] == true).then(|| {
        let mut t = RewriteTrace::new(plan);
        t.analyze();
        t
    });
    let mut degraded = plan.model.schema.is_null();
    let mut mode = None;
    let mut sites = 0;
    let mut result = json!({ "status": "refused" });

    let mut apply = || -> Result<(), Refusal> {
        if diagnostics.iter().any(|d| d["severity"] == "error") {
            return Ok(());
        }
        if !request["config"].is_null() {
            return Err(Refusal::new("Supply config only at preparation.").code("DAXR2021_BINDING"));
        }
        let eval = plan.evaluate.unwrap();
        let filters = compile_all(&plan.model, &request["filters"])?;
        let targeted = plan.target_filters(request)?;
        let highlights = plan.highlight_effects(request)?;
        let mut pairs = None;
        let mut scoped_highlights = vec![];
        if !highlights.is_empty() {
            pairs = plan.highlight_pairs(&highlights);
            let cached = request["baselineCached"] == true;
            let requested_mode = request
                .get("highlightMode")
                .map_or("auto", |v| v.as_str().unwrap_or_default());
            let use_cached = cached && plan.tops.is_empty() && plan.packet_sites.len() <= 1;
            if let Some(selected) = &pairs
                && (requested_mode == "singleQuery" || requested_mode == "auto" && !use_cached)
                && !list(&request["orderBy"]).is_empty()
                && plan
                    .output
                    .is_some_and(|o| ast.function(o) == "SUMMARIZECOLUMNS")
            {
                // Only the sort writer knows which backing columns need a new grouping key.
                let mut sort = Writer::new(plan, request, None);
                sort.sort()?;
                if sort.added_output_columns.iter().any(|column| {
                    selected
                        .iter()
                        .any(|pair| same(&column["name"], &pair.name))
                }) {
                    pairs = None;
                }
            }
            if matches!(requested_mode, "dualQuery" | "highlightOnly")
                || requested_mode == "auto" && (use_cached || pairs.is_none())
            {
                scoped_highlights = plan.separate_highlights(&highlights)?;
            }
            let mut m = requested_mode;
            if m == "auto" {
                if use_cached {
                    m = "highlightOnly";
                    if let Some(t) = trace.as_mut() {
                        t.strategy(
                            "highlight.cached",
                            m,
                            "Unranked output has a cached baseline.",
                        );
                    }
                } else if pairs.is_some() {
                    m = "singleQuery";
                    if let Some(t) = trace.as_mut() {
                        t.strategy("highlight.paired", m, "All selected outputs can be paired.");
                    }
                } else {
                    m = if cached { "highlightOnly" } else { "dualQuery" };
                    degraded = true;
                    if let Some(t) = trace.as_mut() {
                        t.strategy(
                            "DAXR3012_HIGHLIGHT_FALLBACK",
                            m,
                            if plan.model.schema.is_null() {
                                "Pairing requires a model schema."
                            } else {
                                "Not all selected outputs can be paired safely."
                            },
                        );
                    }
                    diagnostics.push(plan.report(
                        "DAXR3012_HIGHLIGHT_FALLBACK",
                        &format!("Using {m}."),
                        "Expose recalculable projections for all selected outputs to use singleQuery.",
                        ast.span(ast.expr(eval).unwrap()),
                        "warning",
                    ));
                }
            }
            mode = Some(m);
            if m == "singleQuery" && pairs.is_none() {
                if let Some(t) = trace.as_mut() {
                    t.add(
                        "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT",
                        "output",
                        ast.expr(eval).unwrap(),
                        "Cannot pair every selected output. Request auto or dualQuery instead.",
                    );
                }
                let mut e = Refusal::new("Cannot safely pair every selected highlight output.")
                    .code("DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT")
                    .hint("Use auto or dualQuery, or supply schema and select independently recalculable projections with unused __hl_ aliases.");
                e.node = plan.output;
                return Err(e);
            }
            if !matches!(m, "highlightOnly" | "singleQuery" | "dualQuery") {
                return Err(Refusal::new("Unknown highlight mode."));
            }
            if requested_mode != "auto"
                && let Some(t) = trace.as_mut()
            {
                t.strategy("highlight.explicit", m, "Requested explicitly.");
            }
        }

        struct BuiltOutput {
            key_types: Vec<Option<String>>,
            added: Vec<Value>,
            cursor_pos: usize,
            edits: Vec<(usize, usize, String)>,
            text: String,
        }

        let mut build = |filters: Vec<Filter>, subset: bool| -> Result<BuiltOutput, Refusal> {
            if let Some(t) = trace.as_mut() {
                t.output = Some(if mode == Some("dualQuery") && subset {
                    "highlightDax"
                } else {
                    "dax"
                });
            }
            let mut w = Writer::new(plan, request, trace.as_mut());
            let remaining = w.bind(filters)?;
            w.inject(
                &remaining,
                &targeted,
                highlights
                    .first()
                    .filter(|e| subset && e.target.is_none())
                    .map_or(&[], |e| e.filters.as_slice()),
                if subset { &scoped_highlights } else { &[] },
            )?;
            if mode == Some("singleQuery")
                && let Some(pairs) = &pairs
            {
                w.pair(pairs)?;
            }
            w.sort()?;
            sites += w.injected;
            let text = w.render(None)?;
            Ok(BuiltOutput {
                key_types: w.key_types,
                added: w.added_output_columns,
                cursor_pos: w.cursor,
                edits: w.edits,
                text,
            })
        };

        let no_filters = filters.is_empty() && targeted.is_empty();
        let second_filters = (mode == Some("dualQuery")).then(|| filters.clone());
        let mut first = build(filters, mode == Some("highlightOnly"))?;
        let second = second_filters
            .map(|filters| build(filters, true))
            .transpose()?;
        let mut digest = Sha256::new();
        if second.is_some() {
            digest.update(format!("{}:", first.text.encode_utf16().count()));
        }
        digest.update(&first.text);
        if let Some(s) = &second {
            digest.update(&s.text);
        }
        let hash = format!("{:X}", digest.finalize());
        let cursor = &request["startAt"];
        if !cursor.is_null() && cursor["stateHash"] != hash {
            diagnostics.push(plan.report(
                "DAXR3030_STALE_CURSOR",
                "Dropped stale cursor.",
                "Restart from the first page.",
                ast.span(eval),
                "info",
            ));
        }
        let emit = |built: BuiltOutput| {
            let BuiltOutput {
                key_types,
                added: _,
                cursor_pos,
                edits,
                mut text,
            } = built;
            if cursor["stateHash"] == hash {
                let mut w = Writer::new(plan, request, None);
                w.key_types = key_types;
                w.cursor = cursor_pos;
                w.edits = edits;
                text = w.with_cursor(&cursor["values"])?;
            }
            let tree = parse_query(&text);
            let root = tree.root().unwrap();
            if !tree.diagnostics.is_empty()
                || tree
                    .children(root)
                    .iter()
                    .filter_map(|c| c.node())
                    .filter(|n| tree.nodes[n.index()].kind == NodeKind::EvaluateStatement)
                    .count()
                    != 1
                || text.contains('@')
                    && tree.descendant_nodes(root, false).any(|n| {
                        tree.nodes[n.index()].kind == NodeKind::PrefixUnaryExpression
                            && tree.trimmed_span(n).text(&text).starts_with('@')
                    })
            {
                return Err(Refusal::new("Rewritten query failed syntax validation.")
                    .code("DAXR2099_OUTPUT")
                    .at(eval));
            }
            if ast.child(eval, NodeKind::StartAtClause).is_some()
                && cursor.is_null()
                && list(&request["orderBy"]).is_empty()
                && no_filters
                && highlights.is_empty()
                && plan.parameters.is_empty()
            {
                return Ok(ast.dax().to_owned());
            }
            Ok(text)
        };
        let mut added = std::mem::take(&mut first.added);
        let dax = emit(first)?;
        let highlight = second.map(emit).transpose()?;
        result = json!({
            "status": if degraded { "degraded" } else { "ok" },
            "dax": dax,
            "stateHash": hash
        });
        if let Some(s) = highlight {
            result["highlightDax"] = s.into();
        }
        // Both dual-query outputs have the same projection. Grouping sort
        // columns precede prepared columns. CROSSJOIN pairs already have their
        // operand-relative positions; other generated aliases follow the result.
        if !added.is_empty() {
            let width = list(&plan.analysis["outputColumns"]).len();
            for (i, column) in added.iter_mut().enumerate() {
                if column.get("ordinal").is_some() {
                    continue;
                }
                let ordinal = if column.get("table").is_some() {
                    i
                } else {
                    width + i
                };
                column["ordinal"] = (plan.analysis["outputColumnsComplete"] == true)
                    .then_some(ordinal)
                    .into();
            }
            result["addedOutputColumns"] = Value::Array(added);
        }
        Ok(())
    };

    if let Err(e) = apply() {
        let id = e
            .node
            .or_else(|| plan.evaluate.and_then(|i| ast.expr(i)))
            .unwrap_or_else(|| ast.root());
        diagnostics.push(plan.report(e.code, &e.message, &e.hint, ast.span(id), "error"));
    }
    let mut seen = HashSet::new();
    let mut bound: Vec<_> = plan
        .parameters
        .iter()
        .filter_map(|&n| ast.expr(n))
        .map(|i| ast.text(i))
        .filter(|s| seen.insert(key(s)))
        .collect();
    bound.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let mut strategy = json!({
        "usedSchema": !plan.model.schema.is_null(),
        "boundParameters": bound,
        "injectedSites": sites
    });
    if let Some(mode) = mode
        && result["status"] != "refused"
    {
        strategy["highlightMode"] = mode.into();
    }
    result["appliedStrategy"] = strategy;
    result["diagnostics"] = diagnostics.into();
    result["metrics"] = contracts::timing(prepare, elapsed_ms(start));
    if let Some(t) = trace {
        result["explanation"] = t.finish();
    }
    result
}
