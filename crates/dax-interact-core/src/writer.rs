use crate::*;
use NodeKind::*;
use dax_core::{
    BoundaryOwnership, TextEdit, TextSpan, apply_edits, apply_edits_in_span, quote_bracketed_name,
    quote_string_literal,
};

pub const AMBIGUOUS: &str = "DAXR2004_AMBIGUOUS_FILTER_TARGET";
// A CALCULATETABLE may need both an argument and an outer context wrapper.
pub type Applications = IndexMap<(Id, bool), (Site, Vec<String>)>;

pub(crate) struct Writer<'a, 'b> {
    pub plan: &'a Plan,
    pub request: &'a Value,
    pub trace: Option<&'b mut RewriteTrace<'a>>,
    pub edits: Vec<(usize, usize, String)>,
    pub added_output_columns: Vec<Value>,
    pub removed: HashMap<Id, HashSet<usize>>,
    pub declarations: HashSet<usize>,
    pub intersected: HashSet<usize>,
    hoisted: IndexMap<String, String>,
    pub injected: usize,
    pub ranking_filters: Vec<(String, Vec<Span>)>,
    pub pending: HashSet<String>,
    pub deferred: HashMap<usize, Vec<(Site, Value, String)>>,
    pub key_types: Vec<Option<String>>,
    pub cursor: usize,
}

impl<'a, 'b> Writer<'a, 'b> {
    pub fn new(
        plan: &'a Plan,
        request: &'a Value,
        trace: Option<&'b mut RewriteTrace<'a>>,
    ) -> Self {
        Self {
            plan,
            request,
            trace,
            edits: vec![],
            added_output_columns: vec![],
            removed: HashMap::new(),
            declarations: HashSet::new(),
            intersected: HashSet::new(),
            hoisted: IndexMap::new(),
            injected: 0,
            ranking_filters: vec![],
            pending: HashSet::new(),
            deferred: HashMap::new(),
            key_types: vec![],
            cursor: 0,
        }
    }

    pub fn insert(&mut self, pos: usize, text: String) {
        self.edits.push((pos, pos, text));
    }

    pub fn replace(&mut self, id: Id, text: String) {
        let s = self.plan.ast.span(id);
        self.edits.push((s.start, s.end, text));
    }

    pub fn render(&mut self, expr: Option<Id>) -> Result<String, Refusal> {
        let ast = &self.plan.ast;
        let rendered = if let Some(i) = expr {
            let s = ast.span(i);
            let edits: Vec<_> = self
                .edits
                .iter()
                .filter(|(a, b, _)| *a >= s.start && *b <= s.end && *a < s.end)
                .map(|(a, b, t)| TextEdit {
                    span: TextSpan {
                        start: *a as u32,
                        length: (b - a) as u32,
                    },
                    replacement: t,
                })
                .collect();
            apply_edits_in_span(
                ast.dax(),
                TextSpan {
                    start: s.start as u32,
                    length: (s.end - s.start) as u32,
                },
                &edits,
                BoundaryOwnership::Start,
            )
        } else {
            let edits: Vec<_> = self
                .edits
                .iter()
                .map(|(a, b, t)| TextEdit {
                    span: TextSpan {
                        start: *a as u32,
                        length: (b - a) as u32,
                    },
                    replacement: t,
                })
                .collect();
            apply_edits(ast.dax(), &edits)
        };
        rendered.map_err(|_| {
            self.ambiguous_target(
                "Conflicting rewrite sites.",
                None,
                "Correct the interaction or bind an explicit parameter.",
            )
        })
    }

    fn hoist(&mut self, f: &Filter, highlight: bool) -> String {
        if let Some(n) = self.hoisted.get(&f.expression) {
            return n.clone();
        }
        let prefix = if highlight { "__ix_hl" } else { "__ix_f" };
        let dax = key(self.plan.ast.dax());
        let name = (1..)
            .map(|n| format!("{prefix}{n}"))
            .find(|n| !dax.contains(&key(n)) && !self.hoisted.values().any(|v| v == n))
            .unwrap();
        self.hoisted.insert(f.expression.clone(), name.clone());
        name
    }

