use crate::*;
use NodeKind::*;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

mod cards;
mod highlights;
mod output;
mod packet;
mod targets;
pub(crate) use highlights::{HighlightPair, PairValue};
pub(crate) use output::HighlightOutput;
pub(crate) use targets::TargetFilter;

#[derive(Clone, Debug)]
pub(crate) struct Projection {
    pub alias: String,
    pub expression: Id,
}

#[derive(Clone, Debug)]
pub(crate) struct Site {
    pub node: Id,
    pub kind: String,
    pub evaluates: bool,
    pub tables: Vec<String>,
    pub forced: bool,
    pub enumerated_key: Option<Value>,
    pub result_scope: Option<ResultScope>,
}

#[derive(Clone, Debug)]
pub(crate) struct ResultScope {
    pub table: String,
    pub overridden: Option<String>,
}

impl Site {
    fn new(node: Id, kind: &str, evaluates: bool, tables: Vec<String>, forced: bool) -> Self {
        Self {
            node,
            kind: kind.to_owned(),
            evaluates,
            tables,
            forced,
            enumerated_key: None,
            result_scope: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Variable {
    pub declaration: Id,
    pub expression: Id,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ResetRole {
    Modifier,
    Table,
    // KEEPFILTERS intersects the destination, not the original selection.
    Remapped,
    // Unshadowed ALLSELECTED(column) ignores cross-filters when materialized,
    // but applying its values back to the column leaves those filters in place.
    SelectedColumn,
    Scalar,
}

struct PlacementReset {
    call: Id,
    input: Span,
    modifier: Id,
    scoped: bool,
}

pub(crate) struct Plan {
    pub ast: Ast,
    pub model: Model,
    pub bindings: IndexMap<String, Value>,
    pub variables: IndexMap<Id, Variable>,
    pub parameters: Vec<Id>,
    pub sites: Vec<Site>,
    pub target_owners: IndexMap<Id, String>,
    nested_filter_sites: Option<IndexMap<Id, Vec<Id>>>,
    placement_resets: Vec<PlacementReset>,
    context_ranks: HashSet<Span>,
    context_sort_aliases: HashSet<String>,
    pub tops: Vec<Id>,
    pub aliases: IndexMap<String, Id>,
    pub highlight_outputs: Vec<HighlightOutput>,
    pub analysis: Value,
    pub evaluate: Option<Id>,
    pub output: Option<Id>,
    pub output_join_lefts: Vec<Id>,
    pub highlight_site: Option<Id>,
    pub output_ranks: IndexMap<usize, Span>,
    pub dynamic_sort_sites: Vec<Site>,
    pub rank_only_owners: HashMap<usize, Span>,
    pub grain_scalars: HashSet<usize>,
    pub shared_bound_scalars: HashSet<usize>,
    pub inline_top_counts: Vec<(Span, bool, Vec<String>)>,
    pub iterator_ranks: Vec<(Id, bool, Vec<String>)>,
    pub grain_table_spans: HashSet<Span>,
    pub shared_top_count_tables: HashSet<Span>,
    pub top_after_output: bool,
    pub ranked_packet: bool,
    pub packet_sites: IndexMap<Id, Vec<Id>>,
    pub filter_only_packet: bool,
    locals: HashSet<String>,
    syntax_measures: HashSet<Id>,
    local_measures: HashSet<String>,
    has_hints: bool,
    state: AnalysisState,
}

#[derive(Default)]
struct AnalysisState {
    diagnostics: Vec<Value>,
    ambiguous: bool,
    pairable: HashSet<Id>,
    visited: HashSet<(usize, bool, bool)>,
    materialized_inputs: HashSet<Id>,
    context_projections: HashSet<Id>,
    iterator_scopes: HashSet<Id>,
    count_only_expressions: HashSet<Span>,
    top_count_variables: HashMap<usize, bool>,
    required_scalars: HashSet<usize>,
    required_locals: IndexMap<usize, Variable>,
    card_scalars: HashSet<Id>,
    card_placements: HashMap<Id, &'static str>,
    local_count_variables: IndexMap<usize, Variable>,
    reset_scalars: Vec<(Id, Option<Id>)>,
    grain_visited: HashSet<(usize, Option<usize>)>,
    grain_expressions: HashSet<Span>,
    generator_bounds: HashSet<usize>,
    direct_grain_tables: Vec<Variable>,
    evaluation_dependencies: HashMap<Span, bool>,
    context_free_lists: HashMap<Span, bool>,
    context_reads: HashMap<Span, bool>,
}

fn contains(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn distinct(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names.into_iter().filter(|n| seen.insert(key(n))).collect()
}

fn eq(a: &str, b: &str) -> bool {
    key(a) == key(b)
}

impl Plan {
    pub(crate) fn new(dax: String, config: &Value, schema: &Value) -> Result<Self, String> {
        let has_hints = dax.contains("@dax-interact:");
        let ast = Ast::new(dax);
        let evaluate = ast
            .children(ast.root())
            .into_iter()
            .find(|&n| ast.kind(n) == EvaluateStatement);
        let mut plan = Self {
            ast,
            model: Model::new(schema)?,
            has_hints,
            evaluate,
            bindings: IndexMap::new(),
            variables: IndexMap::new(),
            parameters: vec![],
            sites: vec![],
            target_owners: IndexMap::new(),
            nested_filter_sites: None,
            placement_resets: vec![],
            context_ranks: HashSet::new(),
            context_sort_aliases: HashSet::new(),
            tops: vec![],
            aliases: IndexMap::new(),
            highlight_outputs: vec![],
            analysis: Value::Null,
            output: None,
            output_join_lefts: vec![],
            highlight_site: None,
            output_ranks: IndexMap::new(),
            dynamic_sort_sites: vec![],
            rank_only_owners: HashMap::new(),
            grain_scalars: HashSet::new(),
            shared_bound_scalars: HashSet::new(),
            inline_top_counts: vec![],
            iterator_ranks: vec![],
            grain_table_spans: HashSet::new(),
            shared_top_count_tables: HashSet::new(),
            top_after_output: false,
            ranked_packet: false,
            packet_sites: IndexMap::new(),
            filter_only_packet: false,
            locals: HashSet::new(),
            syntax_measures: HashSet::new(),
            local_measures: HashSet::new(),
            state: AnalysisState::default(),
        };
        plan.analyze(config);
        plan.state = AnalysisState::default();
        Ok(plan)
    }

    pub(crate) fn report(
        &self,
        code: &str,
        message: &str,
        hint: &str,
        span: Span,
        severity: &str,
    ) -> Value {
        json!({
            "code": code,
            "severity": severity,
            "span": self.ast.source_span(span),
            "message": message,
            "fixHint": hint
        })
    }

    pub(crate) fn filter_target(
        &self,
        site: &Site,
        forced: bool,
        reaches: impl FnOnce(&[String]) -> bool,
    ) -> bool {
        if forced {
            return site.forced;
        }
        site.evaluates || self.syntax_target(site) || reaches(&site.tables)
    }

    pub(crate) fn syntax_target(&self, site: &Site) -> bool {
        self.model.schema.is_null()
            && (Some(site.node) == self.output && site.kind == "SUMMARIZECOLUMNS"
                || site.kind == "CALCULATETABLE"
                    && !self.ast.ancestors(site.node).iter().any(|&i| {
                        matches!(
                            self.ast.kind(i),
                            VariableDeclaration | QueryVariableDefinition
                        )
                    }))
    }

    fn diagnostic(&mut self, code: &str, message: &str, hint: &str, node: Id, severity: &str) {
        self.state.diagnostics.push(self.report(
            code,
            message,
            hint,
            self.ast.span(node),
            severity,
        ));
    }

    fn ambiguous(&mut self, node: Id) {
        self.state.ambiguous = true;
        self.diagnostic(
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
            "Cannot infer filter scope here.",
            "Use a filterSlot parameter or a filter-target hint.",
            node,
            "warning",
        );
    }

    fn nodes(&self, e: Id) -> impl Iterator<Item = Id> + use<> {
        std::iter::once(e).chain(self.ast.descendants(e))
    }

    fn parent_kind(&self, id: Id) -> Option<NodeKind> {
        self.ast.parent(id).map(|p| self.ast.kind(p))
    }

    fn order_items(&self) -> Vec<Id> {
        self.evaluate
            .into_iter()
            .flat_map(|e| self.ast.order_by_items(e))
            .collect()
    }

    fn qualified(&self, id: Id) -> Option<(&str, &str)> {
        self.ast.qualified_name(id)
    }

    fn same_column(&self, left: Id, right: Id) -> bool {
        matches!(
            (self.qualified(left), self.qualified(right)),
            (Some((t, c)), Some((table, column))) if eq(t, table) && eq(c, column)
        )
    }

    pub(crate) fn operator(&self, id: Id) -> &str {
        self.ast
            .tree
            .children(ast::node(id))
            .iter()
            .find_map(|child| child.token())
            .map_or("", |token| {
                self.ast.tree.tokens[token.index()]
                    .span
                    .text(self.ast.dax())
            })
    }

    pub(crate) fn is_parameter(&self, id: Id) -> bool {
        self.ast.kind(id) == PrefixUnaryExpression && self.ast.text(id).starts_with('@')
    }

    pub(crate) fn parameter_name(&self, id: Id) -> &str {
        self.ast.expr(id).map_or("", |n| self.ast.text(n))
    }

    fn analyze(&mut self, config: &Value) {
        let root = self.ast.root();
        let errors = self.ast.errors();
        let parsed = errors.is_empty();
        for (span, message) in errors {
            self.state.diagnostics.push(self.report(
                "DAXR1000_PARSE",
                message,
                "Correct the DAX syntax.",
                span,
                "error",
            ));
        }
        let unsupported_query = self.evaluate.is_none()
            || self
                .ast
                .children(root)
                .into_iter()
                .filter(|&n| matches!(self.ast.kind(n), EvaluateStatement | UnknownStatement))
                .count()
                != 1
            || self.evaluate.is_some_and(|e| {
                self.ast
                    .children(e)
                    .into_iter()
                    .any(|n| self.ast.kind(n) == VisualShapeClause)
            });
        if unsupported_query {
            self.diagnostic(
                "DAXR1001_QUERY",
                "Expected a single ordinary EVALUATE.",
                "Split the query.",
                root,
                "error",
            );
        }
        if self.model.schema.is_null() {
            self.diagnostic(
                "DAXR3001_SCHEMA_UNAVAILABLE",
                "Using syntax-only analysis.",
                "Supply a model schema for relationship propagation.",
                root,
                "warning",
            );
        }
        let mut names = vec![];
        if let Some(bindings) = config["parameters"].as_object() {
            for (name, binding) in bindings {
                let duplicate = self.bindings.contains_key(&key(name));
                if !duplicate {
                    self.bindings.insert(key(name), binding.clone());
                    names.push((name, binding));
                }
                if duplicate
                    || !matches!(
                        binding["kind"].as_str(),
                        Some("filterValues" | "filterTable" | "filterSlot" | "scalar")
                    )
                    || (!binding["onEmpty"].is_null()
                        && !matches!(
                            binding["onEmpty"].as_str(),
                            Some("useDefault" | "elide" | "error")
                        ))
                {
                    self.diagnostic(
                        "DAXR2021_BINDING",
                        &format!("Invalid binding @{name}."),
                        "Check kind and onEmpty.",
                        root,
                        "error",
                    );
                }
            }
        }
        let resets = parsed.then(|| self.collect_declarations());
        let (columns, complete, grouping_keys_complete, projections) =
            self.output_columns(parsed && !unsupported_query);
        if let Some(resets) = resets {
            for (name, binding) in names {
                self.validate_binding(name, binding);
            }
            if !self.model.schema.is_null() {
                self.validate_references();
            }
            if let Some(e) = self.evaluate.and_then(|e| self.ast.expr(e)) {
                self.visit(e, true, "", true);
            }
            for item in self.order_items() {
                if let Some(expr) = self.ast.expr(item) {
                    let span = self.ast.span(expr);
                    self.output_ranks.insert(span.start, span);
                    self.visit_table_dependencies(expr, true, false);
                    if self.order_evaluates(expr) {
                        self.sites
                            .push(Site::new(expr, "ranking", true, vec![], false));
                    }
                }
            }
            for v in self.variables.values().copied().collect::<Vec<_>>() {
                if self.filter_only_packet && self.ast.total_var_uses(v.declaration) == 0 {
                    continue;
                }
                self.register_scalar(
                    v,
                    self.state
                        .required_scalars
                        .contains(&self.ast.span(v.expression).start),
                );
            }
            for v in self
                .state
                .required_locals
                .values()
                .copied()
                .collect::<Vec<_>>()
            {
                self.register_scalar(v, true);
            }
            if !self.state.local_count_variables.is_empty()
                || !self.output_ranks.is_empty()
                || !self.state.top_count_variables.is_empty()
            {
                self.classify_top_variables();
            }
            self.finish_sites();
            self.index_packet_sites();
            if let Some(targets) = config["targets"].as_object().filter(|map| !map.is_empty()) {
                self.resolve_targets(targets);
            }
            self.finish_resets();
            self.diagnose_resets(resets);
        }
        self.dynamic_sort_sites = self
            .sites
            .iter()
            .cloned()
            .map(|s| self.without_output_ranks(s))
            .collect();
        let mut variables = vec![];
        for v in self.variables.values().copied().collect::<Vec<_>>() {
            let e = v.expression;
            let evaluates = if self.is_table(e) {
                self.evaluates(e)
            } else {
                self.depends_on_evaluation(e)
            };
            let classification = if matches!(
                self.ast.function(e),
                "TREATAS" | "FILTER" | "ALL" | "KEEPFILTERS"
            ) {
                "filterTable"
            } else if evaluates {
                "evaluation"
            } else {
                "dimensionGrain"
            };
            variables.push(json!({
                "name": self.ast.name(v.declaration),
                "classification": classification,
                "tables": self.tables(e)
            }));
        }
        self.register_highlights(projections);
        self.validate_outputs(config, &columns, complete);
        let valid = self
            .state
            .diagnostics
            .iter()
            .all(|d| d["severity"] != "error");
        let automatic = !self.state.ambiguous && !self.sites.is_empty();
        let explicit = self
            .bindings
            .values()
            .any(|b| !b.is_null() && b["kind"] != "scalar");
        let single = valid && self.highlight_outputs.iter().any(HighlightOutput::can_pair);
        if !single && let Some(expr) = self.evaluate.and_then(|e| self.ast.expr(e)) {
            self.diagnostic(
                "DAXR3011_NO_HIGHLIGHT",
                "No safe paired output projection.",
                if self.ranked_packet {
                    "Expose ranked values in a pairable summary; separate highlights can change the winners."
                } else {
                    "Use dualQuery or expose a recalculable measure or expression."
                },
                expr,
                "info",
            );
        }
        for trivia in &self.ast.tree.trivia {
            if trivia.span.text(self.ast.dax()) == "/*__FILTER_ARGUMENTS__*/" {
                self.state.diagnostics.push(self.report(
                    "DAXR3040_RAYFIN_FILTER_MARKER",
                    "Rayfin filter marker is not used for placement.",
                    "Remove it after verifying the interaction wiring.",
                    trivia.span.into(),
                    "info",
                ));
            }
        }
        let sort = valid && !self.state.ambiguous && self.tops.len() <= 1 && self.output.is_some();
        let tier = if !valid || (!automatic && !explicit && self.parameters.is_empty()) {
            "Incompatible"
        } else if self.parameters.is_empty() {
            "Canonical"
        } else if !automatic || self.bindings.values().any(|b| b["kind"] == "filterSlot") {
            "Parameterized"
        } else {
            "Hybrid"
        };
        self.analysis = json!({
            "tier": tier,
            "capabilities": {
                "crossFilter": valid && (automatic || explicit),
                "singleQueryHighlight": single,
                "dynamicSort": sort,
                "topNPaging": false
            },
            "variables": variables,
            "outputColumnsComplete": complete,
            "diagnostics": self.state.diagnostics
        });
        self.analysis["outputColumns"] = Value::Array(columns);
        if grouping_keys_complete {
            self.analysis["groupingKeysComplete"] = true.into();
        }
    }
}

impl Plan {
    fn collect_declarations(&mut self) -> Vec<Id> {
        let mut resets = vec![];
        let mut names = HashSet::new();
        for n in self.ast.descendants(self.ast.root()) {
            match self.ast.kind(n) {
                MeasureDefinition => {
                    if let Some(name) = self
                        .ast
                        .children(n)
                        .first()
                        .and_then(|&q| self.qualified(q))
                        .map(|(_, m)| key(m))
                    {
                        self.local_measures.insert(name);
                    }
                }
                VariableDeclaration | QueryVariableDefinition if self.in_query_chain(n) => {
                    let name = self.ast.name(n);
                    if !names.insert((self.ast.parent(n), key(name))) {
                        self.diagnostic(
                            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                            &format!("Shadowed VAR {name}."),
                            "Use unique VAR names.",
                            n,
                            "error",
                        );
                    } else if let Some(expression) = self.ast.expr(n) {
                        self.variables.insert(
                            n,
                            Variable {
                                declaration: n,
                                expression,
                            },
                        );
                    }
                }
                PrefixUnaryExpression if self.is_parameter(n) => {
                    if self.in_definition(n) {
                        self.diagnostic(
                            "DAXR2021_BINDING",
                            "Parameters in model definitions are unsupported.",
                            "Move the binding into a query VAR.",
                            n,
                            "error",
                        );
                    } else {
                        self.parameters.push(n);
                        if !self.bindings.contains_key(&key(self.parameter_name(n))) {
                            self.diagnostic(
                                "DAXR2020_UNBOUND_REQUIRED_PARAMETER",
                                &format!("Unbound {}.", self.ast.text(n)),
                                "Add a matching parameters entry.",
                                n,
                                "error",
                            );
                        }
                    }
                }
                CallExpression => match self.ast.function(n) {
                    "FILTER" if self.bound_row_source(n) => self.mark_materialized_input(n),
                    "REMOVEFILTERS" | "ALL" | "ALLEXCEPT" | "ALLNOBLANKROW"
                    | "ALLCROSSFILTERED" | "ALLSELECTED" => resets.push(n),
                    "SELECTCOLUMNS" | "ADDCOLUMNS" | "ROW" | "SUMMARIZECOLUMNS" | "SUMMARIZE"
                    | "GROUPBY" | "DATATABLE" => {
                        let mut aliases = HashSet::new();
                        for flag in self.ast.rollup_flags(n) {
                            if !aliases.insert(key(self.ast.name(flag))) {
                                self.ambiguous(n);
                            }
                        }
                        for p in self.ast.projections(n) {
                            if !aliases.insert(key(&p.alias)) {
                                self.ambiguous(n);
                            }
                        }
                        self.locals.extend(aliases);
                    }
                    "GENERATESERIES" => {
                        self.locals.insert("VALUE".into());
                    }
                    "CALENDAR" | "CALENDARAUTO" => {
                        self.locals.insert("DATE".into());
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        resets
    }

    // Follow the table input through wrappers, not their scalar expressions.
    fn mark_materialized_input(&mut self, input: Id) {
        let mut pending = vec![(input, false)];
        while let Some((input, filter_source)) = pending.pop() {
            let kind = self.ast.function(input);
            // These operators already supply context to their inline input.
            if !filter_source && matches!(kind, "ADDCOLUMNS" | "DISTINCT" | "SUMMARIZE") {
                continue;
            }
            if self.ast.kind(input) == QualifiedName
                || !self.state.materialized_inputs.insert(input)
            {
                continue;
            }
            let filter_source = filter_source || kind == "FILTER";
            let args = self.ast.args(input);
            let tables = match kind {
                "TOPN" => args.get(1..2),
                "NATURALINNERJOIN" | "NATURALLEFTOUTERJOIN" => Some(args.as_slice()),
                "FILTER" | "CALCULATETABLE" | "SELECTCOLUMNS" | "ADDCOLUMNS" | "DISTINCT"
                | "SUMMARIZE" => args.get(..1),
                _ => None,
            };
            for &table in tables.unwrap_or_default() {
                pending.push((self.resolve_input(table), filter_source));
            }
        }
    }

    fn diagnose_resets(&mut self, resets: Vec<Id>) {
        // Iterator inputs and VAR initializers precede their consumers.
        let mut preserved_selections = HashSet::new();
        for reset in resets {
            let function = self.ast.function(reset);
            let args = self.ast.args(reset);
            let mut comparison_tables = self.tables(reset);
            let role = match function {
                "ALLSELECTED" => {
                    let Some(role) = self.selection_role(
                        reset,
                        &args,
                        &mut comparison_tables,
                        &preserved_selections,
                    ) else {
                        preserved_selections.insert(reset);
                        continue;
                    };
                    role
                }
                "ALLEXCEPT" if self.preserves_all_fields(reset, &args) => continue,
                "ALL" | "ALLEXCEPT" | "ALLNOBLANKROW" if !args.is_empty() => ResetRole::Table,
                _ => ResetRole::Modifier,
            };
            if self.scoped_reset(reset, role, &comparison_tables) {
                continue;
            }
            let names = |args: &[Id]| {
                args.iter()
                    .map(|&a| self.ast.text(a))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let target = match (function, args.as_slice()) {
                (_, []) => "all tables".to_owned(),
                ("ALLEXCEPT", [table, except @ ..]) if !except.is_empty() => {
                    format!("{} except {}", self.ast.text(*table), names(except))
                }
                ("ALLCROSSFILTERED", [table]) => {
                    let table = self.ast.text(*table);
                    format!("{table}, including filters propagated to {table}")
                }
                _ => names(&args),
            };
            self.diagnostic(
                "DAXR3010_FILTER_RESET",
                &format!("{function} can clear interactions on {target}."),
                "Check the intended filter scope.",
                reset,
                "warning",
            );
        }
    }

    // As a modifier ALLEXCEPT also clears filters on the expanded table.
    // Only a schema can establish that the exceptions cover every field.
    fn preserves_all_fields(&self, reset: Id, args: &[Id]) -> bool {
        let ast = &self.ast;
        let Some((&table, except)) = args.split_first() else {
            return false;
        };
        let expr = self.consumer_expression(reset);
        if !parameters::argument_call(ast, expr).is_some_and(|call| {
            matches!(ast.function(call), "CALCULATE" | "CALCULATETABLE")
                && parameters::is_filter_argument(ast, expr)
        }) {
            return false;
        }
        let base = ast.name(table);
        let columns = list(&self.model.schema["columns"]);
        let expanded = self.model.expanded_tables(base);
        // A relationship activated for this expression can expand the table
        // beyond the active lookups recorded in the schema.
        for call in ast.ancestors(reset) {
            if !matches!(ast.function(call), "CALCULATE" | "CALCULATETABLE") {
                continue;
            }
            let args = ast.args(call);
            let Some((&value, filters)) = args.split_first() else {
                continue;
            };
            if !ast.span(value).contains(ast.span(reset)) {
                continue;
            }
            for &arg in filters {
                let modifier = ast.unwrap(arg);
                if ast.function(modifier) == "USERELATIONSHIP"
                    && let [a, b] = ast.args(modifier)[..]
                    && let (Some(a), Some(b)) = (self.qualified(a), self.qualified(b))
                    && [(a, b), (b, a)].into_iter().any(|(base, lookup)| {
                        expanded.contains(&key(base.0))
                            && !expanded.contains(&key(lookup.0))
                            && self.model.inactive_lookup(base, lookup)
                    })
                {
                    return false;
                }
            }
        }
        columns.iter().any(|c| model::same(&c["table"], base))
            && columns.iter().all(|column| {
                let table = column["table"].as_str().unwrap();
                !expanded.contains(&key(table))
                    || except.iter().any(|&id| {
                        eq(ast.name(id), table)
                            && self
                                .qualified(id)
                                .is_none_or(|(_, name)| model::same(&column["name"], name))
                    })
            })
    }

    fn iterator_input(&self, call: Id, reset: Id) -> Option<(Id, bool)> {
        let ast = &self.ast;
        let function = ast.function(call);
        if function.is_empty() {
            return None;
        }
        let mut slots = ast.tree.argument_slots(ast::node(call));
        let input = slots.nth(usize::from(function == "TOPN"))??;
        // Count omitted slots too: CONCATENATEX can omit the delimiter before
        // a per-row order expression. RANKX value and PERCENTILEX K are scalars.
        let offset = slots
            .position(|arg| arg.is_some_and(|a| ast.span(a.index()).contains(ast.span(reset))))?;
        let per_row = match function {
            "ADDCOLUMNS" | "SELECTCOLUMNS" => offset % 2 == 1,
            "SUMMARIZE" | "GROUPBY" => ast
                .projections(call)
                .iter()
                .any(|p| ast.span(p.expression).contains(ast.span(reset))),
            "CONCATENATEX" | "TOPN" => offset % 2 == 0,
            "LINESTX" => true,
            "XIRR" | "XNPV" => offset < 2,
            "FILTER" | "GENERATE" | "GENERATEALL" | "RANKX" | "SUMX" | "COUNTX" | "COUNTAX"
            | "AVERAGEX" | "GEOMEANX" | "MINX" | "MAXX" | "PRODUCTX" | "MEDIANX" | "STDEVX.S"
            | "STDEVX.P" | "FIRSTNONBLANK" | "LASTNONBLANK" | "VARX.S" | "VARX.P"
            | "FIRSTNONBLANKVALUE" | "LASTNONBLANKVALUE" | "PERCENTILEX.INC"
            | "PERCENTILEX.EXC" => offset == 0,
            _ if !table_function(function)
                && !scalar_function(function)
                && self.is_table(input.index()) =>
            {
                // An unclassified table-first call might iterate its input,
                // but cannot prove that it hides an outer shadow.
                return Some((input.index(), false));
            }
            _ => false,
        };
        per_row.then_some((input.index(), true))
    }

    // These operators retain the input columns and cannot add rows.
    fn shadow_source(&self, input: Id) -> Id {
        let mut source = self.resolve_input(input);
        let mut seen = HashSet::new();
        while seen.insert(source) {
            let index = match self.ast.function(source) {
                "FILTER" | "KEEPFILTERS" | "DISTINCT" | "ADDCOLUMNS" => 0,
                "TOPN" => 1,
                _ => break,
            };
            let Some(&inner) = self.ast.args(source).get(index) else {
                break;
            };
            source = self.resolve_input(inner);
        }
        source
    }

    // Walk from the innermost iterator out. Only the first shadow for each
    // column applies, even when it preserves the current selection.
    fn selection_role(
        &self,
        reset: Id,
        selected: &[Id],
        comparison_tables: &mut Vec<String>,
        preserved_selections: &HashSet<Id>,
    ) -> Option<ResetRole> {
        let ast = &self.ast;
        let covers = |scope: Id, target: Id| {
            eq(ast.name(scope), ast.name(target))
                && self
                    .qualified(scope)
                    .is_none_or(|(_, a)| self.qualified(target).is_some_and(|(_, b)| eq(a, b)))
        };
        let covered = |target: Id, preserved: &[Id]| {
            preserved.iter().any(|&p| covers(p, target))
                || self.qualified(target).is_none()
                    && self.all_columns_preserved(ast.name(target), preserved)
        };
        let mut preserved = Vec::new();
        let wider_role = if selected.is_empty() {
            ResetRole::Modifier
        } else {
            ResetRole::Table
        };
        // Local declarations aren't in the query-chain variable map. Unlike
        // a query VAR, a measure-local VAR inherits the caller's context.
        if !selected.is_empty()
            && self.inside_ignored_declaration(reset, ast.root())
            && !self.in_definition(reset)
            && !self.filtered_at(reset, comparison_tables)
        {
            return Some(ResetRole::Table);
        }
        for call in ast.ancestors(reset) {
            // A materialized selection excluded from injection can replace
            // the consumer's filters even when used only as a CALCULATE filter.
            if !selected.is_empty()
                && let Some(&variable) = self.variables.get(&call)
                && (self.ignored(variable) || self.sites.iter().any(|s| s.forced))
                && !self.filtered_at(reset, comparison_tables)
            {
                return Some(ResetRole::Table);
            }
            let Some((input, definite_iterator)) = self.iterator_input(call, reset) else {
                continue;
            };
            let mut source = self.shadow_source(input);
            if ast.function(source) == "TREATAS"
                && let [values, target] = ast.args(source)[..]
            {
                let values = self.shadow_source(values);
                let column = match ast.function(values) {
                    "VALUES" => ast.args(values).first().copied(),
                    "" => Some(values),
                    _ => None,
                };
                if column.is_some_and(|c| self.same_column(c, target)) {
                    source = values;
                }
            }
            let args = ast.args(source);
            let (columns, inherits_filters) = match ast.function(source) {
                "VALUES" => (args.as_slice(), true),
                "ALLSELECTED" => (args.as_slice(), preserved_selections.contains(&source)),
                "" if matches!(
                    ast.kind(source),
                    QuotedName | IdentifierName | QualifiedName
                ) =>
                {
                    (std::slice::from_ref(&source), true)
                }
                "ALL" | "ALLNOBLANKROW" => (args.as_slice(), false),
                // Table-form ALLEXCEPT projects every base column *except*
                // its arguments. Excluded columns can still have outer shadows.
                "ALLEXCEPT" if args.len() > 1 => {
                    if !selected.is_empty()
                        && selected.iter().all(|&target| {
                            !covers(args[0], target)
                                || covered(target, &preserved)
                                || args[1..]
                                    .iter()
                                    .any(|&except| self.same_column(except, target))
                        })
                    {
                        continue;
                    }
                    (&args[..1], false)
                }
                "TREATAS" if args.len() > 1 => (&args[1..], false),
                "GENERATESERIES" | "CALENDAR" | "CALENDARAUTO" | "DATATABLE" | "ROW" => continue,
                "" if ast.kind(source) == TableConstructorExpression => continue,
                // A direct projection can carry lineage. A table result alone
                // isn't enough (e.g. FIRSTDATE coerced to a scalar in DATEDIFF).
                _ if !definite_iterator
                    && !(ast.function(source) == "SELECTCOLUMNS"
                        && ast
                            .projections(source)
                            .iter()
                            .any(|p| self.qualified(p.expression).is_some())) =>
                {
                    continue;
                }
                // Unclassified inputs may project a wider shadow with lineage.
                _ => {
                    if selected.is_empty() {
                        comparison_tables.extend(self.tables(source));
                    }
                    return Some(wider_role);
                }
            };
            if inherits_filters && self.filtered_at(source, &self.tables(source)) {
                if !definite_iterator {
                    continue;
                }
                preserved.extend_from_slice(columns);
                if !selected.is_empty()
                    && selected.iter().all(|&target| covered(target, &preserved))
                {
                    return None;
                }
                continue;
            }
            for &column in columns {
                if covered(column, &preserved) {
                    continue;
                }
                if selected.is_empty() {
                    // Only widened shadows matter to a global denominator.
                    comparison_tables.push(ast.name(column).to_owned());
                } else if selected.iter().any(|&target| {
                    covers(target, column) || covers(column, target) && !covered(target, &preserved)
                }) {
                    return Some(wider_role);
                }
            }
        }
        // Multiple columns are a projection of ALLSELECTED(table).
        match selected {
            [] if !comparison_tables.is_empty() => Some(ResetRole::Modifier),
            &[target] if self.qualified(target).is_some() && !covered(target, &preserved) => {
                Some(ResetRole::SelectedColumn)
            }
            _ => None,
        }
    }

    fn all_columns_preserved(&self, table: &str, preserved: &[Id]) -> bool {
        let covered = |field: &Value| {
            preserved.iter().any(|&p| {
                self.qualified(p)
                    .is_some_and(|(t, name)| eq(t, table) && model::same(field, name))
            })
        };
        let mut fields = list(&self.model.schema["columns"])
            .iter()
            .filter(|c| model::same(&c["table"], table))
            .peekable();
        fields.peek().is_some()
            && fields.all(|c| covered(&c["name"]))
            && list(&self.model.schema["relationships"]).iter().all(|r| {
                (!model::same(&r["fromTable"], table) || covered(&r["fromColumn"]))
                    && (!model::same(&r["toTable"], table) || covered(&r["toColumn"]))
            })
    }

    // Follow the reset's result, not arbitrary descendants of a filter or denominator.
    // A shared VAR is safe only when every consumer has a recognized role.
    fn scoped_reset(&self, reset: Id, role: ResetRole, comparison_tables: &[String]) -> bool {
        use ResetRole::*;

        let ast = &self.ast;
        let mut pending = vec![(reset, role)];
        let mut seen = HashSet::new();
        while let Some((node, role)) = pending.pop() {
            let expr = self.consumer_expression(node);
            let Some(parent) = ast.parent(expr) else {
                return false;
            };
            if matches!(
                ast.kind(parent),
                VariableDeclaration | QueryVariableDefinition
            ) {
                let uses = ast.var_uses(parent);
                if uses.is_empty() {
                    return false;
                }
                if seen.insert((parent, role)) {
                    pending.extend(uses.iter().map(|&id| (id, role)));
                }
                continue;
            }
            if role == Scalar && ast.kind(parent) == BinaryExpression {
                if self.operator(parent) == "/"
                    && let [left, right] = ast.children(parent)[..]
                    && right == expr
                    && self.comparison_value(left, comparison_tables)
                {
                    continue;
                }
                return false;
            }
            let Some(call) = parameters::argument_call(ast, expr) else {
                return false;
            };
            let args = ast.args(call);
            match (role, ast.function(call)) {
                (Table | SelectedColumn | Remapped, "SUMMARIZECOLUMNS" | "ADDMISSINGITEMS")
                    if parameters::is_filter_argument(ast, expr)
                        && self.intersects_reset(call, expr, reset) => {}
                (Table | SelectedColumn | Remapped, "FILTER" | "KEEPFILTERS" | "NONVISUAL")
                    if args.first() == Some(&expr) =>
                {
                    pending.push((call, role))
                }
                (Table | SelectedColumn | Remapped, "TREATAS") if args.first() == Some(&expr) => {
                    if ast.function(reset) == "ALLSELECTED"
                        && let [source] = ast.args(reset)[..]
                        && self.qualified(source).is_some()
                        && !matches!(args[..], [_, target] if self.same_column(source, target))
                    {
                        pending.push((call, Remapped))
                    } else {
                        pending.push((call, role))
                    }
                }
                (SelectedColumn, "TOPN") if args.get(1) == Some(&expr) => {
                    pending.push((call, role))
                }
                (SelectedColumn, "WINDOW")
                    if ast.tree.argument_slots(ast::node(call)).nth(4).flatten()
                        == Some(ast::node(expr)) =>
                {
                    pending.push((call, role))
                }
                (SelectedColumn, "CALCULATETABLE") if args.first() == Some(&expr) => {
                    pending.push((call, role))
                }
                (SelectedColumn, "CALCULATE" | "CALCULATETABLE")
                    if parameters::is_filter_argument(ast, expr) => {}
                (Modifier | Table | Remapped, "CALCULATE" | "CALCULATETABLE")
                    if parameters::is_filter_argument(ast, expr) =>
                {
                    if role == Table && ast.function(ast.unwrap(expr)) == "KEEPFILTERS" {
                        continue;
                    }
                    pending.push((
                        call,
                        if ast.function(call) == "CALCULATE" {
                            Scalar
                        } else {
                            Table
                        },
                    ));
                }
                (
                    Table | SelectedColumn | Remapped,
                    "COUNTROWS" | "SUMX" | "AVERAGEX" | "MINX" | "MAXX",
                ) if args.first() == Some(&expr) => pending.push((call, Scalar)),
                (Scalar, "DIVIDE")
                    if args.get(1) == Some(&expr)
                        && !ast.has_omitted_argument(call)
                        && self.comparison_value(args[0], comparison_tables) => {}
                (Table | SelectedColumn | Remapped, "RANKX") if args.first() == Some(&expr) => {
                    // RANKX(table, expression, [value], ...) defaults value to expression.
                    let mut slots = ast.tree.argument_slots(ast::node(call));
                    let Some(Some(expression)) = slots.nth(1) else {
                        return false;
                    };
                    let value = slots.next().flatten().unwrap_or(expression);
                    if !self.comparison_value(value.index(), comparison_tables) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }

    // A filter argument alone is insufficient: an outer ROW can receive the
    // interaction without the nested summary ever getting KEEPFILTERS.
    fn intersects_reset(&self, call: Id, arg: Id, reset: Id) -> bool {
        let Some(site) = self
            .sites
            .iter()
            .find(|s| s.node == call && s.kind == self.ast.function(call))
        else {
            return false;
        };
        let tables = self.tables(reset);
        let target = self.cluster_target(arg);
        let kept = self.ast.function(self.ast.unwrap(target)) == "KEEPFILTERS";
        if !kept && self.nested_override(call) {
            return false;
        }
        let cluster = self.cluster_tables(target);
        !tables.is_empty()
            && tables
                .iter()
                .all(|table| kept || cluster.iter().any(|t| eq(t, table)))
            && self.receives_filters_from(site, &tables)
    }

    fn receives_filters_from(&self, site: &Site, tables: &[String]) -> bool {
        let forced = self.sites.iter().any(|s| s.forced);
        self.filter_target(site, forced, |targets| {
            !tables.is_empty()
                && tables
                    .iter()
                    .all(|table| targets.iter().any(|t| self.model.reaches(table, t)))
        })
    }

    pub(crate) fn nested_override(&self, call: Id) -> bool {
        self.ast
            .ancestors(call)
            .iter()
            .any(|&c| matches!(self.ast.function(c), "CALCULATE" | "CALCULATETABLE"))
    }

    pub(crate) fn cluster_target(&self, arg: Id) -> Id {
        let u = self.ast.unwrap(arg);
        if self.ast.function(u) == "NONVISUAL"
            && let [inner] = self.ast.args(u)[..]
        {
            inner
        } else {
            arg
        }
    }

    pub(crate) fn cluster_tables(&self, target: Id) -> Vec<String> {
        let mut e = self.ast.unwrap(target);
        let mut seen = HashSet::new();
        while self.ast.kind(e) == IdentifierName
            && seen.insert(e)
            && let Some(v) = self.resolve_variable(e, true)
        {
            e = self.ast.unwrap(v.expression);
        }
        self.tables(e)
    }

    // A VAR is evaluated at its initializer, not where an alias is read.
    fn filtered_at(&self, value: Id, tables: &[String]) -> bool {
        self.sites.iter().any(|site| {
            self.ast.span(site.node).contains(self.ast.span(value))
                && self.receives_filters_from(site, tables)
        })
    }

    fn comparison_value(&self, expr: Id, tables: &[String]) -> bool {
        let value = self.resolve_input(expr);
        if !self.filtered_at(value, tables) {
            return false;
        }
        match self.ast.kind(value) {
            BracketedName | QualifiedName => self.evaluates(value),
            CallExpression if aggregate(self.ast.function(value)) => {
                let [arg] = self.ast.args(value)[..] else {
                    return false;
                };
                matches!(
                    self.ast.kind(arg),
                    QualifiedName | QuotedName | IdentifierName
                ) && !self.ast.is_variable(arg)
                    && !tables.is_empty()
                    && tables
                        .iter()
                        .all(|table| self.model.reaches(table, self.ast.name(arg)))
            }
            _ => false,
        }
    }

    fn validate_binding(&mut self, name: &str, binding: &Value) {
        let root = self.ast.root();
        let sites = self
            .parameters
            .iter()
            .copied()
            .filter(|&n| eq(self.parameter_name(n), name))
            .collect::<Vec<_>>();
        if sites.is_empty() {
            self.diagnostic(
                "DAXR2022_UNUSED_PARAMETER",
                &format!("Unused binding @{name}."),
                "Remove the unused binding.",
                root,
                "warning",
            );
        }
        if binding.is_null() {
            return;
        }
        let fields = filters::fields(binding);
        let kind = binding["kind"].as_str().unwrap_or("");
        if fields.iter().any(|f| {
            f.is_null()
                || !self.model.schema.is_null()
                    && self
                        .model
                        .column(
                            f["table"].as_str().unwrap_or(""),
                            f["column"].as_str().unwrap_or(""),
                        )
                        .is_none()
        }) || kind == "filterValues" && fields.is_empty()
            || binding["onEmpty"] == "useDefault" && parameters::empty(&binding["default"])
        {
            self.diagnostic(
                "DAXR2021_BINDING",
                &format!("Invalid fields or missing default for @{name}."),
                "Check the binding against the model.",
                sites.first().copied().unwrap_or(root),
                "error",
            );
        } else {
            for p in sites {
                if !parameters::compatible(self, p, binding) {
                    self.diagnostic(
                        "DAXR2021_BINDING",
                        &format!("Incompatible {kind} position for @{name}."),
                        "Match scalar, TREATAS constructor or filter argument to the binding kind.",
                        p,
                        "error",
                    );
                }
            }
        }
    }

    fn table_exists(&self, name: &str) -> bool {
        list(&self.model.schema["tables"])
            .iter()
            .any(|t| t["name"].as_str().is_some_and(|n| eq(n, name)))
    }

    fn validate_references(&mut self) {
        for n in self.ast.descendants(self.ast.root()) {
            let name = self.ast.name(n);
            let unknown = match self.ast.kind(n) {
                QualifiedName => self.qualified(n).is_some_and(|(t, c)| {
                    self.model.column(t, c).is_none()
                        && (self.parent_kind(n) == Some(VariationExpression)
                            || !self.is_measure_in_table(t, c))
                }),
                QuotedName if self.parent_kind(n) != Some(QualifiedName) => {
                    !self.table_exists(name)
                }
                BracketedName if self.ast.is_unqualified_member(n) => {
                    !self.locals.contains(&key(name))
                        && !self.is_measure(name)
                        && !list(&self.model.schema["columns"])
                            .iter()
                            .any(|c| c["name"].as_str().is_some_and(|s| eq(s, name)))
                }
                IdentifierName
                    if !self.in_definition(n)
                        && self.table_reference(self.consumer_expression(n)) =>
                {
                    !self.ast.is_variable(n) && !self.table_exists(name)
                }
                _ => false,
            };
            if unknown {
                let suggestion = match self.ast.kind(n) {
                    QualifiedName => self
                        .qualified(n)
                        .and_then(|(t, c)| self.model.suggest_member(Some(t), c, false)),
                    BracketedName => self.model.suggest_member(None, name, false),
                    _ => self.model.suggest_table(name),
                };
                let hint = suggestion.map(|s| format!("Did you mean {s}?"));
                self.diagnostic(
                    "DAXR1002_UNKNOWN_REFERENCE",
                    &format!("Unknown model reference {}.", self.ast.text(n)),
                    hint.as_deref()
                        .unwrap_or("Correct the reference or refresh the schema."),
                    n,
                    "error",
                );
            }
        }
    }

    fn table_reference(&self, n: Id) -> bool {
        self.parent_kind(n) == Some(EvaluateStatement)
            || self
                .ast
                .ancestors(n)
                .into_iter()
                .find(|&a| self.ast.kind(a) == CallExpression)
                .is_some_and(|a| match self.ast.function(a) {
                    "CALCULATETABLE" => self.ast.args(a).first() == Some(&n),
                    "GENERATE" | "GENERATEALL" => self.ast.args(a).contains(&n),
                    _ => false,
                })
    }

    pub(crate) fn in_definition(&self, n: Id) -> bool {
        self.ast.ancestors(n).into_iter().any(|a| {
            matches!(
                self.ast.kind(a),
                MeasureDefinition | ColumnDefinition | TableDefinition | FunctionDefinition
            )
        })
    }

    fn in_query_chain(&self, d: Id) -> bool {
        self.ast.kind(d) == QueryVariableDefinition
            || self
                .ast
                .ancestors(d)
                .into_iter()
                .find(|&n| {
                    !matches!(
                        self.ast.kind(n),
                        VariableExpression | ReturnClause | ParenthesizedExpression
                    )
                })
                .is_some_and(|a| self.ast.kind(a) == EvaluateStatement)
    }

    fn is_reference(&self, id: Id) -> bool {
        self.ast.kind(id) == IdentifierName
            && !self.ast.parent(id).is_some_and(|p| {
                matches!(self.ast.kind(p), CallExpression | QualifiedName) || self.is_parameter(p)
            })
    }

    pub(crate) fn local_declaration(&self, id: Id) -> Option<Id> {
        if !self.is_reference(id) || self.in_definition(id) {
            return None;
        }
        self.ast
            .var_declaration(id)
            .filter(|&d| self.ast.kind(d) == VariableDeclaration)
    }

    pub(crate) fn encloses(&self, local: Id, node: Id) -> bool {
        self.ast.parent(local).is_some_and(|p| {
            self.ast.kind(p) == VariableExpression
                && contains(self.ast.span(p), self.ast.span(node))
                && self.ast.span(local).end <= self.ast.span(node).start
        })
    }

    pub(crate) fn consumer_expression(&self, mut n: Id) -> Id {
        while let Some(parent) = self.ast.parent(n) {
            match self.ast.kind(parent) {
                ParenthesizedExpression => n = parent,
                ReturnClause if self.parent_kind(parent) == Some(VariableExpression) => {
                    n = self.ast.parent(parent).unwrap()
                }
                _ => break,
            }
        }
        n
    }

    pub(crate) fn resolve_variable(&self, id: Id, locals: bool) -> Option<Variable> {
        let declaration = self.ast.var_declaration(id)?;
        if self.in_definition(id) || !locals && !self.variables.contains_key(&declaration) {
            return None;
        }
        Some(Variable {
            declaration,
            expression: self.ast.expr(declaration)?,
        })
    }

    fn resolve_input(&self, e: Id) -> Id {
        self.follow_input(e, |_| {})
    }

    fn follow_input(&self, mut e: Id, mut visit: impl FnMut(Id)) -> Id {
        let mut seen = HashSet::new();
        loop {
            visit(e);
            match self.ast.kind(e) {
                ParenthesizedExpression | VariableExpression
                    if let Some(inner) = self.ast.expr(e) =>
                {
                    e = inner
                }
                IdentifierName
                    if seen.insert(e)
                        && let Some(v) = self.resolve_variable(e, true) =>
                {
                    visit(v.declaration);
                    e = v.expression
                }
                _ => return e,
            }
        }
    }

    fn visible_uses(&self, v: Variable) -> Vec<Id> {
        self.ast
            .var_uses(v.declaration)
            .iter()
            .copied()
            .filter(|&id| !self.in_definition(id))
            .collect()
    }

    fn unhinted_input(&self, input: Id) -> Option<Id> {
        let id = self.ast.unwrap(input);
        if !self.hint(input).is_empty() || !self.hint(id).is_empty() {
            return None;
        }
        if self.ast.kind(id) != IdentifierName {
            return Some(id);
        }
        let v = self.resolve_variable(id, true)?;
        let projection = self.ast.unwrap(v.expression);
        (self.variable_hint(v).is_empty() && self.hint(projection).is_empty()).then_some(projection)
    }

    fn only_filter_uses(&self, v: Variable) -> bool {
        self.visible_uses(v)
            .into_iter()
            .all(|id| parameters::is_filter_argument(&self.ast, self.consumer_expression(id)))
    }

    fn hint(&self, n: Id) -> &'static str {
        if !self.has_hints {
            return "";
        }
        let comments = self.ast.comments(n);
        if comments
            .iter()
            .any(|c| c.contains("@dax-interact: ignore-filters"))
        {
            "ignore"
        } else if comments
            .iter()
            .any(|c| c.contains("@dax-interact: filter-target"))
        {
            "target"
        } else {
            ""
        }
    }

    fn variable_hint(&self, v: Variable) -> &'static str {
        match self.hint(v.declaration) {
            "" => self.hint(v.expression),
            h => h,
        }
    }

    fn ignored(&self, v: Variable) -> bool {
        self.hint(v.declaration) == "ignore" || self.hint(v.expression) == "ignore"
    }

    fn inside_ignored_declaration(&self, id: Id, root: Id) -> bool {
        self.has_hints
            && id != root
            && self
                .ast
                .ancestors(id)
                .into_iter()
                .take_while(|&a| a != root)
                .any(|n| {
                    self.ast.kind(n) == VariableDeclaration
                        && (self.hint(n) == "ignore"
                            || self.ast.expr(n).is_some_and(|e| self.hint(e) == "ignore"))
                })
    }

    pub(crate) fn dependencies(&self, expression: Id, include_locals: bool) -> Vec<Variable> {
        self.collect_dependencies(expression, include_locals, false, false)
    }

    fn active_dependencies(&self, expression: Id) -> Vec<Variable> {
        self.collect_dependencies(expression, true, true, false)
    }

    fn collect_dependencies(
        &self,
        expression: Id,
        include_locals: bool,
        skip_ignored: bool,
        direct_only: bool,
    ) -> Vec<Variable> {
        let mut pending = vec![expression];
        let mut seen = HashSet::new();
        let mut result = vec![];
        while let Some(current) = pending.pop() {
            for id in self.nodes(current).filter(|&id| self.is_reference(id)) {
                let Some(v) = self.resolve_variable(id, include_locals) else {
                    continue;
                };
                if skip_ignored
                    && self.has_hints
                    && (self.ignored(v) || self.inside_ignored_declaration(id, current))
                {
                    continue;
                }
                if !seen.insert(v.expression) {
                    continue;
                }
                result.push(v);
                if !direct_only {
                    pending.push(v.expression);
                }
            }
        }
        result
    }

    fn is_table(&self, e: Id) -> bool {
        let n = self.resolve_input(e);
        match self.ast.kind(n) {
            TableConstructorExpression => self.state.materialized_inputs.contains(&n),
            QuotedName => true,
            IdentifierName => self.table_exists(self.ast.name(n)),
            CallExpression => table_function(self.ast.function(n)),
            _ => false,
        }
    }

    pub(crate) fn is_measure(&self, name: &str) -> bool {
        self.local_measures.contains(&key(name)) || self.model.is_measure(name, None)
    }

    fn is_measure_in_table(&self, table: &str, name: &str) -> bool {
        self.local_measures.contains(&key(name)) || self.model.is_measure(name, Some(table))
    }

    pub(crate) fn evaluates(&self, e: Id) -> bool {
        self.evaluates_except(e, false, |member| self.unscoped_measure(member))
    }

    fn unscoped_measure(&self, member: Id) -> bool {
        let name = self.ast.name(member);
        self.is_measure(name)
            || self.syntax_measures.contains(&member)
            || self.model.schema.is_null() && !self.locals.contains(&key(name))
    }

    fn evaluates_in(&self, expr: Id, source: Option<Id>) -> bool {
        // Qualified card values can be measures, including in a VAR evaluated
        // before the card or inside an authored reset.
        if self.model.schema.is_null()
            && self.state.card_scalars.contains(&expr)
            && self.nodes(expr).any(|n| {
                context_function(self.ast.function(n))
                    || self.ast.kind(n) == QualifiedName
                        && !self.card_column_argument(self.consumer_expression(n))
            })
        {
            return true;
        }
        self.evaluates_except(expr, false, |member| {
            let name = self.ast.name(member);
            (self.is_measure(name) || self.model.schema.is_null())
                && !source.is_some_and(|table| self.has_alias(table, name, &mut HashSet::new()))
                && !self
                    .ast
                    .ancestors(member)
                    .into_iter()
                    .take_while(|&a| self.ast.span(expr).contains(self.ast.span(a)))
                    .any(|call| {
                        iterator_aggregate(self.ast.function(call))
                            && self.iterator_input(call, member).is_some_and(|(table, _)| {
                                self.literal_table(table)
                                    && self.has_alias(table, name, &mut HashSet::new())
                            })
                    })
                && !self.ast.ancestors(expr).into_iter().any(|call| {
                    matches!(self.ast.function(call), "GENERATE" | "GENERATEALL")
                        && matches!(self.ast.args(call)[..], [outer, inner]
                            if contains(self.ast.span(inner), self.ast.span(expr))
                            && self.has_alias(outer, name, &mut HashSet::new()))
                })
        })
    }

    fn literal_table(&self, table: Id) -> bool {
        let input = self.resolve_input(table);
        self.ast.kind(input) == TableConstructorExpression
            || self.ast.function(input) == "DATATABLE"
    }

    fn in_output_rank(&self, n: Id) -> bool {
        self.output_ranks
            .values()
            .any(|&rank| contains(rank, self.ast.span(n)))
    }

    fn evaluates_except(
        &self,
        e: Id,
        exclude_ranks: bool,
        is_measure: impl Fn(Id) -> bool,
    ) -> bool {
        self.nodes(e).any(|n| {
            if exclude_ranks && self.in_output_rank(n) {
                return false;
            }
            match self.ast.kind(n) {
                BracketedName if self.ast.is_unqualified_member(n) => is_measure(n),
                QualifiedName if self.parent_kind(n) != Some(VariationExpression) => self
                    .qualified(n)
                    .is_some_and(|(t, c)| self.is_measure_in_table(t, c)),
                CallExpression => match self.ast.function(n) {
                    "MIN" | "MAX" => self.ast.argument_slot_count(n) == 1,
                    // A constructor supplies its own rows. Its expressions are
                    // visited separately, so measures inside it still count.
                    name if name == "COUNTROWS" || iterator_aggregate(name) => !self
                        .ast
                        .args(n)
                        .first()
                        .is_some_and(|&arg| self.literal_table(arg)),
                    name => name == "CALCULATE" || aggregate(name),
                },
                _ => false,
            }
        })
    }

    pub(crate) fn tables(&self, e: Id) -> Vec<String> {
        self.tables_except(e, false)
    }

    fn tables_except(&self, e: Id, exclude_ranks: bool) -> Vec<String> {
        distinct(self.nodes(e).filter_map(|n| {
            if exclude_ranks && self.in_output_rank(n) {
                return None;
            }
            match self.ast.kind(n) {
                QualifiedName | QuotedName => Some(self.ast.name(n).to_owned()),
                IdentifierName if self.is_reference(n) && !self.ast.is_variable(n) => {
                    Some(self.ast.name(n).to_owned())
                }
                _ => None,
            }
        }))
    }

    fn depends_on_evaluation(&mut self, e: Id) -> bool {
        let span = self.ast.span(e);
        if let Some(&result) = self.state.evaluation_dependencies.get(&span) {
            return result;
        }
        let result = self.evaluates(e)
            || self
                .collect_dependencies(e, true, true, true)
                .into_iter()
                .any(|v| self.depends_on_evaluation(v.expression));
        self.state.evaluation_dependencies.insert(span, result);
        result
    }

    fn without_output_ranks(&self, mut site: Site) -> Site {
        if site.kind != "ranking"
            && self
                .output_ranks
                .values()
                .any(|&rank| contains(self.ast.span(site.node), rank))
        {
            let input = if site.kind == "CALCULATETABLE" {
                self.ast.args(site.node)[0]
            } else {
                site.node
            };
            site.evaluates &=
                self.evaluates_except(input, true, |member| self.unscoped_measure(member));
            let tables = self.tables_except(input, true);
            site.tables.retain(|t| tables.iter().any(|n| eq(n, t)));
        }
        site
    }
}

impl Plan {
    pub(crate) fn is_missing_items_source(&self, arg: Id) -> bool {
        matches!(
            self.ast.kind(self.ast.unwrap(arg)),
            IdentifierName | CallExpression | VariableExpression
        )
    }

    fn has_known_lineage(&self, input: Id, cache: &mut HashMap<Id, bool>) -> bool {
        let input = self.resolve_input(input);
        match self.ast.kind(input) {
            QuotedName | QualifiedName => return true,
            IdentifierName => return self.table_exists(self.ast.name(input)),
            CallExpression => {}
            _ => return false,
        }
        if let Some(&known) = cache.get(&input) {
            return known;
        }
        cache.insert(input, false);
        let args = self.ast.args(input);
        let known = match self.ast.function(input) {
            "VALUES" | "CALENDAR" | "CALENDARAUTO" | "DATATABLE" | "GENERATESERIES" | "ROW"
            | "SUMMARIZECOLUMNS" => true,
            "TOPN" if args.len() >= 2 => self.has_known_lineage(args[1], cache),
            "CALCULATETABLE" | "FILTER" | "DISTINCT" | "ADDCOLUMNS" | "SELECTCOLUMNS"
            | "SUMMARIZE"
                if !args.is_empty() =>
            {
                self.has_known_lineage(args[0], cache)
            }
            "ADDMISSINGITEMS" => args
                .into_iter()
                .find(|&n| self.is_missing_items_source(n))
                .is_some_and(|n| self.has_known_lineage(n, cache)),
            "NATURALLEFTOUTERJOIN" | "NATURALINNERJOIN" if args.len() == 2 => {
                args.into_iter().all(|s| self.has_known_lineage(s, cache))
            }
            _ => false,
        };
        cache.insert(input, known);
        known
    }

    fn projection_input(&self, call: Id) -> Option<Id> {
        let args = self.ast.args(call);
        match self.ast.function(call) {
            "TOPN" => args.get(1).copied(),
            "CALCULATETABLE" | "FILTER" | "DISTINCT" | "ADDCOLUMNS" | "SELECTCOLUMNS"
            | "SUMMARIZE" => args.first().copied(),
            "ADDMISSINGITEMS" => args.into_iter().find(|&a| self.is_missing_items_source(a)),
            _ => None,
        }
    }

    fn projection_lineage(&self, mut input: Id) -> Vec<Id> {
        let mut seen = HashSet::new();
        let mut calls = vec![];
        while seen.insert(input) {
            input = self.resolve_input(input);
            if self.ast.kind(input) == TableConstructorExpression {
                calls.push(input);
                break;
            }
            if self.ast.kind(input) != CallExpression {
                break;
            }
            let args = self.ast.args(input);
            match self.ast.function(input) {
                "VALUES" | "DISTINCT" if matches!(args.as_slice(), [arg] if self.qualified(*arg).is_some()) =>
                {
                    calls.push(input);
                    break;
                }
                "NATURALLEFTOUTERJOIN" | "NATURALINNERJOIN" | "GENERATE" | "GENERATEALL"
                    if args.len() == 2 =>
                {
                    calls.push(input);
                    break;
                }
                "SUMMARIZECOLUMNS" | "SUMMARIZE" | "GROUPBY" | "ROW" | "DATATABLE"
                | "GENERATESERIES" | "CALENDAR" | "CALENDARAUTO" => {
                    calls.push(input);
                    break;
                }
                kind => {
                    let Some(source) = self.projection_input(input) else {
                        break;
                    };
                    if matches!(kind, "ADDCOLUMNS" | "SELECTCOLUMNS") {
                        calls.push(input);
                    }
                    input = source;
                }
            }
        }
        calls
    }

    fn group_keys(&self, call: Id) -> HashSet<String> {
        self.ast
            .args(call)
            .into_iter()
            .skip(1)
            .take_while(|&a| !self.ast.is_label(a))
            .flat_map(|a| self.ast.grouping_keys(a))
            .filter(|&a| self.ast.kind(a) == BracketedName)
            .map(|n| key(self.ast.name(n)))
            .collect()
    }

    fn references(&self, expr: Id, names: &HashSet<String>) -> bool {
        !names.is_empty()
            && self.nodes(expr).any(|n| {
                self.ast.is_unqualified_member(n) && names.contains(&key(self.ast.name(n)))
            })
    }

    fn reads_computed_column(&mut self, expression: Id, input: Id) -> bool {
        let names = self.computed_columns(input, &mut HashMap::new());
        self.references(expression, &names)
    }

    fn computed_columns(
        &mut self,
        input: Id,
        cache: &mut HashMap<Id, HashSet<String>>,
    ) -> HashSet<String> {
        if let Some(names) = cache.get(&input) {
            return names.clone();
        }
        let mut names = HashSet::new();
        cache.insert(input, HashSet::new());
        for call in self.projection_lineage(input).into_iter().rev() {
            if matches!(
                self.ast.function(call),
                "NATURALLEFTOUTERJOIN" | "NATURALINNERJOIN"
            ) {
                for side in self.ast.args(call) {
                    names.extend(self.computed_columns(side, cache));
                }
                continue;
            }
            if self.ast.function(call) == "SUMMARIZE"
                && let Some(&table) = self.ast.args(call).first()
            {
                names.extend(self.computed_columns(table, cache));
            }
            let computed = self
                .ast
                .projections(call)
                .into_iter()
                .filter(|p| {
                    self.depends_on_evaluation(p.expression)
                        || self.reads_filter_context(p.expression)
                        || self.references(p.expression, &names)
                })
                .map(|p| key(&p.alias))
                .collect::<Vec<_>>();
            match self.ast.function(call) {
                "SELECTCOLUMNS" => names.clear(),
                "SUMMARIZE" => {
                    let keys = self.group_keys(call);
                    names.retain(|k| keys.contains(k));
                }
                _ => {}
            }
            names.extend(computed);
        }
        cache.insert(input, names.clone());
        names
    }

    fn has_alias(&self, input: Id, name: &str, seen: &mut HashSet<Id>) -> bool {
        if !seen.insert(input) {
            return false;
        }
        for call in self.projection_lineage(input) {
            match self.ast.function(call) {
                "GENERATESERIES" => return eq(name, "Value"),
                "CALENDAR" | "CALENDARAUTO" => return eq(name, "Date"),
                _ if self.ast.kind(call) == TableConstructorExpression => {
                    let width = self
                        .ast
                        .child(call, RowConstructorExpression)
                        .map_or(1, |row| self.ast.children(row).len());
                    return if width == 1 {
                        eq(name, "Value")
                    } else {
                        (1..=width).any(|i| eq(name, &format!("Value{i}")))
                    };
                }
                "SUMMARIZECOLUMNS" | "SUMMARIZE" | "VALUES" | "DISTINCT"
                    if self
                        .ast
                        .args(call)
                        .into_iter()
                        .take_while(|&arg| !self.ast.is_label(arg))
                        .any(|arg| self.qualified(arg).is_some_and(|(_, col)| eq(col, name))) =>
                {
                    return true;
                }
                _ => {}
            }
            if matches!(
                self.ast.function(call),
                "NATURALLEFTOUTERJOIN" | "NATURALINNERJOIN" | "GENERATE" | "GENERATEALL"
            ) {
                return self
                    .ast
                    .args(call)
                    .into_iter()
                    .any(|side| self.has_alias(side, name, seen));
            }
            if self
                .ast
                .projections(call)
                .iter()
                .any(|p| eq(&p.alias, name))
                || self
                    .ast
                    .rollup_flags(call)
                    .iter()
                    .any(|&flag| eq(self.ast.name(flag), name))
            {
                return true;
            }
            if self.ast.function(call) == "SUMMARIZE" {
                return self.group_keys(call).contains(&key(name));
            }
            if self.ast.function(call) == "SELECTCOLUMNS" {
                break;
            }
        }
        false
    }

    pub(crate) fn rank_alias(&self, name: &str, top: Id) -> bool {
        self.ast
            .args(top)
            .get(1)
            .is_some_and(|&input| self.has_alias(input, name, &mut HashSet::new()))
    }

    pub(crate) fn rank_evaluates(&self, rank: Id, top: Id) -> bool {
        self.evaluates_in(rank, self.ast.args(top).get(1).copied())
    }

    pub(crate) fn order_evaluates(&self, item: Id) -> bool {
        self.evaluates_except(item, false, |member| {
            let name = self.ast.name(member);
            self.unscoped_measure(member)
                && !self.aliases.contains_key(&key(name))
                && !self
                    .evaluate
                    .and_then(|e| self.ast.expr(e))
                    .is_some_and(|expr| self.has_alias(expr, name, &mut HashSet::new()))
        })
    }

    pub(crate) fn aligned(&self, top: Id) -> bool {
        let args = self.ast.args(top);
        let order = self.order_items();
        if order.is_empty() || order.len() * 2 + 2 != args.len() {
            return false;
        }
        for (item, pair) in order.into_iter().zip(args[2..].as_chunks::<2>().0) {
            let Some(expr) = self.ast.expr(item) else {
                return false;
            };
            let mut source = expr;
            if !self.top_after_output
                && self.ast.kind(expr) == BracketedName
                && let Some(&alias) = self.aliases.get(&key(self.ast.name(expr)))
            {
                source = self.ast.without_ignore(alias);
            }
            if !eq(self.ast.text(source), self.ast.text(pair[0])) {
                return false;
            }
            let asc = matches!(key(self.ast.text(pair[1])).as_str(), "1" | "ASC" | "TRUE");
            if asc == (self.ast.order_direction(item) == "DESC") {
                return false;
            }
        }
        true
    }

    pub(crate) fn computed_after_top(&self, name: &str, top: Id) -> bool {
        let mut current = self.output;
        let mut seen = HashSet::new();
        while let Some(expr) = current
            && seen.insert(expr)
        {
            let call = self.resolve_input(expr);
            if call == top {
                return false;
            }
            if self.ast.kind(call) != CallExpression {
                break;
            }
            if Some(call) != self.output
                && matches!(self.ast.function(call), "SELECTCOLUMNS" | "ADDCOLUMNS")
                && self
                    .ast
                    .projections(call)
                    .iter()
                    .any(|p| eq(&p.alias, name))
            {
                return true;
            }
            current = self.ast.args(call).first().copied();
        }
        true
    }

    fn context_free_list(&mut self, right: Id) -> bool {
        let resolved = self.resolve_input(right);
        let span = self.ast.span(resolved);
        if let Some(&cached) = self.state.context_free_lists.get(&span) {
            return cached;
        }
        self.state.context_free_lists.insert(span, false);
        let result = self.is_parameter(resolved)
            || self.ast.kind(resolved) == TableConstructorExpression
                && self.tables(resolved).is_empty()
                && !self.depends_on_evaluation(resolved)
                && !self.reads(resolved)
                && !self
                    .ast
                    .descendants(resolved)
                    .into_iter()
                    .any(|n| self.ast.kind(n) == CallExpression && self.is_table(n));
        self.state.context_free_lists.insert(span, result);
        result
    }

    fn reads(&mut self, root: Id) -> bool {
        let span = self.ast.span(root);
        if let Some(&cached) = self.state.context_reads.get(&span) {
            return cached;
        }
        self.state.context_reads.insert(span, true);
        let result = self.nodes(root).any(|node| match self.ast.kind(node) {
            MembershipExpression => self
                .ast
                .children(node)
                .last()
                .is_some_and(|&right| !self.context_free_list(right)),
            CallExpression => {
                context_function(self.ast.function(node))
                    || matches!(self.ast.function(node), "VALUES" | "DISTINCT")
                        && !self.ast.ancestors(node).into_iter().any(|parent| {
                            self.ast.function(parent) == "TOPN"
                                && self
                                    .ast
                                    .args(parent)
                                    .get(1)
                                    .is_some_and(|&t| self.ast.unwrap(t) == node)
                        })
            }
            _ => false,
        });
        self.state.context_reads.insert(span, result);
        result
    }

    fn reads_filter_context(&mut self, e: Id) -> bool {
        self.reads(e)
            || self
                .active_dependencies(e)
                .into_iter()
                .any(|v| self.reads(v.expression))
    }

    fn pure_filter(&mut self, call: Id) -> bool {
        if self.reads_filter_context(call)
            || self
                .ast
                .descendants(call)
                .into_iter()
                .any(|c| self.ast.function(c) == "TOPN")
        {
            return false;
        }
        let args = self.ast.args(call);
        match self.ast.function(call) {
            "ALL" | "ALLNOBLANKROW" => !self.depends_on_evaluation(call),
            "KEEPFILTERS" if args.len() == 1 && self.ast.kind(args[0]) == CallExpression => {
                self.pure_filter(args[0])
            }
            "TREATAS" => args.first().is_some_and(|&first| {
                (self.ast.kind(first) == TableConstructorExpression || self.is_parameter(first))
                    && !self.depends_on_evaluation(first)
            }),
            "FILTER" => {
                args.len() == 2
                    && self.ast.function(args[0]) == "ALL"
                    && !self.depends_on_evaluation(args[1])
            }
            _ => false,
        }
    }

    fn safe_filter_source(&self, source: Id) -> bool {
        let n = self.ast.unwrap(source);
        match self.ast.kind(n) {
            TableConstructorExpression => true,
            PrefixUnaryExpression => self.is_parameter(n),
            IdentifierName => self.resolve_variable(n, false).is_some(),
            CallExpression => match self.ast.function(n) {
                "ALL" | "ALLNOBLANKROW" | "GENERATESERIES" | "CALENDAR" | "CALENDARAUTO"
                | "DATATABLE" | "TOPN" => true,
                "FILTER" | "SELECTCOLUMNS" | "KEEPFILTERS" => self
                    .ast
                    .args(n)
                    .first()
                    .is_some_and(|&f| self.safe_filter_source(f)),
                _ => false,
            },
            _ => false,
        }
    }
}

impl Plan {
    fn register_iterator_scope(&mut self, node: Id) {
        if !self.state.iterator_scopes.insert(node) {
            return;
        }
        if self.has_hints
            && self
                .ast
                .descendants(node)
                .iter()
                .any(|&n| !self.hint(n).is_empty())
        {
            self.ambiguous(node);
        }
        let forced = self.has_hints
            && self
                .sites
                .iter()
                .any(|s| s.forced && self.ast.span(node).contains(self.ast.span(s.node)));
        self.sites.push(Site::new(
            node,
            "table",
            self.evaluates(node),
            self.tables(node),
            forced,
        ));
    }

    fn finish_sites(&mut self) {
        // A scalar consumer (e.g. the TOPN count) can visit a shared projection
        // before a later iterator establishes that it must be materialized.
        self.sites.retain(|s| {
            !self.state.context_projections.contains(&s.node)
                || self.state.materialized_inputs.contains(&s.node)
        });
        // CALCULATE inside an iterator would transition the current row.
        // Inline sites (including late-registered locals) inherit the iterator's
        // context; VARs materialized outside it still need their own sites.
        for reset in &mut self.placement_resets {
            reset.scoped |= self.state.materialized_inputs.contains(&reset.call)
                || self
                    .ast
                    .ancestors(reset.call)
                    .iter()
                    .any(|a| self.state.iterator_scopes.contains(a));
        }
        if !self.state.iterator_scopes.is_empty() {
            self.sites.retain(|site| {
                // Grouping and ALL enumerations need their own selection.
                matches!(site.kind.as_str(), "SUMMARIZECOLUMNS" | "enumeratedTable")
                    || !self
                        .ast
                        .ancestors(site.node)
                        .iter()
                        .any(|a| self.state.iterator_scopes.contains(a))
            });
        }
        for i in 0..self.sites.len() {
            let node = self.sites[i].node;
            match self.sites[i].kind.as_str() {
                "SUMMARIZECOLUMNS" => {
                    for arg in self.ast.args(node) {
                        if self.ast.is_label(arg) {
                            break;
                        }
                        self.mark_grain(arg, Some(node));
                    }
                }
                "ROW" | "scalar" | "ranking" | "ADDMISSINGITEMS" | "ADDCOLUMNS" | "SUMMARIZE"
                | "DISTINCT" => {}
                _ => {
                    if !self.depends_on_evaluation(node) {
                        self.mark_grain(node, None);
                    }
                }
            }
        }
        self.classify_grain_tables();
        let mut unique = IndexMap::<usize, Site>::new();
        for site in self.sites.drain(..) {
            unique
                .entry(self.ast.span(site.node).start)
                .and_modify(|s| s.forced |= site.forced)
                .or_insert(site);
        }
        self.sites = unique.into_values().collect();
        if let [top] = self.tops[..]
            && !self.ranked_packet
            && !self.aligned(top)
        {
            self.diagnostic(
                "DAXR3020_SORT_MISMATCH",
                "TOPN and ORDER BY differ.",
                "Align keys and directions or supply orderBy.",
                top,
                "warning",
            );
        }
    }

    fn finish_resets(&mut self) {
        if self.placement_resets.is_empty() {
            return;
        }
        // A scalar is evaluated at its declaration, not at each use. Only
        // aliases supplied by its input can shadow an unqualified measure.
        self.state.reset_scalars.extend(
            self.state
                .required_locals
                .values()
                .map(|v| (v.expression, None)),
        );
        for (expr, source) in std::mem::take(&mut self.state.reset_scalars) {
            let evaluates = self.evaluates_in(expr, source);
            if !evaluates && !self.reads(expr) {
                continue;
            }
            let span = self.ast.span(expr);
            if let Some(owner) = self.rank_only_owners.get(&span.start).or_else(|| {
                self.output_ranks
                    .values()
                    .find(|&&rank| contains(rank, span))
            }) {
                self.context_ranks.insert(*owner);
                continue;
            }
            for reset in &mut self.placement_resets {
                if contains(reset.input, span) {
                    reset.scoped = true;
                    if evaluates
                        && self.model.schema.is_null()
                        && let Some(site) = self.sites.iter_mut().find(|s| s.node == reset.call)
                    {
                        site.evaluates = true;
                    }
                }
            }
        }
        if !self.top_after_output
            && let [top] = self.tops[..]
        {
            for (alias, expr) in self.aliases.clone() {
                let expr = self.ast.without_ignore(expr);
                if self.rank_evaluates(expr, top) || self.reads(expr) {
                    self.context_sort_aliases.insert(alias);
                }
            }
        }
    }

    pub(crate) fn reset_ranks(&self, order: &[Value]) -> Vec<Span> {
        if self.placement_resets.is_empty() {
            return vec![];
        }
        let ast = &self.ast;
        if order.is_empty() {
            return self.context_ranks.iter().copied().collect();
        }
        let Some(&top) = self.tops.first() else {
            return vec![];
        };
        // Sorting replaces the primary rank but keeps aligned tie breakers.
        let mut ranks = vec![];
        if self.aligned(top) {
            for rank in ast.args(top).into_iter().skip(4).step_by(2) {
                if self.context_ranks.contains(&ast.span(rank)) {
                    ranks.push(ast.span(rank));
                }
                for var in self.active_dependencies(rank) {
                    if self.context_ranks.contains(&ast.span(var.expression)) {
                        ranks.push(ast.span(var.expression));
                    }
                }
            }
        }
        if order.iter().any(|item| {
            item["alias"]
                .as_str()
                .is_some_and(|alias| self.context_sort_aliases.contains(&key(alias)))
        }) {
            ranks.push(ast.span(top));
        }
        ranks
    }

    pub(crate) fn placement_resets_for(
        &self,
        fields: &[Value],
        ranks: &[Span],
    ) -> HashMap<Id, Span> {
        self.matching_resets(fields, |reset| {
            reset.scoped || ranks.iter().any(|&rank| contains(reset.input, rank))
        })
        .map(|reset| (reset.call, reset.input))
        .collect()
    }

    // Once inside a scoped reset, even a nested grouping-only calculation
    // can explicitly clear another field of the same tuple.
    pub(crate) fn clears_tuple_field(&self, node: Id, field: &Value) -> bool {
        self.matching_resets(std::slice::from_ref(field), |reset| {
            reset.call == node || reset.input.contains(self.ast.span(node))
        })
        .next()
        .is_some()
    }

    fn matching_resets(
        &self,
        fields: &[Value],
        applies: impl Fn(&PlacementReset) -> bool,
    ) -> impl Iterator<Item = &PlacementReset> {
        let ast = &self.ast;
        self.placement_resets.iter().filter(move |reset| {
            let modifier = reset.modifier;
            if !applies(reset) {
                return false;
            }
            let args = ast.args(modifier);
            fields.iter().any(|f| {
                let matches = |&id: &Id| {
                    let n = ast.unwrap(id);
                    if let Some((table, column)) = self.qualified(n) {
                        return model::same(&f["table"], table)
                            && model::same(&f["column"], column);
                    }
                    model::same(&f["table"], ast.name(n))
                        || f["table"]
                            .as_str()
                            .is_some_and(|table| self.model.can_relate(ast.name(n), table))
                };
                match args.split_first() {
                    None => true,
                    Some((table, except)) if ast.function(modifier) == "ALLEXCEPT" => {
                        matches(table) && !except.iter().any(matches)
                    }
                    Some(_) => args.iter().any(matches),
                }
            })
        })
    }

    fn register_scalar(&mut self, v: Variable, required: bool) {
        let expr = v.expression;
        if self.ignored(v) || self.is_table(expr) {
            return;
        }
        let evaluates = self.evaluates_in(expr, None);
        let tables = self.tables(expr);
        if !evaluates && tables.is_empty() {
            return;
        }
        let start = self.ast.span(expr).start;
        let forced = self.state.top_count_variables.get(&start).copied();
        let mut value = self.ast.unwrap(expr);
        if forced.is_some() && self.ast.kind(value) == VariableExpression {
            value = self.resolve_input(value);
        }
        if matches!(
            self.ast.kind(value),
            TableConstructorExpression | VariableExpression
        ) || self.ast.kind(value) == CallExpression && !scalar_function(self.ast.function(value))
        {
            if !self.state.card_scalars.contains(&expr) {
                if evaluates || forced.is_some() || required {
                    self.ambiguous(expr);
                }
                return;
            }
            if self.ambiguous_card_value(expr) {
                self.state.ambiguous = true;
                self.diagnostic(
                    "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                    &format!(
                        "Cannot establish a scalar evaluation for card VAR {}.",
                        self.ast.name(v.declaration)
                    ),
                    "Expose the table evaluation separately or bind a filterSlot at its source.",
                    expr,
                    "warning",
                );
                return;
            }
            if !evaluates && forced.is_none() && !required {
                return;
            }
        }
        self.sites.push(Site::new(
            expr,
            "scalar",
            evaluates,
            tables,
            forced.unwrap_or(false),
        ));
        if forced.is_some() {
            self.grain_scalars.insert(start);
        }
    }

    fn use_within(&self, id: Id, mut test: impl FnMut(Span) -> bool) -> bool {
        std::iter::once(id)
            .chain(self.ast.ancestors(id))
            .filter(|&a| {
                matches!(
                    self.ast.kind(a),
                    ParenthesizedExpression
                        | PrefixUnaryExpression
                        | BinaryExpression
                        | MembershipExpression
                        | CallExpression
                        | LiteralExpression
                        | IdentifierName
                        | QuotedName
                        | BracketedName
                        | QualifiedName
                        | VariationExpression
                        | DottedName
                        | VariableExpression
                        | TableConstructorExpression
                        | RowConstructorExpression
                        | LambdaExpression
                )
            })
            .any(|a| test(self.ast.span(a)))
    }

    fn classify_count_variable(&mut self, expression: Id, uses: &[Id]) {
        let count_only = uses
            .iter()
            .all(|&id| self.use_within(id, |s| self.state.count_only_expressions.contains(&s)));
        let span = self.ast.span(expression);
        if count_only {
            self.state.count_only_expressions.insert(span);
        }
        if self.is_table(expression) {
            if count_only {
                self.grain_table_spans.insert(span);
            } else {
                self.shared_top_count_tables.insert(span);
            }
        }
    }

    fn classify_top_variables(&mut self) {
        let mut rank_only = IndexMap::new();
        let mut variables = self.variables.values().copied().collect::<Vec<_>>();
        for n in self.ast.descendants(self.ast.root()) {
            if self.ast.kind(n) == VariableDeclaration
                && !self.in_query_chain(n)
                && let Some(expression) = self.ast.expr(n)
            {
                variables.push(Variable {
                    declaration: n,
                    expression,
                });
            }
        }
        let mut locals = self
            .state
            .local_count_variables
            .values()
            .copied()
            .collect::<Vec<_>>();
        // A consumer can contain its input declaration, so sort by completion, not start.
        locals.sort_by_key(|v| std::cmp::Reverse(self.ast.span(v.declaration).end));
        variables.sort_by_key(|v| std::cmp::Reverse(self.ast.span(v.declaration).end));
        for (is_local, v) in locals
            .into_iter()
            .map(|v| (true, v))
            .chain(variables.into_iter().map(|v| (false, v)))
        {
            let uses = self.visible_uses(v);
            if is_local {
                self.classify_count_variable(v.expression, &uses);
                continue;
            }
            if uses.is_empty() {
                continue;
            }
            let span = self.ast.span(v.expression);
            if uses.iter().all(|&id| {
                self.use_within(id, |s| {
                    self.output_ranks.contains_key(&s.start) || rank_only.contains_key(&s.start)
                })
            }) {
                rank_only.insert(span.start, span);
            }
            if self.state.top_count_variables.contains_key(&span.start) {
                self.classify_count_variable(v.expression, &uses);
            }
        }
        for node in self
            .sites
            .iter()
            .map(|s| s.node)
            .chain(self.state.reset_scalars.iter().map(|&(expr, _)| expr))
        {
            let span = self.ast.span(node);
            if let Some(owner) = rank_only.values().find(|&&s| contains(s, span)) {
                self.rank_only_owners.insert(span.start, *owner);
            } else if !self.output_ranks.contains_key(&span.start)
                && let Some(owner) = self.output_ranks.values().find(|&&s| contains(s, span))
            {
                self.rank_only_owners.insert(span.start, *owner);
            }
        }
    }

    fn mark_grain(&mut self, expression: Id, consumer: Option<Id>) {
        let e = self.ast.unwrap(expression);
        if !self.state.grain_visited.insert((
            self.ast.span(e).start,
            consumer.map(|n| self.ast.span(n).start),
        )) {
            return;
        }
        if self.ast.kind(e) == IdentifierName
            && let Some(v) = self.resolve_variable(e, true)
            && !self.ignored(v)
            && self.is_table(v.expression)
        {
            self.mark_grain(v.expression, consumer);
            return;
        }
        if self.ast.kind(e) == VariableExpression
            && let Some(ret) = self.ast.expr(e)
        {
            self.mark_grain(ret, consumer);
            return;
        }
        if self.ast.kind(e) == CallExpression {
            let args = self.ast.args(e);
            match self.ast.function(e) {
                "FILTER" | "CALENDAR" | "GENERATESERIES" => {
                    let filter = self.ast.function(e) == "FILTER";
                    if filter && !args.is_empty() {
                        self.mark_grain(args[0], Some(e));
                    }
                    for bound in args.into_iter().skip(usize::from(filter)) {
                        if !self.state.grain_expressions.insert(self.ast.span(bound)) {
                            continue;
                        }
                        for v in self.active_dependencies(bound) {
                            if filter
                                && !self.in_query_chain(v.declaration)
                                && !self.encloses(v.declaration, bound)
                            {
                                continue;
                            }
                            if self.is_table(v.expression) {
                                self.state.direct_grain_tables.push(v);
                            } else {
                                let start = self.ast.span(v.expression).start;
                                self.grain_scalars.insert(start);
                                if !filter {
                                    self.state.generator_bounds.insert(start);
                                }
                            }
                        }
                    }
                    return;
                }
                "SELECTCOLUMNS" if !args.is_empty() => {
                    self.mark_grain(args[0], Some(e));
                    let synthetic = matches!(
                        self.ast.function(self.resolve_input(args[0])),
                        "GENERATESERIES" | "CALENDAR" | "CALENDARAUTO" | "DATATABLE" | "ROW"
                    );
                    for p in self.ast.projections(e) {
                        if synthetic
                            || !self.depends_on_evaluation(p.expression)
                            || consumer.is_some_and(|c| {
                                self.ast.descendants(c).into_iter().any(|b| {
                                    self.ast.is_unqualified_member(b)
                                        && eq(self.ast.name(b), &p.alias)
                                        && !contains(self.ast.span(e), self.ast.span(b))
                                })
                            })
                        {
                            self.mark_grain(p.expression, Some(e));
                        }
                    }
                    return;
                }
                "ADDCOLUMNS"
                | "DISTINCT"
                | "SUMMARIZECOLUMNS"
                | "SUMMARIZE"
                | "ROW"
                | "GENERATE"
                | "GENERATEALL"
                | "NATURALLEFTOUTERJOIN"
                | "NATURALINNERJOIN"
                | "ADDMISSINGITEMS"
                | "TOPN" => {
                    let count = match self.ast.function(e) {
                        "ADDCOLUMNS" | "DISTINCT" => 1,
                        "SUMMARIZECOLUMNS" | "SUMMARIZE" | "ROW" => {
                            args.iter().take_while(|&&a| !self.ast.is_label(a)).count()
                        }
                        _ => args.len(),
                    };
                    for input in args.into_iter().take(count) {
                        self.mark_grain(input, Some(e));
                    }
                    return;
                }
                _ => {}
            }
        }
        for v in self.active_dependencies(e) {
            if !self.is_table(v.expression) {
                self.grain_scalars.insert(self.ast.span(v.expression).start);
            }
        }
    }

    fn classify_grain_tables(&mut self) {
        if !self.state.generator_bounds.is_empty()
            && let Some(output) = self.output
        {
            for p in self.ast.projections(output) {
                for v in self.active_dependencies(p.expression) {
                    let start = self.ast.span(v.expression).start;
                    if self.state.generator_bounds.contains(&start) {
                        self.shared_bound_scalars.insert(start);
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        let mut tables = self
            .sites
            .iter()
            .filter(|s| {
                s.kind == "scalar" && self.grain_scalars.contains(&self.ast.span(s.node).start)
            })
            .flat_map(|s| self.active_dependencies(s.node))
            .chain(self.state.direct_grain_tables.iter().copied())
            .filter(|v| seen.insert(v.expression) && self.is_table(v.expression))
            .collect::<Vec<_>>();
        tables.sort_by_key(|v| std::cmp::Reverse(self.ast.span(v.declaration).end));
        for table in tables {
            let span = self.ast.span(table.expression);
            if self.grain_table_spans.contains(&span)
                || self.shared_top_count_tables.contains(&span)
            {
                continue;
            }
            let grain_only = self.visible_uses(table).into_iter().all(|id| {
                self.use_within(id, |s| {
                    self.state.grain_expressions.contains(&s)
                        || self.grain_scalars.contains(&s.start)
                        || self.state.count_only_expressions.contains(&s)
                        || self.grain_table_spans.contains(&s)
                })
            });
            if grain_only {
                self.grain_table_spans.insert(span);
            } else {
                self.shared_top_count_tables.insert(span);
            }
        }
    }

    fn visit_top_count(&mut self, top: Id, count: Id, forced: bool) {
        let mut pending = vec![(count, self.hint(count) == "ignore")];
        let mut seen = HashSet::new();
        self.state
            .count_only_expressions
            .insert(self.ast.span(count));
        while let Some((expression, ignore)) = pending.pop() {
            if !ignore {
                self.visit_table_dependencies(expression, false, false);
            }
            self.mark_grain(expression, Some(top));
            for v in self.dependencies(expression, false) {
                *self
                    .state
                    .top_count_variables
                    .entry(self.ast.span(v.expression).start)
                    .or_default() |= forced;
            }
            for id in self.nodes(expression) {
                let Some(local) = self.local_declaration(id) else {
                    continue;
                };
                if self.in_query_chain(local) {
                    continue;
                }
                let Some(init) = self.ast.expr(local) else {
                    continue;
                };
                let v = Variable {
                    declaration: local,
                    expression: init,
                };
                let skip =
                    ignore || self.inside_ignored_declaration(id, expression) || self.ignored(v);
                if !seen.insert((local, skip)) {
                    continue;
                }
                if !skip {
                    *self
                        .state
                        .top_count_variables
                        .entry(self.ast.span(init).start)
                        .or_default() |= forced;
                }
                self.state
                    .local_count_variables
                    .insert(self.ast.span(local).start, v);
                pending.push((init, skip));
            }
            let tables = self.tables(expression);
            let evaluates = self.evaluates_in(expression, None);
            let scope = self.ast.unwrap(expression);
            if !ignore
                && self.ast.kind(scope) == VariableExpression
                && self.ast.descendants(scope).into_iter().any(|d| {
                    self.ast.kind(d) == VariableDeclaration
                        && self.ast.expr(d).is_some_and(|expr| {
                            self.ignored(Variable {
                                declaration: d,
                                expression: expr,
                            })
                        })
                })
                && let Some(ret) = self.ast.expr(scope)
            {
                pending.push((ret, false));
                continue;
            }
            let span = self.ast.span(expression);
            if evaluates || !tables.is_empty() {
                self.inline_top_counts
                    .push((span, evaluates, tables.clone()));
            }
            if ignore {
                continue;
            }
            if expression != count && self.is_table(expression) {
                self.visit(expression, false, "", false);
                continue;
            }
            self.state.reset_scalars.push((expression, None));
            if !evaluates && tables.is_empty()
                || self.ast.kind(expression) == TableConstructorExpression
            {
                continue;
            }
            self.sites
                .push(Site::new(expression, "scalar", evaluates, tables, forced));
            self.grain_scalars.insert(span.start);
        }
    }

    fn track_top(&mut self, top: Id, output: bool) {
        if !self.tops.contains(&top) {
            self.tops.push(top);
        }
        self.top_after_output |= output;
    }

    fn track_input_caps(&mut self, mut input: Id) {
        loop {
            let call = self.resolve_input(input);
            let args = self.ast.args(call);
            match self.ast.function(call) {
                "TOPN" if args.len() >= 2 => {
                    self.track_top(call, false);
                    input = args[1];
                }
                "FILTER" | "CALCULATETABLE" | "DISTINCT" if !args.is_empty() => input = args[0],
                _ => break,
            }
        }
    }
}

impl Plan {
    fn register_iterator_rank(&mut self, top: Id) {
        let args = self.ast.args(top);
        let [count, table, ranks @ ..] = args.as_slice() else {
            return;
        };
        let computed = self.computed_columns(*table, &mut HashMap::new());
        let mut evaluates = self.evaluates(*count)
            || self.reads(*count)
            || ranks.iter().step_by(2).any(|&r| {
                self.rank_evaluates(r, top) || self.reads(r) || self.references(r, &computed)
            });
        // Projections only affect membership when a rank or predicate uses them.
        let mut rows = self.ast.unwrap(*table);
        loop {
            let inputs = self.ast.args(rows);
            match (self.ast.function(rows), inputs.as_slice()) {
                ("ADDCOLUMNS" | "SELECTCOLUMNS", [input, ..]) => rows = self.ast.unwrap(*input),
                ("FILTER", [input, predicate]) => {
                    evaluates |= self.evaluates_in(*predicate, Some(*input))
                        || self.reads(*predicate)
                        || self.reads_computed_column(*predicate, *input);
                    rows = self.ast.unwrap(*input);
                }
                _ => break,
            }
        }
        evaluates |=
            self.evaluates(rows) || self.ast.args(rows).into_iter().any(|arg| self.reads(arg));
        self.iterator_ranks
            .push((top, evaluates, self.tables(rows)));
    }

    fn omitted(&self, call: Id) -> bool {
        self.ast.has_omitted_argument(call)
    }

    fn visit(&mut self, expr: Id, output: bool, mut hint: &str, track_top: bool) {
        if self.ast.kind(expr) == ParenthesizedExpression && !self.hint(expr).is_empty() {
            hint = self.hint(expr);
        }
        let e = self.ast.unwrap(expr);
        if !self
            .state
            .visited
            .insert((self.ast.span(e).start, output, track_top))
        {
            return;
        }
        if self.ast.kind(e) == VariableExpression
            && let Some(ret) = self.ast.expr(e)
        {
            self.visit(ret, output, hint, track_top);
            return;
        }
        if !self.hint(e).is_empty() {
            hint = self.hint(e);
        }
        if self.ast.kind(e) == IdentifierName
            && let Some(v) = self.resolve_variable(e, true)
        {
            if !self.hint(v.declaration).is_empty() {
                hint = self.hint(v.declaration);
            }
            self.visit(v.expression, output, hint, track_top);
            return;
        }
        if let Some(&placement) = self.state.card_placements.get(&e) {
            hint = placement;
        }
        if hint == "ignore" {
            return;
        }
        let forced = hint == "target";
        let materialized = self.state.materialized_inputs.contains(&e);
        if materialized && self.ast.kind(e) == TableConstructorExpression {
            self.state.reset_scalars.push((e, None));
            self.visit_table_dependencies(e, true, false);
            if forced || self.evaluates(e) || self.reads(e) {
                self.sites.push(Site::new(e, "table", true, vec![], forced));
            }
            return;
        }
        if self.ast.kind(e) != CallExpression {
            if matches!(self.ast.kind(e), QuotedName | IdentifierName) {
                self.sites.push(Site::new(
                    e,
                    "table",
                    false,
                    vec![self.ast.name(e).to_owned()],
                    forced,
                ));
            } else {
                self.ambiguous(e);
            }
            return;
        }
        let args = self.ast.args(e);
        let kind = self.ast.function(e).to_owned();
        if self.omitted(e) || args.is_empty() && kind != "CALENDARAUTO" {
            self.ambiguous(e);
            return;
        }
        match kind.as_str() {
            "CROSSJOIN" if !forced && args.len() >= 2 => {
                self.visit_cards(&args);
                return;
            }
            "UNION" if !forced => {
                if !output
                    || self.parent_kind(self.consumer_expression(e)) != Some(EvaluateStatement)
                {
                    self.ambiguous(e);
                } else if let Some((title, summary, top)) = self.single_scope_sites(&args) {
                    // Both projections read materialized values. Only the two
                    // summaries evaluate measures, including in syntax-only mode.
                    self.ranked_packet = true;
                    self.track_top(top, false);
                    for node in [title, summary] {
                        self.sites.push(Site::new(
                            node,
                            "SUMMARIZECOLUMNS",
                            true,
                            self.tables(node),
                            false,
                        ));
                    }
                } else {
                    self.visit_packet(e, &args);
                }
                return;
            }
            "FILTER"
                if self.filter_only_packet
                    && let Some(summary) = self.packet_window(e) =>
            {
                self.visit(summary, false, "", false);
                return;
            }
            "TOPN" if args.len() >= 2 => {
                if self.filter_only_packet {
                    self.mark_materialized_input(e);
                }
                self.visit_top_count(e, args[0], forced);
                if track_top {
                    self.track_top(e, output);
                } else if self
                    .ast
                    .ancestors(e)
                    .iter()
                    .any(|&a| matches!(self.ast.function(a), "GENERATE" | "GENERATEALL"))
                {
                    self.register_iterator_rank(e);
                }
                self.mark_grain(args[1], Some(e));
                self.visit(args[1], output, hint, track_top);
                for &rank in args.iter().skip(2).step_by(2) {
                    let span = self.ast.span(rank);
                    if track_top {
                        self.output_ranks.insert(span.start, span);
                    }
                    self.visit_table_dependencies(rank, true, true);
                    self.state.reset_scalars.push((rank, Some(args[1])));
                    if self.rank_evaluates(rank, e) {
                        self.sites
                            .push(Site::new(rank, "ranking", true, vec![], forced));
                    }
                }
                return;
            }
            "GENERATE" | "GENERATEALL" if forced => {
                // An explicit target controls placement, not highlight safety.
                for node in self.ast.descendants(e) {
                    if self.ast.function(node) == "TOPN"
                        && !self
                            .ast
                            .ancestors(node)
                            .into_iter()
                            .take_while(|&a| a != e)
                            .any(|a| self.ast.function(a) == "ROW")
                    {
                        self.register_iterator_rank(node);
                    }
                }
            }
            "GENERATE" | "GENERATEALL" if args.len() == 2 => {
                // A counted iterator is a scalar dependency, not a new row
                // consumer of a previously declared grouping calculation.
                let count_only = self.counted_only(e);
                for &input in &args {
                    let source = self.resolve_input(input);
                    if count_only
                        && self.ast.function(source) == "CALCULATETABLE"
                        && !contains(self.ast.span(e), self.ast.span(source))
                    {
                        continue;
                    }
                    self.mark_materialized_input(source);
                }
                let dependencies = self.active_dependencies(e);
                for dep in &dependencies {
                    let source = self.resolve_input(dep.expression);
                    if self.ast.function(source) == "SELECTCOLUMNS" {
                        self.state.materialized_inputs.insert(source);
                    }
                }
                // Neither operand is the output projection or a cap on the combined rows.
                for input in args {
                    self.mark_grain(input, Some(e));
                    self.visit(input, false, "", false);
                }
                self.register_iterator_scope(e);
                // Earlier TOPN definitions run outside this iterator. Filter
                // before ranking there too, not inside the ranking row context.
                for dep in dependencies {
                    for n in self.nodes(dep.expression) {
                        if self.ast.function(n) == "TOPN"
                            && self
                                .state
                                .visited
                                .contains(&(self.ast.span(n).start, false, false))
                        {
                            self.register_iterator_scope(n);
                        }
                    }
                }
                return;
            }
            "NATURALLEFTOUTERJOIN" | "NATURALINNERJOIN" if args.len() == 2 => {
                if output {
                    self.output_join_lefts.push(args[0]);
                }
                self.visit(args[0], false, "", track_top);
                self.visit(args[1], output, "", track_top);
                if output
                    && (!self.has_known_lineage(args[0], &mut HashMap::new())
                        || !self
                            .computed_columns(args[0], &mut HashMap::new())
                            .is_empty())
                {
                    self.highlight_site = None;
                }
                return;
            }
            "ADDMISSINGITEMS" => {
                let source = args
                    .iter()
                    .copied()
                    .find(|&a| self.is_missing_items_source(a));
                if let Some(s) = source {
                    self.visit(s, output, "", track_top);
                } else {
                    self.ambiguous(e);
                }
                let mut tables = vec![];
                for arg in args.into_iter().filter(|&a| Some(a) != source) {
                    self.visit_table_dependencies(arg, true, false);
                    tables.extend(self.tables(arg));
                }
                self.sites
                    .push(Site::new(e, &kind, false, distinct(tables), forced));
                return;
            }
            "FILTER" if !output && !forced && args.len() == 2 && materialized => {
                self.visit_input(e, track_top);
                self.mark_grain(e, None);
                return;
            }
            "FILTER"
                if output
                    && self.parent_kind(self.consumer_expression(e)) == Some(EvaluateStatement)
                    && args.len() == 2
                    && let Some((target, scope)) = self.filtered_aggregate(args[0], args[1]) =>
            {
                self.visit(target, output, hint, track_top);
                if let Some(scope) = scope {
                    self.highlight_site = None;
                    if let Some(site) = self.sites.iter_mut().find(|s| s.node == target) {
                        site.result_scope = Some(scope);
                    } else {
                        self.ambiguous(e);
                    }
                }
                return;
            }
            "GROUPBY" if !forced => {
                // CURRENTGROUP consumes rows already materialized by its summary.
                if output
                    && let Some((summary, scope)) = self.grouped_input(args[0])
                    && self.is_grouped_summary(summary, &args)
                {
                    let target = if scope.is_some() { summary } else { args[0] };
                    self.visit(target, false, hint, track_top);
                    if let Some(site) = self.sites.iter_mut().find(|s| s.node == summary) {
                        site.result_scope = scope;
                        return;
                    }
                }
                self.ambiguous(e);
                return;
            }
            "CALCULATETABLE" => {
                let mut resets = vec![];
                if !forced {
                    self.check_card_filters(e, &args[1..]);
                }
                for &filter in &args[1..] {
                    self.visit_table_dependencies(filter, true, false);
                    let modifier = self.ast.unwrap(filter);
                    let name = self.ast.function(modifier);
                    if filter_modifier(name) && name != "KEEPFILTERS" {
                        resets.push(modifier);
                    }
                }
                let input = args[0];
                let inner = self.ast.unwrap(input);
                self.sites.push(Site::new(
                    e,
                    &kind,
                    self.evaluates(input),
                    self.tables(input),
                    forced,
                ));
                if matches!(self.ast.kind(inner), CallExpression | VariableExpression)
                    || self.ast.kind(inner) == IdentifierName
                        && self.resolve_variable(inner, true).is_some()
                {
                    self.visit(input, output, "", track_top);
                    let resolved = self.resolve_input(inner);
                    if contains(self.ast.span(input), self.ast.span(resolved)) {
                        self.sites.retain(|s| {
                            s.node != resolved
                                || !matches!(
                                    s.kind.as_str(),
                                    "ROW" | "ADDCOLUMNS" | "VALUES" | "DISTINCT" | "table"
                                )
                        });
                    }
                } else if output {
                    self.output.get_or_insert(e);
                }
                if !resets.is_empty() {
                    let scoped = !self.state.materialized_inputs.is_empty()
                        && self.active_dependencies(inner).iter().any(|v| {
                            let source = self.resolve_input(v.expression);
                            self.ast.function(source) == "FILTER"
                                && self.state.materialized_inputs.contains(&source)
                        });
                    self.placement_resets
                        .extend(resets.into_iter().map(|modifier| PlacementReset {
                            call: e,
                            input: self.ast.span(input),
                            modifier,
                            scoped,
                        }));
                }
                return;
            }
            "SELECTCOLUMNS" => {
                self.mark_grain(args[0], Some(e));
                self.register_output(e, output);
                if (self.filter_only_packet && materialized
                    || output
                        && self.parent_kind(self.consumer_expression(e)) == Some(EvaluateStatement))
                    && let Some(site) = self.projected_enumeration(e, forced)
                {
                    self.sites.push(site);
                    return;
                }
                self.visit(args[0], false, "", track_top);
                let evaluates = self.evaluates(e);
                if evaluates
                    || self.ast.projections(e).iter().any(|p| {
                        self.reads(p.expression)
                            || self.filter_only_packet
                                && materialized
                                && self.packet_reads_measure(args[0], p.expression)
                    })
                {
                    if !evaluates && !forced {
                        self.state.context_projections.insert(e);
                    }
                    self.sites
                        .push(Site::new(e, "table", true, self.tables(e), forced));
                }
                return;
            }
            "ADDCOLUMNS"
                if output
                    && !forced
                    && self.parent_kind(self.consumer_expression(e)) == Some(EvaluateStatement)
                    && let Some(input) = self.unhinted_input(args[0])
                    && let Some(site) = self.projected_enumeration(input, false) =>
            {
                // Narrow the keys, not the filter context of the per-key calculations.
                let aliases = self.ast.projections(input);
                let extensions = self.ast.projections(e);
                if extensions.is_empty()
                    || extensions.len() * 2 + 1 != args.len()
                    // A query-defined measure can also read the projection or its source.
                    || self.dependencies(args[0], true).iter().any(|v| {
                        self.ast.total_var_uses(v.declaration) != 1 && self.is_table(v.expression)
                    })
                    || extensions.iter().any(|p| {
                        aliases.iter().any(|a| eq(&a.alias, &p.alias))
                            || self.dependencies(p.expression, true).iter().any(|v| {
                                !contains(self.ast.span(p.expression), self.ast.span(v.declaration))
                            })
                    })
                {
                    self.ambiguous(e);
                    return;
                }
                self.register_output(e, true);
                self.highlight_site = None;
                self.sites.push(site);
                return;
            }
            "ADDCOLUMNS" | "SUMMARIZE" | "DISTINCT" => {
                if kind == "SUMMARIZE"
                    && !forced
                    && !output
                    && !materialized
                    && let Some(site) = self.grouped_enumeration(e)
                {
                    self.visit_input(args[0], false);
                    self.mark_grain(args[0], Some(e));
                    self.sites.push(site);
                    return;
                }
                if !forced {
                    self.visit_input(args[0], track_top && kind != "SUMMARIZE");
                } else {
                    if track_top && kind != "SUMMARIZE" {
                        self.track_input_caps(args[0]);
                    }
                    for nested in self.nodes(args[0]) {
                        match self.ast.function(nested) {
                            "TOPN" => {
                                if let [count, _, ..] = self.ast.args(nested)[..] {
                                    self.visit_top_count(nested, count, false);
                                }
                            }
                            "FILTER" => {
                                for predicate in self.ast.args(nested).into_iter().skip(1) {
                                    self.visit_table_dependencies(predicate, true, true);
                                }
                            }
                            "CALENDAR" | "GENERATESERIES" => {
                                for arg in self.ast.args(nested) {
                                    self.visit_table_dependencies(arg, true, false);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.mark_grain(args[0], Some(e));
            }
            "SUMMARIZECOLUMNS" => {
                if !forced && let Some(first) = args.iter().position(|&arg| self.ast.is_label(arg))
                {
                    self.check_card_filters(e, &args[..first]);
                }
                for &arg in &args {
                    if self.ast.is_label(arg) {
                        break;
                    }
                    self.visit_table_dependencies(arg, true, false);
                }
            }
            "FIRSTDATE" | "LASTDATE" | "FIRSTNONBLANK" | "LASTNONBLANK" | "CALENDAR"
            | "GENERATESERIES" => {
                for &arg in &args {
                    if matches!(kind.as_str(), "CALENDAR" | "GENERATESERIES") {
                        self.state.reset_scalars.push((arg, None));
                    }
                    self.visit_table_dependencies(arg, true, false);
                }
            }
            // A packet's ranked keys need a proven intersection, not a
            // context wrapper that ALL would discard before ranking.
            "ALL" | "ALLNOBLANKROW" if materialized && !self.filter_only_packet => {}
            "ROW" | "VALUES" | "CALENDARAUTO" | "DATATABLE" => {}
            _ if !forced => {
                self.ambiguous(e);
                return;
            }
            _ => {}
        }
        self.register_output(e, output);
        let tables = if kind == "SUMMARIZECOLUMNS" {
            distinct(
                args.into_iter()
                    .take_while(|&a| !self.ast.is_label(a))
                    .filter(|&a| {
                        self.ast.is_grouping_column(a) || self.ast.function(a).starts_with("ROLLUP")
                    })
                    .flat_map(|a| self.tables(a)),
            )
        } else {
            self.tables(e)
        };
        self.sites
            .push(Site::new(e, &kind, self.evaluates(e), tables, forced));
    }

    fn counted_only(&self, call: Id) -> bool {
        matches!(
            self.parent_kind(self.consumer_expression(call)),
            Some(VariableDeclaration | QueryVariableDefinition)
        ) && !self.has_bound_use(call, |expr| {
            self.ast
                .ancestors(expr)
                .into_iter()
                .find(|&a| self.ast.kind(a) == CallExpression)
                .is_none_or(|a| self.ast.function(a) != "COUNTROWS")
        })
    }

    fn bound_row_source(&self, call: Id) -> bool {
        self.has_bound_use(call, |expr| {
            !parameters::is_filter_argument(&self.ast, expr)
        })
    }

    fn has_bound_use(&self, call: Id, matches_use: impl Fn(Id) -> bool) -> bool {
        // Assigning another name is not itself a use. Follow lexical aliases.
        let mut pending = vec![call];
        let mut seen = HashSet::new();
        while let Some(node) = pending.pop() {
            let expression = self.consumer_expression(node);
            if let Some(declaration) = self.ast.parent(expression)
                && matches!(
                    self.ast.kind(declaration),
                    VariableDeclaration | QueryVariableDefinition
                )
            {
                if seen.insert(declaration) {
                    pending.extend_from_slice(self.ast.var_uses(declaration));
                }
            } else if node != call && matches_use(expression) {
                return true;
            }
        }
        false
    }

    fn visit_input(&mut self, input: Id, track_top: bool) {
        let value = self.ast.unwrap(input);
        let materialized = self.state.materialized_inputs.contains(&value);
        if materialized
            && self.ast.function(value) == "FILTER"
            && (!self.hint(input).is_empty() || !self.hint(value).is_empty())
        {
            self.visit(input, false, "", track_top);
            return;
        }
        if self.ast.function(value) == "TREATAS" {
            if self.hint(input) == "ignore" || self.hint(value) == "ignore" {
                return;
            }
            if self.hint(input) == "target" || self.hint(value) == "target" {
                self.visit(input, false, "target", track_top);
            } else {
                self.ambiguous(value);
            }
            return;
        }
        if self.ast.function(value) == "FILTER"
            && let [table, predicates @ ..] = self.ast.args(value).as_slice()
        {
            self.visit_input(*table, track_top);
            for &p in predicates {
                self.visit_table_dependencies(p, true, true);
                self.state.reset_scalars.push((p, Some(*table)));
                // The consumer's context cannot reach a predicate evaluated in a VAR.
                if materialized {
                    let direct = self.evaluates(p) || self.reads(p);
                    if !self.counted_only(value)
                        && (direct || self.reads_computed_column(p, *table))
                    {
                        self.grain_table_spans.insert(self.ast.span(value));
                        let inputs = self.active_dependencies(*table);
                        self.state.direct_grain_tables.extend(inputs);
                    }
                    if direct {
                        self.sites
                            .push(Site::new(value, "FILTER", true, vec![], false));
                    }
                }
            }
            return;
        }
        if materialized
            || self.ast.kind(value) == VariableExpression
            || self.ast.kind(value) == IdentifierName
                && self.resolve_variable(value, true).is_some()
            || matches!(
                self.ast.function(value),
                "TOPN"
                    | "GENERATE"
                    | "GENERATEALL"
                    | "NATURALLEFTOUTERJOIN"
                    | "NATURALINNERJOIN"
                    | "ADDMISSINGITEMS"
                    | "CALCULATETABLE"
                    | "SELECTCOLUMNS"
                    | "ADDCOLUMNS"
                    | "SUMMARIZECOLUMNS"
                    | "ROW"
                    | "VALUES"
                    | "SUMMARIZE"
                    | "DISTINCT"
                    | "CALENDAR"
                    | "CALENDARAUTO"
                    | "DATATABLE"
                    | "GENERATESERIES"
            )
        {
            self.visit(input, false, "", track_top);
        } else {
            self.visit_table_dependencies(input, true, false);
        }
    }

    fn visit_table_dependencies(&mut self, input: Id, register_locals: bool, row_predicate: bool) {
        let mut consumer = input;
        while !row_predicate
            && self.ast.kind(self.ast.unwrap(consumer)) == VariableExpression
            && let Some(ret) = self.ast.expr(self.ast.unwrap(consumer))
        {
            consumer = ret;
        }
        for dep in self.active_dependencies(input) {
            let mut outer_local = false;
            let value = self.ast.unwrap(dep.expression);
            if !self.in_query_chain(dep.declaration) {
                if !self.encloses(dep.declaration, consumer) {
                    if row_predicate
                        && filter_modifier(self.ast.function(value))
                        && !self.pure_filter(value)
                        && self.only_filter_uses(dep)
                    {
                        self.ambiguous(value);
                    }
                    continue;
                }
                outer_local = self.encloses(dep.declaration, input);
            }
            if !self.is_table(dep.expression) {
                let start = self.ast.span(dep.expression).start;
                if register_locals && outer_local {
                    self.state.required_locals.insert(start, dep);
                } else if register_locals && self.reads_filter_context(dep.expression) {
                    self.state.required_scalars.insert(start);
                }
                continue;
            }
            let hint = self.variable_hint(dep);
            if hint != "target"
                && self.ast.kind(value) == CallExpression
                && (self.pure_filter(value)
                    || matches!(self.ast.function(value), "TREATAS" | "FILTER")
                        && self
                            .ast
                            .args(value)
                            .first()
                            .is_some_and(|&f| self.safe_filter_source(f))
                        && !self.reads_filter_context(value))
                && !self.evaluates(value)
                && self.only_filter_uses(dep)
            {
                let tops = self
                    .ast
                    .descendants(value)
                    .into_iter()
                    .filter(|&n| self.ast.function(n) == "TOPN")
                    .collect::<Vec<_>>();
                if tops.is_empty() {
                    continue;
                }
                if let Some(&source) = self.ast.args(value).first()
                    && tops
                        .iter()
                        .all(|&t| contains(self.ast.span(source), self.ast.span(t)))
                {
                    self.visit_input(source, false);
                    if !tops.iter().all(|&t| {
                        self.state
                            .visited
                            .contains(&(self.ast.span(t).start, false, false))
                    }) {
                        self.ambiguous(value);
                    }
                } else {
                    self.ambiguous(value);
                }
                continue;
            }
            self.visit(dep.expression, false, hint, false);
        }
    }

    fn register_output(&mut self, c: Id, output: bool) {
        if output {
            self.output = Some(c);
        }
        let mut complete = self.ast.function(c) != "GROUPBY";
        let mut computed = HashSet::new();
        if output
            && matches!(
                self.ast.function(c),
                "SELECTCOLUMNS" | "ADDCOLUMNS" | "SUMMARIZE"
            )
        {
            let input = self.ast.args(c)[0];
            computed = self.computed_columns(input, &mut HashMap::new());
            if self.ast.function(c) == "ADDCOLUMNS" && !computed.is_empty()
                || !self.has_known_lineage(input, &mut HashMap::new())
                || self.ast.function(c) == "SUMMARIZE" && !computed.is_disjoint(&self.group_keys(c))
            {
                complete = false;
            }
        }
        let iterator = matches!(self.ast.function(c), "ADDCOLUMNS" | "SELECTCOLUMNS");
        let card_input = self.filtered_row_input(c);
        let card = matches!(self.ast.function(c), "ROW" | "SUMMARIZECOLUMNS")
            && self.card_projection(c).is_some();
        for p in self.ast.projections(c) {
            let expr = self.ast.without_ignore(p.expression);
            match self.ast.function(c) {
                "ROW" => {
                    self.state.card_scalars.insert(expr);
                    self.state.reset_scalars.push((expr, None));
                }
                "ADDCOLUMNS" | "SELECTCOLUMNS" | "SUMMARIZE" => {
                    self.state
                        .reset_scalars
                        .push((expr, Some(self.ast.args(c)[0])));
                }
                _ => {}
            }
            // In an iterator, CALCULATE transitions the current row. Only
            // replay measures and scalar combinations known to preserve it.
            let mut pairable = !self.references(expr, &computed)
                && (!iterator
                    || self.nodes(expr).all(|n| match self.ast.kind(n) {
                        CallExpression => match self.ast.function(n) {
                            // Authored filters must run before the row transition.
                            "CALCULATE" => self.ast.argument_slot_count(n) == 1,
                            "DIVIDE" | "IF" | "SWITCH" | "COALESCE" | "ROUND" | "ABS" | "BLANK" => {
                                true
                            }
                            _ => false,
                        },
                        IdentifierName | QuotedName
                            if self.parent_kind(n) != Some(QualifiedName) =>
                        {
                            !self.is_table(n)
                        }
                        _ => true,
                    }));
            for dep in self.active_dependencies(expr) {
                let outer_local = !self.in_query_chain(dep.declaration);
                if outer_local && !self.encloses(dep.declaration, c) {
                    continue;
                }
                let value = self.ast.unwrap(dep.expression);
                if card && !self.is_table(value) && !self.only_filter_uses(dep) {
                    self.state.card_scalars.insert(dep.expression);
                }
                if card_input.is_some_and(|input| input.contains(self.ast.span(dep.declaration)))
                    && self.variable_hint(dep).is_empty()
                {
                    // The whole initializer already runs in the card's context.
                    self.state.reset_scalars.push((dep.expression, None));
                    if self.is_table(value)
                        || self.evaluates(value)
                        || self.reads_filter_context(value)
                    {
                        pairable = false;
                    }
                    continue;
                }
                if self.is_table(value) {
                    let hint = self.variable_hint(dep);
                    if hint == "ignore"
                        || hint != "target"
                            && self.ast.kind(value) == CallExpression
                            && self.pure_filter(value)
                            && self.only_filter_uses(dep)
                    {
                        continue;
                    }
                    self.visit(dep.expression, false, hint, false);
                    if card && let Some(projection) = self.card_projection(dep.expression) {
                        self.mark_card_evaluation(dep.expression, projection);
                    }
                    pairable = false;
                } else {
                    let reads = self.reads_filter_context(value);
                    let start = self.ast.span(dep.expression).start;
                    if outer_local {
                        self.state.required_locals.insert(start, dep);
                    } else if reads {
                        self.state.required_scalars.insert(start);
                    }
                    if self.evaluates(value) || reads {
                        pairable = false;
                    }
                }
            }
            if !output {
                continue;
            }
            self.aliases.entry(key(&p.alias)).or_insert(p.expression);
            if pairable && self.evaluates(expr) {
                self.state.pairable.insert(p.expression);
            }
        }
        if output && complete && !self.state.pairable.is_empty() {
            self.highlight_site = Some(c);
        }
    }
}

impl Plan {
    fn grouped_enumeration(&mut self, summary: Id) -> Option<Site> {
        let args = self.ast.args(summary);
        let [filter, keys @ ..] = args.as_slice() else {
            return None;
        };
        if !self.hint(*filter).is_empty() {
            return None;
        }
        let filter = self.ast.unwrap(*filter);
        if keys.is_empty() || self.ast.function(filter) != "FILTER" || !self.hint(filter).is_empty()
        {
            return None;
        }
        let [all, predicate] = self.ast.args(filter)[..] else {
            return None;
        };
        if !self.hint(all).is_empty() {
            return None;
        }
        let all = self.ast.unwrap(all);
        if self.ast.function(all) != "ALL"
            || !self.hint(all).is_empty()
            || self.evaluates(predicate)
            || self.reads(predicate)
        {
            return None;
        }
        let [source] = self.ast.args(all)[..] else {
            return None;
        };
        if !matches!(self.ast.kind(source), QuotedName | IdentifierName)
            || self.ast.is_variable(source)
        {
            return None;
        }
        let table = self.ast.name(source);
        keys.iter()
            .all(|&k| {
                self.qualified(self.ast.unwrap(k))
                    .is_some_and(|(t, _)| eq(t, table))
            })
            .then(|| Site::new(all, "enumeratedTable", false, vec![table.to_owned()], false))
    }

    fn projected_enumeration(&mut self, projection: Id, forced: bool) -> Option<Site> {
        if self.ast.function(projection) != "SELECTCOLUMNS" || self.omitted(projection) {
            return None;
        }
        let args = self.ast.args(projection);
        let [filter, _, column, ..] = args[..] else {
            return None;
        };
        let column = self.ast.unwrap(column);
        let bound_input = self.ast.kind(self.ast.unwrap(filter)) == IdentifierName;
        let (pairs, remainder) = args[1..].as_chunks::<2>();
        if !remainder.is_empty()
            || (!bound_input && pairs.len() > 1)
            || pairs.iter().any(|p| !self.ast.is_label(p[0]))
            || pairs
                .iter()
                .skip(1)
                .any(|p| !self.same_column(column, self.ast.unwrap(p[1])))
        {
            return None;
        }
        if bound_input
            && self.has_hints
            && (!self.hint(filter).is_empty()
                || self
                    .dependencies(filter, true)
                    .iter()
                    .any(|&v| !self.variable_hint(v).is_empty()))
        {
            return None;
        }
        let resolve = |id| {
            if bound_input {
                self.resolve_input(id)
            } else {
                id
            }
        };
        let filter = resolve(filter);
        if self.ast.function(filter) != "FILTER"
            || self.omitted(filter)
            || !self.hint(filter).is_empty()
        {
            return None;
        }
        let [all, bound] = self.ast.args(filter)[..] else {
            return None;
        };
        let all = resolve(all);
        if self.ast.function(all) != "ALL" || self.omitted(all) || !self.hint(all).is_empty() {
            return None;
        }
        if pairs.iter().any(|p| self.is_measure(self.ast.name(p[0]))) {
            self.ambiguous(projection);
            return None;
        }
        let site = self.enumeration_site(all, bound, column, forced);
        if site.is_none() && bound_input && !forced {
            // Generic context around ALL cannot restrict the enumerated keys.
            self.ambiguous(filter);
        }
        site
    }

    fn enumeration_site(&self, all: Id, bound: Id, column: Id, forced: bool) -> Option<Site> {
        let [field] = self.ast.args(all)[..] else {
            return None;
        };
        let (t, c) = self.qualified(field)?;
        let (other_table, other_column) = self.qualified(column)?;
        if self.evaluates(field)
            || !eq(t, other_table)
            || !eq(c, other_column)
            || !self.column_bound(bound, t, Some(c))
        {
            return None;
        }
        let mut site = Site::new(all, "ALL", false, vec![t.to_owned()], forced);
        site.enumerated_key = Some(json!({ "table": t, "column": c }));
        Some(site)
    }

    fn grouped_input(&self, input: Id) -> Option<(Id, Option<ResultScope>)> {
        if self.ast.kind(self.ast.unwrap(input)) != IdentifierName {
            return None;
        }
        let resolved = self.resolve_input(input);
        if self.ast.function(resolved) == "SUMMARIZECOLUMNS" {
            return Some((resolved, None));
        }
        let (summary, scope, _) = self.aggregate_scope(resolved)?;
        // Visiting the summary directly bypasses every reference up to the wrapper.
        let mut value = input;
        while value != resolved {
            if !self.hint(value).is_empty() {
                return None;
            }
            value = match self.ast.kind(value) {
                ParenthesizedExpression => self.ast.expr(value)?,
                IdentifierName => {
                    let v = self.resolve_variable(value, true)?;
                    if self.ast.total_var_uses(v.declaration) != 1
                        || !self.hint(v.declaration).is_empty()
                    {
                        return None;
                    }
                    v.expression
                }
                _ => return None,
            };
        }
        if self.ast.args(resolved).len() != 2
            || !self.hint(resolved).is_empty()
            || !self.hint(summary).is_empty()
            || scope.overridden.is_some()
            || self
                .ast
                .projections(summary)
                .iter()
                .any(|p| self.is_measure(&p.alias) || self.ast.function(p.expression) != "SUM")
        {
            return None;
        }
        Some((summary, Some(scope)))
    }

    fn is_grouped_summary(&mut self, summary: Id, args: &[Id]) -> bool {
        let keys = self
            .ast
            .args(summary)
            .into_iter()
            .take_while(|&a| !self.ast.is_label(a))
            .filter_map(|a| self.qualified(a).map(|(t, c)| (key(t), key(c))))
            .collect::<HashSet<_>>();
        let has_key = |plan: &Self, n| {
            plan.qualified(n)
                .is_some_and(|(t, c)| keys.contains(&(key(t), key(c))))
        };
        let mut aliases = HashSet::new();
        for p in self.ast.projections(summary) {
            if !aliases.insert(key(&p.alias)) || keys.iter().any(|(_, name)| *name == key(&p.alias))
            {
                return false;
            }
        }
        let mut i = 1;
        while i < args.len() && !self.ast.is_label(args[i]) {
            if !has_key(self, args[i]) {
                return false;
            }
            i += 1;
        }
        for pair in args[i..].chunks(2) {
            if pair.len() != 2 || !self.ast.is_label(pair[0]) {
                return false;
            }
            let iterator = self.ast.unwrap(pair[1]);
            if !aggregate(self.ast.function(iterator)) || self.omitted(iterator) {
                return false;
            }
            let [group, row] = self.ast.args(iterator)[..] else {
                return false;
            };
            if self.ast.function(group) != "CURRENTGROUP"
                || self.omitted(group)
                || !self.ast.args(group).is_empty()
                || self.evaluates(row)
                || self.reads_filter_context(row)
            {
                return false;
            }
            for n in self.nodes(row) {
                match self.ast.kind(n) {
                    IdentifierName | QuotedName
                        if !matches!(self.parent_kind(n), Some(CallExpression | QualifiedName)) =>
                    {
                        return false;
                    }
                    VariationExpression => return false,
                    QualifiedName if !has_key(self, n) => return false,
                    BracketedName
                        if self.ast.is_unqualified_member(n)
                            && !aliases.contains(&key(self.ast.name(n))) =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
        }
        true
    }

    fn filtered_aggregate(
        &self,
        calculation: Id,
        predicate: Id,
    ) -> Option<(Id, Option<ResultScope>)> {
        let (summary, scope, legacy) = self.aggregate_scope(calculation)?;
        let label = self.ast.projections(summary).pop()?.alias;
        if !self.nonblank_alias(predicate, &label) {
            return None;
        }
        // Preserve the original two-site control. New shapes have one summary input.
        if legacy && scope.overridden.is_none() {
            return Some((calculation, None));
        }
        // Only bypass the wrapper when it has no placement directive of its own.
        let target = match self.hint(calculation) {
            "" => summary,
            "target" if !self.hint(summary).is_empty() => return None,
            _ => calculation,
        };
        Some((target, Some(scope)))
    }

    fn aggregate_scope(&self, calculation: Id) -> Option<(Id, ResultScope, bool)> {
        if self.ast.function(calculation) != "CALCULATETABLE" || self.omitted(calculation) {
            return None;
        }
        let args = self.ast.args(calculation);
        let summary = *args.first()?;
        if self.ast.function(summary) != "SUMMARIZECOLUMNS" || self.omitted(summary) {
            return None;
        }
        let columns = self.ast.args(summary);
        let [keys @ .., label, agg] = columns.as_slice() else {
            return None;
        };
        let (table, _) = self.qualified(*keys.first()?)?;
        if !self.ast.is_label(*label) {
            return None;
        }
        let mut names = HashSet::new();
        for &field in keys {
            let (t, c) = self.qualified(field)?;
            if !eq(t, table)
                || self.evaluates(field)
                || eq(c, self.ast.name(*label))
                || !names.insert(key(c))
            {
                return None;
            }
        }
        let mut legacy = keys.len() == 1;
        for &filter in &args[1..] {
            if self.evaluates(filter) {
                return None;
            }
            if !self.column_bound(filter, table, None) {
                if !self.literal_membership(filter, table) {
                    return None;
                }
                legacy = false;
            }
        }
        if self.omitted(*agg) {
            return None;
        }
        let overridden = match self.ast.args(*agg)[..] {
            [value]
                if (self.ast.function(*agg) == "SUM"
                    || legacy && aggregate(self.ast.function(*agg)))
                    && self.qualified(value).is_some_and(|(t, _)| eq(t, table))
                    && !self.evaluates(value) =>
            {
                None
            }
            [measure, filter] if self.ast.function(*agg) == "CALCULATE" => {
                let name = self.ast.name(measure);
                if self.ast.kind(measure) != BracketedName
                    || eq(name, self.ast.name(*label))
                    || names.contains(&key(name))
                    || self.local_measures.contains(&key(name))
                    || !self.model.schema.is_null() && !self.model.is_measure(name, Some(table))
                    || self.ast.kind(filter) != BinaryExpression
                    || self.operator(filter) != "="
                    || self.evaluates(filter)
                {
                    return None;
                }
                let [left, right] = self.ast.children(filter)[..] else {
                    return None;
                };
                let (t, c) = self.qualified(left)?;
                if !eq(t, table)
                    || names.contains(&key(c))
                    || eq(c, name)
                    || self.ast.kind(right) != LiteralExpression
                {
                    return None;
                }
                Some(c.to_owned())
            }
            _ => return None,
        };
        Some((
            summary,
            ResultScope {
                table: table.to_owned(),
                overridden,
            },
            legacy,
        ))
    }

    fn literal_membership(&self, filter: Id, table: &str) -> bool {
        if self.ast.kind(filter) != MembershipExpression || !eq(self.operator(filter), "IN") {
            return false;
        }
        let [field, values] = self.ast.children(filter)[..] else {
            return false;
        };
        let items = self.ast.children(values);
        self.qualified(field).is_some_and(|(t, _)| eq(t, table))
            && self.ast.kind(values) == TableConstructorExpression
            && !items.is_empty()
            && items
                .iter()
                .all(|&item| self.ast.kind(item) == LiteralExpression)
    }

    fn nonblank_alias(&self, predicate: Id, label: &str) -> bool {
        let negation = self.ast.unwrap(predicate);
        if self.ast.kind(negation) != PrefixUnaryExpression || !eq(self.operator(negation), "NOT") {
            return false;
        }
        let Some(blank) = self.ast.expr(negation).map(|n| self.ast.unwrap(n)) else {
            return false;
        };
        if self.ast.function(blank) != "ISBLANK" {
            return false;
        }
        let [alias] = self.ast.args(blank)[..] else {
            return false;
        };
        self.ast.kind(alias) == BracketedName
            && eq(label, self.ast.name(alias))
            && !self.is_measure(self.ast.name(alias))
    }

    fn column_bound(&self, expr: Id, table: &str, column: Option<&str>) -> bool {
        let comparison = self.ast.unwrap(expr);
        if self.ast.kind(comparison) != BinaryExpression {
            return false;
        }
        let [left, right] = self.ast.children(comparison)[..] else {
            return false;
        };
        let op = self.operator(comparison);
        if op == "&&" {
            return self.column_bound(left, table, column)
                && self.column_bound(right, table, column);
        }
        if !matches!(op, "=" | "==" | "<>" | "<" | "<=" | ">" | ">=")
            || !self
                .qualified(left)
                .is_some_and(|(t, c)| eq(t, table) && column.is_none_or(|name| eq(c, name)))
        {
            return false;
        }
        let right = self.ast.unwrap(right);
        if column.is_some() && self.ast.kind(right) == BinaryExpression {
            let [anchor, offset] = self.ast.children(right)[..] else {
                return false;
            };
            return matches!(self.operator(right), "+" | "-")
                && self.ast.kind(offset) == LiteralExpression
                && self.ast.text(offset).parse::<u32>().is_ok()
                && self.date_anchor(anchor, true);
        }
        self.date_anchor(right, column.is_some())
    }

    fn date_anchor(&self, expr: Id, allow_variable: bool) -> bool {
        let mut value = self.ast.unwrap(expr);
        if allow_variable && self.ast.kind(value) == IdentifierName {
            let Some(v) = self.resolve_variable(value, true) else {
                return false;
            };
            if !self.variable_hint(v).is_empty() {
                return false;
            }
            value = self.ast.unwrap(v.expression);
        }
        self.ast.kind(value) == LiteralExpression
            || match self.ast.function(value) {
                "TODAY" => !self.omitted(value) && self.ast.args(value).is_empty(),
                "DATE" => {
                    let args = self.ast.args(value);
                    !self.omitted(value)
                        && args.len() == 3
                        && args.iter().all(|&a| self.ast.kind(a) == LiteralExpression)
                }
                _ => false,
            }
    }
}

fn iterator_aggregate(name: &str) -> bool {
    matches!(
        name,
        "SUMX"
            | "RANKX"
            | "GEOMEANX"
            | "COUNTAX"
            | "COUNTX"
            | "AVERAGEX"
            | "MINX"
            | "MAXX"
            | "PRODUCTX"
            | "MEDIANX"
            | "CONCATENATEX"
            | "STDEVX.S"
            | "STDEVX.P"
            | "VARX.S"
            | "VARX.P"
            | "PERCENTILEX.INC"
            | "PERCENTILEX.EXC"
    )
}

fn aggregate(name: &str) -> bool {
    iterator_aggregate(name)
        || matches!(
            name,
            "SUM"
                | "GEOMEAN"
                | "COUNTROWS"
                | "AVERAGE"
                | "MIN"
                | "MAX"
                | "DISTINCTCOUNT"
                | "DISTINCTCOUNTNOBLANK"
                | "COUNT"
                | "COUNTA"
                | "COUNTBLANK"
                | "AVERAGEA"
                | "MINA"
                | "MAXA"
                | "PRODUCT"
                | "MEDIAN"
                | "STDEV.S"
                | "STDEV.P"
                | "VAR.S"
                | "VAR.P"
                | "PERCENTILE.INC"
                | "PERCENTILE.EXC"
        )
}

fn filter_modifier(name: &str) -> bool {
    matches!(
        name,
        "ALL" | "ALLEXCEPT" | "ALLNOBLANKROW" | "ALLSELECTED" | "REMOVEFILTERS" | "KEEPFILTERS"
    )
}

fn table_function(name: &str) -> bool {
    filter_modifier(name)
        || matches!(
            name,
            "CALCULATETABLE"
                | "ADDCOLUMNS"
                | "SELECTCOLUMNS"
                | "CROSSJOIN"
                | "EXCEPT"
                | "INTERSECT"
                | "FIRSTDATE"
                | "LASTDATE"
                | "FIRSTNONBLANK"
                | "LASTNONBLANK"
                | "SUMMARIZECOLUMNS"
                | "SUMMARIZE"
                | "GROUPBY"
                | "ROW"
                | "TOPN"
                | "FILTER"
                | "TREATAS"
                | "GENERATE"
                | "GENERATEALL"
                | "ADDMISSINGITEMS"
                | "NATURALLEFTOUTERJOIN"
                | "NATURALINNERJOIN"
                | "UNION"
                | "VALUES"
                | "DISTINCT"
                | "GENERATESERIES"
                | "CALENDAR"
                | "CALENDARAUTO"
                | "DATATABLE"
        )
}

fn scalar_function(name: &str) -> bool {
    aggregate(name)
        || matches!(
            name,
            "CALCULATE"
                | "COALESCE"
                | "IF"
                | "EDATE"
                | "DATE"
                | "DIVIDE"
                | "ROUND"
                | "SELECTEDVALUE"
                | "HASONEVALUE"
                | "HASONEFILTER"
                | "ISFILTERED"
                | "ISCROSSFILTERED"
                | "ISINSCOPE"
                | "SWITCH"
                | "CONTAINS"
                | "CONTAINSROW"
                | "ISEMPTY"
                | "FIRSTNONBLANKVALUE"
                | "LASTNONBLANKVALUE"
        )
}

fn context_function(name: &str) -> bool {
    matches!(
        name,
        "SELECTEDVALUE"
            | "HASONEVALUE"
            | "HASONEFILTER"
            | "ISFILTERED"
            | "ISCROSSFILTERED"
            | "ISINSCOPE"
            | "FILTERS"
            | "ALLSELECTED"
            | "ALLEXCEPT"
            | "ISEMPTY"
            | "CONTAINS"
            | "CONTAINSROW"
            | "CALCULATETABLE"
            | "FIRSTDATE"
            | "LASTDATE"
            | "FIRSTNONBLANK"
            | "LASTNONBLANK"
            | "FIRSTNONBLANKVALUE"
            | "LASTNONBLANKVALUE"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(dax: &str) -> Plan {
        Plan::new(dax.to_owned(), &Value::Null, &Value::Null).unwrap()
    }

    #[test]
    fn packet_consumers_keep_shared_sites_even_when_the_body_precedes_the_header() {
        let plan = analyze(include_str!("../tests/fixtures/fused.dax.txt"));
        let consumers: Vec<_> = plan.packet_sites.values().collect();
        assert_eq!(consumers.len(), 5);
        let [country, colors, metadata, countries, color] = consumers[..] else {
            unreachable!()
        };
        assert!(metadata.is_empty());
        for (header, body) in [(country, countries), (color, colors)] {
            assert_eq!(header.len(), 2);
            assert_eq!(body.len(), 1);
            assert!(header.contains(&body[0]));
        }
        assert!(country.iter().all(|site| !color.contains(site)));
    }

    #[test]
    fn grouped_rows_filter_the_materialized_summary_only() {
        let plan = analyze(
            r#"DEFINE VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], "V", SUM('T'[X]))
            EVALUATE GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))"#,
        );
        assert_eq!(plan.analysis["tier"], "Canonical");
        assert_eq!(plan.sites.len(), 1);
        assert_eq!(plan.sites[0].kind, "SUMMARIZECOLUMNS");
        assert!(plan.output.is_none());
    }

    #[test]
    fn enumeration_uses_the_bound_column_despite_operator_trivia() {
        let plan = analyze(
            r#"EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] /* inclusive */ >= TODAY()), "D", 'T'[D])"#,
        );
        assert_eq!(plan.sites.len(), 1);
        assert_eq!(
            plan.sites[0].enumerated_key,
            Some(json!({ "table": "T", "column": "D" }))
        );
    }

    #[test]
    fn aligned_top_rank_can_use_a_projected_alias() {
        let plan = analyze(
            r#"EVALUATE SELECTCOLUMNS(TOPN(10, VALUES('T'[D]), 'T'[D], DESC), "Date", 'T'[D])
            ORDER BY [Date] /* direction */ DESC"#,
        );
        assert_eq!(plan.tops.len(), 1);
        assert!(plan.aligned(plan.tops[0]));
        assert!(!plan.top_after_output);
    }
}