    pub fn ambiguous_target(
        &mut self,
        message: &str,
        node: Option<Id>,
        hint: &'static str,
    ) -> Refusal {
        if let Some(t) = self.trace.as_deref_mut() {
            t.ambiguous(node, &format!("{message} {hint}"));
        }
        let mut e = Refusal::new(message).code(AMBIGUOUS).hint(hint);
        e.node = node;
        e
    }

    pub fn missing(&mut self) -> Refusal {
        self.ambiguous_target(
            "No unambiguous target for filter.",
            self.plan.output,
            "Add a filterSlot or filter-target hint.",
        )
    }

    pub fn inject(
        &mut self,
        filters: &[Filter],
        targeted: &[TargetFilter],
        highlights: &[Filter],
        scoped_highlights: &[TargetFilter],
    ) -> Result<(), Refusal> {
        let plan = self.plan;
        let ast = &plan.ast;
        let order = list(&self.request["orderBy"]);
        let dynamic = !order.is_empty();
        let ranks = plan.reset_ranks(order);
        let forced = plan.sites.iter().any(|s| s.forced);
        let sites = if dynamic {
            &plan.dynamic_sort_sites
        } else {
            &plan.sites
        };
        let mut applications = Applications::new();
        // A bound global predicate may have been consumed at just one site.
        // Only compare the remaining global filters with the target contexts.
        let global_context: HashSet<_> = filters
            .iter()
            .filter(|g| !targeted.is_empty() && g.mode() == "keepFilters")
            .map(|g| g.context_key(&plan.model))
            .collect::<Result<_, _>>()?;
        for (filter, scope, highlight) in filters
            .iter()
            .map(|f| (f, None, false))
            .chain(targeted.iter().map(|t| (&t.filter, Some(t), false)))
            .chain(highlights.iter().map(|f| (f, None, true)))
            .chain(scoped_highlights.iter().map(|t| (&t.filter, Some(t), true)))
        {
            let p = &filter.predicate;
            let mode = p["mode"].as_str().unwrap_or("keepFilters");
            if plan.ranked_packet && mode == "nonVisual" {
                return Err(self.missing());
            }
            if mode == "replace" || !p["parameter"].is_null() {
                return Err(Refusal::new(
                    "Replacement or named predicate requires a matching parameter with a default.",
                ));
            }
            let fields = fields(p);
            let reaches = |tables: &[String]| {
                fields.iter().any(|f| {
                    tables.iter().any(|t| {
                        plan.model
                            .reaches(f["table"].as_str().unwrap_or_default(), t)
                    })
                })
            };
            let unknown = plan.model.schema.is_null();
            // Match each selection after all local sites are known. A reset cannot
            // change VARs declared outside the calculation's input.
            let resets = if forced || highlight || mode == "nonVisual" {
                HashMap::new()
            } else {
                plan.placement_resets_for(&fields, &ranks)
            };
            let inside_reset = |node| resets.values().any(|input| input.contains(ast.span(node)));
            let mut targets: Vec<_> = sites
                .iter()
                .filter(|s| plan.filter_target(s, forced, reaches))
                .filter(|s| mode != "nonVisual" || s.kind == "SUMMARIZECOLUMNS")
                .filter(|s| !inside_reset(s.node) || fields.len() > 1 && s.kind == "CALCULATETABLE")
                .collect();
            if let Some(scope) = scope {
                if global_context.contains(&scope.context) {
                    continue;
                }
                if let Err(error) = plan.restrict_sites(scope, &mut targets) {
                    if let Some(trace) = self.trace.as_deref_mut() {
                        trace.ambiguous(error.node, "Check target ownership and the filter context of each shared evaluation.");
                    }
                    return Err(error);
                }
            }
            if highlight {
                let grain = |s: &Site| {
                    let span = ast.span(s.node);
                    s.kind == "scalar" && plan.grain_scalars.contains(&span.start)
                        || plan.grain_table_spans.iter().any(|g| g.contains(span))
                };
                let affected: Vec<_> = sites
                    .iter()
                    .filter(|s| grain(s) && (s.evaluates || unknown || reaches(&s.tables)))
                    .map(|s| ast.span(s.node))
                    .collect();
                if affected
                    .iter()
                    .any(|s| plan.shared_bound_scalars.contains(&s.start))
                {
                    return Err(self.ambiguous_target(
                        "Highlight would change a bound shared with the output.",
                        plan.output,
                        "Use separate VARs for the bound and the projected value.",
                    ));
                }
                targets.retain(|s| !grain(s));
                for target in &targets {
                    let s = ast.span(target.node);
                    if let Some(&(top, _, _)) =
                        plan.iterator_ranks.iter().find(|(top, eval, tables)| {
                            s.contains(ast.span(*top)) && (*eval || unknown || reaches(tables))
                        })
                    {
                        return Err(self.ambiguous_target(
                            "Highlight could change the rows selected by TOPN inside the iterator.",
                            Some(top),
                            "Use a separate baseline-key VAR with explicit filters and ignore-filters; compute selected values outside TOPN.",
                        ));
                    }
                    if plan.shared_top_count_tables.iter().any(|g| g.contains(s)) {
                        return Err(self.ambiguous_target(
                            "Highlight would alter a table shared with the TOPN count.",
                            Some(target.node),
                            "Use a separate table VAR for the TOPN count.",
                        ));
                    }
                    if plan
                        .inline_top_counts
                        .iter()
                        .any(|(g, eval, t)| s.contains(*g) && (*eval || unknown || reaches(t)))
                    {
                        return Err(self.ambiguous_target(
                            "Highlight would alter an inline TOPN count expression.",
                            Some(target.node),
                            "Extract the TOPN count into a query-level VAR.",
                        ));
                    }
                    if plan
                        .shared_top_count_tables
                        .iter()
                        .chain(&affected)
                        .any(|g| s.contains(*g))
                    {
                        return Err(self.ambiguous_target(
                            "Highlight would change the inputs that determine the result rows.",
                            Some(target.node),
                            "Extract the row selection inputs into query-level VARs.",
                        ));
                    }
                }
            }
            if targets.is_empty()
                || !forced
                    && (sites.iter().any(|s| {
                        s.enumerated_key.is_some()
                            && scope.is_none_or(|t| plan.target_includes(t, s.node))
                            && !targets.iter().any(|t| s.node == t.node)
                    }) || list(&plan.analysis["diagnostics"])
                        .iter()
                        .any(|d| d["code"] == AMBIGUOUS))
            {
                return Err(self.missing());
            }
            let expr = if targets.len() > 1
                || highlight
                || p["kind"] != "set"
                || list(&p["values"]).len() > 1
                || fields.len() > 1
            {
                self.hoist(filter, highlight)
            } else {
                filter.expression.clone()
            };
            let can_rank = dynamic
                && mode == "keepFilters"
                && (scope.is_none() || plan.packet_sites.len() == 1);
            let applied = filter.apply(&expr);
            if can_rank {
                self.ranking_filters
                    .push((applied.clone(), resets.values().copied().collect()));
            }
            let mut used = false;
            for t in targets {
                let start = ast.span(t.node).start;
                if dynamic && t.kind == "ranking" && plan.output_ranks.contains_key(&start) {
                    continue;
                }
                let deferred = plan.rank_only_owners.get(&start).filter(|_| dynamic);
                let mut place = |site: &Site, text: String| {
                    if let Some(owner) = deferred {
                        self.deferred.entry(owner.start).or_default().push((
                            site.clone(),
                            p.clone(),
                            text,
                        ));
                        Ok(())
                    } else {
                        used = true;
                        self.add(&mut applications, site, p, text)
                    }
                };
                if resets.contains_key(&t.node) || inside_reset(t.node) {
                    if !inside_reset(t.node) {
                        let mut outer = t.clone();
                        outer.kind = "table".into();
                        place(&outer, applied.clone())?;
                    }
                    // Keep the remaining tuple correlated when an authored
                    // filter inside the calculation could replace its fields.
                    if fields.len() > 1 {
                        let remaining = fields
                            .iter()
                            .filter(|f| !plan.clears_tuple_field(t.node, f))
                            .map(field_dax)
                            .collect::<Vec<_>>();
                        if !remaining.is_empty() {
                            place(
                                t,
                                filter
                                    .apply(&format!("SUMMARIZE({expr}, {})", remaining.join(", "))),
                            )?;
                        }
                    }
                    continue;
                }
                place(
                    t,
                    if t.enumerated_key.is_some() {
                        expr.clone()
                    } else {
                        applied.clone()
                    },
                )?;
            }
            if !used {
                if !can_rank {
                    return Err(self.missing());
                }
                self.pending.insert(applied);
            }
        }
        self.apply_filters(applications);
        Ok(())
    }

    pub fn add(
        &mut self,
        apps: &mut Applications,
        t: &Site,
        p: &Value,
        text: String,
    ) -> Result<(), Refusal> {
        let f = fields(p);
        if let Some(scope) = &t.result_scope
            && f.iter().any(|field| {
                !model::same(&field["table"], &scope.table)
                    || scope
                        .overridden
                        .as_ref()
                        .is_some_and(|c| model::same(&field["column"], c))
            })
        {
            return Err(self.missing());
        }
        if let Some(k) = &t.enumerated_key
            && (f.len() != 1 || !matches(k, &f[0]))
        {
            return Err(self.missing());
        }
        if matches!(t.kind.as_str(), "SUMMARIZECOLUMNS" | "ADDMISSINGITEMS")
            && p["mode"].as_str().unwrap_or("keepFilters") == "keepFilters"
        {
            self.intersect_cluster(t.node, &f)?;
        }
        apps.entry((t.node, t.kind == "table"))
            .or_insert_with(|| (t.clone(), vec![]))
            .1
            .push(text);
        Ok(())
    }

    pub fn apply_filters(&mut self, apps: Applications) {
        let ast = &self.plan.ast;
        for ((i, _), (site, args)) in apps {
            self.injected += 1;
            if let Some(t) = self.trace.as_deref_mut() {
                t.place(&site);
            }
            let s = ast.span(i);
            if site.enumerated_key.is_some() {
                for f in args {
                    self.insert(s.start, "INTERSECT(".into());
                    self.insert(s.end, format!(", {f})"));
                }
                continue;
            }
            let text = args.join(", ");
            match site.kind.as_str() {
                "enumeratedTable" => {
                    let table = ast.text(ast.args(i)[0]);
                    self.insert(s.start, format!("CALCULATETABLE({table}, "));
                    self.insert(s.end, format!(", {text})"));
                }
                "SUMMARIZECOLUMNS" | "CALCULATETABLE" | "ADDMISSINGITEMS"
                    if ast.kind(i) == CallExpression =>
                {
                    if site.kind == "SUMMARIZECOLUMNS"
                        && let Some(a) = ast.args(i).into_iter().find(|&a| ast.is_label(a))
                    {
                        self.insert(ast.span(a).start, format!("{text}, "));
                    } else {
                        let close = ast.delimiters(i).map_or(s.end - 1, |(_, c)| c.start);
                        self.insert(close, format!(", {text}"));
                    }
                }
                kind => {
                    self.insert(
                        s.start,
                        if matches!(kind, "scalar" | "ranking") {
                            "CALCULATE("
                        } else {
                            "CALCULATETABLE("
                        }
                        .into(),
                    );
                    self.insert(s.end, format!(", {text})"));
                }
            }
        }
    }

    pub fn intersect_cluster(&mut self, call: Id, fields: &[Value]) -> Result<(), Refusal> {
        let ast = &self.plan.ast;
        let args = ast.args(call);
        let skip = if ast.function(call) == "ADDMISSINGITEMS" {
            args.iter()
                .take_while(|&&a| ast.is_grouping_column(a))
                .count()
                + 1
        } else {
            0
        };
        for (idx, arg) in args
            .into_iter()
            .enumerate()
            .take_while(|&(_, a)| !ast.is_label(a))
            .skip(skip)
        {
            let u = ast.unwrap(arg);
            if ast.is_grouping_column(u)
                || self.removed.get(&call).is_some_and(|x| x.contains(&idx))
            {
                continue;
            }
            let target = self.plan.cluster_target(arg);
            let e = ast.unwrap(target);
            if matches!(
                ast.function(e),
                "KEEPFILTERS"
                    | "ROLLUPADDISSUBTOTAL"
                    | "ROLLUP"
                    | "ROLLUPGROUP"
                    | "ROLLUPISSUBTOTAL"
            ) {
                continue;
            }
            let s = ast.span(target);
            if !self.plan.cluster_tables(target).iter().any(|t| {
                fields
                    .iter()
                    .any(|f| key(f["table"].as_str().unwrap_or_default()) == key(t))
            }) || !self.intersected.insert(s.start)
            {
                continue;
            }
            if self.plan.nested_override(call) {
                return Err(
                    Refusal::new("Cannot safely change nested overriding filter.").at(target),
                );
            }
            self.insert(s.start, "KEEPFILTERS(".into());
            self.insert(s.end, ")".into());
        }
        Ok(())
    }

    pub fn pair(&mut self, pairs: &[HighlightPair<'_>]) -> Result<(), Refusal> {
        let ast = &self.plan.ast;
        let mut sites = indexmap::IndexSet::new();
        for p in pairs {
            for (&site, value) in &p.steps {
                let close = ast
                    .delimiters(site)
                    .map_or(ast.span(site).end - 1, |(_, c)| c.start);
                let calc = match value {
                    PairValue::Calculate(expression, filters) => {
                        let args = filters
                            .iter()
                            .map(|f| f.apply(&self.hoist(f, true)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let expr = self.render(Some(ast.without_ignore(*expression)))?;
                        let calc = format!("CALCULATE({expr}, {args})");
                        if ast.function(site) == "SUMMARIZECOLUMNS" {
                            format!("IGNORE({calc})")
                        } else {
                            calc
                        }
                    }
                    PairValue::Forward => quote_bracketed_name(&p.name),
                    PairValue::Blank => "BLANK()".into(),
                };
                self.insert(
                    close,
                    format!(", {}, {calc}", quote_string_literal(&p.name)),
                );
                sites.insert(site);
            }
            let mut added = json!({"name":p.name, "role":"highlight",
                "baseline":{"name":p.baseline.name,"ordinal":p.baseline.ordinal}});
            if !p.targets.is_empty() {
                added["targetIds"] = json!(p.targets);
            }
            if let Some(after) = p.after {
                added["ordinal"] = (after + self.added_output_columns.len()).into();
            }
            self.added_output_columns.push(added);
        }
        self.injected += sites.len();
        if let Some(t) = self.trace.as_deref_mut() {
            for site in sites {
                t.add(
                    "highlight.projection",
                    "projection",
                    site,
                    "Add the selected highlight pairs at this projection.",
                );
            }
        }
        Ok(())
    }

    pub fn define(&mut self) {
        let ast = &self.plan.ast;
        let section = ast.child(ast.root(), DefineSection);
        if self.hoisted.is_empty() {
            if let Some(d) = section
                && ast
                    .children(d)
                    .iter()
                    .all(|&n| self.declarations.contains(&ast.span(n).start))
            {
                let start = ast.span(d).start;
                self.edits.push((start, start + 6, String::new()));
            }
            return;
        }
        let defs: String = self
            .hoisted
            .iter()
            .map(|(expr, n)| format!("VAR {n} = {expr}\n"))
            .collect();
        if let Some(d) = section {
            self.insert(ast.span(d).start + 6, format!("\n{defs}"));
        } else {
            self.insert(
                ast.span(self.plan.evaluate.unwrap()).start,
                format!("DEFINE\n{defs}"),
            );
        }
    }
}
