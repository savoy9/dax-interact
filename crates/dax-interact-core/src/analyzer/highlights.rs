use super::*;

pub(crate) struct HighlightEffect<'a> {
    pub target: Option<&'a str>,
    pub filters: Vec<Filter>,
    outputs: Vec<usize>,
}

pub(crate) struct HighlightPair<'a> {
    pub baseline: &'a HighlightOutput,
    pub name: String,
    pub targets: Vec<&'a str>,
    pub steps: IndexMap<Id, PairValue<'a>>,
    pub after: Option<usize>,
}

pub(crate) enum PairValue<'a> {
    Calculate(Id, &'a [Filter]),
    Forward,
    Blank,
}

pub(super) struct BranchOutput {
    consumer: Id,
    projection: Id,
    rank: Option<Id>,
    padding: bool,
    recalculable: bool,
    counted: Option<Id>,
    source: Option<(Id, Id)>,
    forwards: Vec<Id>,
    // CROSSJOIN appends a pair to its operand, not the end of the whole result.
    after: Option<usize>,
    separate: bool,
}

impl Plan {
    pub(super) fn can_pair_highlight(&self) -> bool {
        self.highlight_outputs
            .iter()
            .enumerate()
            .any(|(index, output)| {
                if output.branches.is_empty() {
                    return output.pair.is_some();
                }
                if !output.supported || !output.branches.iter().any(|b| b.source.is_some()) {
                    return false;
                }
                let targets = output
                    .branches
                    .iter()
                    .filter(|b| b.source.is_some())
                    .filter_map(|b| self.target_owners.get(&b.consumer))
                    .filter(|id| !self.has_nested_target(id))
                    .map(|id| Some(id.as_str()));
                std::iter::once(None).chain(targets).any(|target| {
                    self.highlight_pairs(&[HighlightEffect {
                        target,
                        filters: vec![],
                        outputs: vec![index],
                    }])
                    .is_some()
                })
            })
    }

    fn participates(&self, consumer: Id, target: Option<&str>) -> bool {
        target.is_none() || target == self.target_owners.get(&consumer).map(String::as_str)
    }

    fn card_highlights(&self) -> Vec<Vec<BranchOutput>> {
        let mut columns = vec![];
        for (&consumer, sites) in &self.packet_sites {
            let Some(projection) = self.card_projection(consumer) else {
                return vec![];
            };
            let mut ignored = false;
            let mut check_hint = |node| ignored |= self.hint(node) == "ignore";
            let operand = self.follow_input(consumer, &mut check_hint);
            if projection != operand {
                self.follow_input(self.ast.args(operand)[0], check_hint);
            }
            // An inline ROW inherits its wrapper's site. A materialized ROW
            // outside the wrapper has to own a legal site of its own.
            let eligible = !ignored
                && (sites.contains(&projection)
                    || sites.contains(&operand)
                        && self.ast.span(operand).contains(self.ast.span(projection)));
            let outputs = self.ast.projections(projection);
            let after = columns.len() + outputs.len();
            for output in outputs {
                let expr = output.expression;
                let direct = eligible && !self.model.schema.is_null() && self.packet_measure(expr);
                columns.push(vec![BranchOutput {
                    consumer,
                    projection,
                    rank: None,
                    padding: false,
                    recalculable: eligible,
                    counted: None,
                    source: direct.then_some((projection, expr)),
                    forwards: vec![],
                    after: Some(after),
                    separate: true,
                }]);
            }
        }
        columns
    }

    // The packet traversal owns the set of consumers and evaluations. Resolve
    // only direct projection aliases here: a count's dependency on a ranked
    // table does not make that table the source of the header's contribution.
    pub(super) fn highlight_branches(&mut self, width: usize) -> Vec<Vec<BranchOutput>> {
        if self.packet_sites.is_empty() || self.state.ambiguous {
            return vec![];
        }
        let Some(root) = self.evaluate.and_then(|e| self.ast.expr(e)) else {
            return vec![];
        };
        match self.ast.function(self.resolve_input(root)) {
            "CROSSJOIN" => return self.card_highlights(),
            "UNION" => {}
            _ => return vec![],
        }
        let mut columns: Vec<Vec<_>> = (0..width).map(|_| vec![]).collect();
        for consumer in self.packet_sites.keys().copied().collect::<Vec<_>>() {
            let projection = self.resolve_input(consumer);
            let calculations = self.branch_calculations(projection);
            let ast = &self.ast;
            let sites = &self.packet_sites[&consumer];
            let outputs = ast.projections(projection);
            if !matches!(ast.function(projection), "SELECTCOLUMNS" | "ROW")
                || outputs.len() != width
                || calculations.len() != width
            {
                return vec![];
            }
            let input = if ast.function(projection) == "SELECTCOLUMNS" {
                self.resolve_input(ast.args(projection)[0])
            } else {
                projection
            };
            let rows = self.packet_rows(input).ok();
            let rank = rows.filter(|&r| ast.function(r) == "TOPN");
            let mut source = input;
            let mut forwards = vec![];
            let mut seen = HashSet::new();
            while seen.insert(source) {
                match ast.function(source) {
                    "SELECTCOLUMNS" => forwards.push(source),
                    "TOPN" | "FILTER" | "CALCULATETABLE" => {}
                    // ADDMISSINGITEMS restores keys, not contributions suppressed
                    // by the summary. Never forward a pair across that boundary.
                    _ => break,
                }
                let Some(next) = self.projection_input(source) else {
                    break;
                };
                source = self.resolve_input(next);
            }
            let measures = ast.projections(source);
            // Only unignored expressions keep a group alive. If all are
            // ignored the summary retains every group, including blank ones.
            let ignored: HashSet<_> = measures
                .iter()
                .map(|m| m.expression)
                .filter(|&e| ast.function(ast.unwrap(e)) == "IGNORE")
                .collect();
            for ((column, output), (recalculable, evaluations)) in
                columns.iter_mut().zip(outputs).zip(calculations)
            {
                let value = ast.unwrap(output.expression);
                let expression = forwards.iter().try_fold(value, |alias, &call| {
                    self.direct_alias(&ast.projections(call), alias)
                        .map(|e| ast.unwrap(e))
                });
                let pair = expression
                    .and_then(|alias| {
                        if source == projection {
                            Some(alias)
                        } else {
                            self.direct_alias(&measures, alias)
                        }
                    })
                    .filter(|&e| {
                        recalculable
                            && !self.model.schema.is_null()
                            && sites.contains(&source)
                            && matches!(ast.function(source), "SUMMARIZECOLUMNS" | "ROW")
                            && self.packet_measure(e)
                    });
                column.push(BranchOutput {
                    consumer,
                    projection,
                    rank,
                    padding: self.packet_constant(value),
                    recalculable,
                    counted: self
                        .count_input(value)
                        .and_then(|id| self.packet_rows(id).ok()),
                    source: pair.map(|e| (source, e)),
                    forwards: forwards.clone(),
                    after: None,
                    separate: ast.function(input) == "ROW"
                        || ast.function(input) == "SUMMARIZECOLUMNS"
                            && (ignored.len() == measures.len()
                                || ignored.is_disjoint(&evaluations)),
                });
            }
        }
        columns
    }

    fn direct_alias(&self, projections: &[Projection], value: Id) -> Option<Id> {
        let ast = &self.ast;
        if ast.kind(value) != BracketedName {
            return None;
        }
        let mut matches = projections.iter().filter(|m| eq(&m.alias, ast.name(value)));
        let m = matches.next()?;
        (matches.next().is_none()
            && (!self.is_measure(&m.alias)
                || self
                    .qualified(ast.without_ignore(m.expression))
                    .is_some_and(|(_, name)| eq(name, &m.alias))))
        .then_some(m.expression)
    }

    // Follow the widened table, including lexical aliases, until each use
    // consumes named columns, counts rows, or reaches EVALUATE. The packet
    // itself can be bound to a VAR and reused in ORDER BY.
    fn can_widen(&self, site: Id) -> bool {
        let ast = &self.ast;
        let result = self.evaluate.and_then(|e| ast.expr(e));
        let mut pending = vec![site];
        let mut seen = HashSet::new();
        while let Some(node) = pending.pop() {
            let usage = self.consumer_expression(node);
            if !seen.insert(usage) || Some(usage) == result {
                continue;
            }
            if let Some(parent) = ast.parent(usage)
                && matches!(
                    ast.kind(parent),
                    VariableDeclaration | QueryVariableDefinition
                )
            {
                pending.extend(ast.all_var_uses(parent));
                continue;
            }
            let Some(call) = parameters::argument_call(ast, usage) else {
                return false;
            };
            match ast.function(call) {
                "CROSSJOIN" | "UNION" if self.packet_sites.contains_key(&usage) => {
                    pending.push(call)
                }
                name if (matches!(name, "COUNTROWS" | "SELECTCOLUMNS")
                    || iterator_aggregate(name))
                    && ast.args(call).first() == Some(&usage) => {}
                "TOPN" | "FILTER" | "CALCULATETABLE"
                    if self.projection_input(call) == Some(usage) =>
                {
                    pending.push(call);
                }
                _ => return false,
            }
        }
        true
    }

    pub(crate) fn highlight_effects<'a>(
        &self,
        request: &'a Value,
    ) -> Result<Vec<HighlightEffect<'a>>, Refusal> {
        let mut effects = vec![];
        let targets = request["targets"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, effect)| (Some(id.as_str()), effect));
        for (target, effect) in std::iter::once((None, request)).chain(targets) {
            let scoped = |mut err: Refusal| {
                if let Some(id) = target {
                    err.message = format!("Target '{id}' highlights: {}", err.message);
                }
                err
            };
            let filters = compile_all(&self.model, &effect["highlights"]).map_err(scoped)?;
            if filters.is_empty() {
                continue;
            }
            if let Some(id) = target
                && self.has_nested_target(id)
            {
                return Err(Refusal::new(format!(
                    "Target '{id}' highlights require a top-level projection."
                ))
                .hint("Clear the highlight or use a separate query for this card."));
            }
            if filters
                .iter()
                .any(|h| h.mode() != "keepFilters" || !h.predicate["parameter"].is_null())
            {
                return Err(scoped(Refusal::new(
                    "Highlights require intersecting predicates, not bindings.",
                )));
            }
            let outputs = self
                .select_highlights(&effect["highlightOutputs"])
                .map_err(scoped)?;
            for &index in &outputs {
                let output = &self.highlight_outputs[index];
                let mut selected = output
                    .branches
                    .iter()
                    .filter(|b| !b.padding && self.participates(b.consumer, target))
                    .peekable();
                if !output.branches.is_empty() && selected.peek().is_none() {
                    return Err(scoped(
                        Refusal::new(format!(
                            "No projected highlight value for '{}'.",
                            output.name
                        ))
                        .hint(
                            "Select a value projected by this target, not a UNION padding column.",
                        ),
                    ));
                }
                if let Some(branch) = selected.find(|b| !b.recalculable) {
                    return Err(scoped(
                        Refusal::new(format!(
                            "Highlight output '{}' is not recalculable on this branch.",
                            output.name
                        ))
                        .at(branch.projection)
                        .hint("Select a measure or calculation on this branch."),
                    ));
                }
            }
            effects.push(HighlightEffect {
                target,
                filters,
                outputs,
            });
        }
        if effects.len() > 1 && effects[0].target.is_none() {
            return Err(Refusal::new("Global and targeted highlights overlap.")
                .hint("Resolve highlights per target; keep shared filters at the query level."));
        }
        Ok(effects)
    }

    pub(crate) fn separate_highlights(
        &self,
        effects: &[HighlightEffect<'_>],
    ) -> Result<Vec<TargetFilter>, Refusal> {
        let mut scoped = IndexMap::new();
        for effect in effects {
            // A blank-suppressed operand empties the entire CROSSJOIN, even
            // when another operand has a nonzero selected contribution.
            for &consumer in self.packet_sites.keys() {
                if self.filter_only_packet || !self.participates(consumer, effect.target) {
                    continue;
                }
                let call = self.resolve_input(consumer);
                if self.packet_sites.len() > 1
                    && self.ast.function(call) == "SUMMARIZECOLUMNS"
                    && self
                        .ast
                        .projections(call)
                        .iter()
                        .any(|p| self.ast.without_ignore(p.expression) == p.expression)
                {
                    return Err(Refusal::new("A separate highlight could suppress the entire card row.")
                        .code(AMBIGUOUS).at(call)
                        .hint("Pair the selected measures or use a single-row operand that retains blank results."));
                }
            }
            for &index in &effect.outputs {
                let output = &self.highlight_outputs[index];
                if self.filter_only_packet && output.branches.is_empty() {
                    return Err(Refusal::new(
                        "Cannot establish highlight membership across these UNION projections.",
                    )
                    .code(AMBIGUOUS)
                    .hint("Expose the selected values through direct SELECTCOLUMNS projections."));
                }
                for b in &output.branches {
                    if b.padding || !self.participates(b.consumer, effect.target) {
                        continue;
                    }
                    if let Some(top) = b.rank {
                        return Err(Refusal::new(format!(
                            "A separate highlight would rerank the packet and could drop a baseline winner's contribution for '{}'.", output.name
                        )).code(AMBIGUOUS).at(top)
                            .hint("Use singleQuery with a schema and a direct measure projection, or remove the packet TOPN."));
                    }
                    if !b.separate {
                        return Err(Refusal::new(format!("A separate highlight could drop groups with nonblank contributions for '{}'.", output.name))
                            .code(AMBIGUOUS).at(b.projection)
                            .hint("Expose the selected measure directly in the grouped summary for pairing."));
                    }
                }
            }
            if let Some(target) = effect.target {
                for filter in &effect.filters {
                    self.scope_filter(&mut scoped, target, filter.clone())?;
                }
            }
        }
        Ok(Self::ordered_filters(scoped))
    }

    pub(crate) fn highlight_pairs<'a>(
        &'a self,
        effects: &'a [HighlightEffect<'a>],
    ) -> Option<Vec<HighlightPair<'a>>> {
        let mut selected = IndexMap::<usize, Vec<&HighlightEffect>>::new();
        for effect in effects {
            for &index in &effect.outputs {
                selected.entry(index).or_default().push(effect);
            }
        }
        let mut aliases = HashSet::new();
        let mut pairs = vec![];
        for (index, participants) in selected {
            let baseline = &self.highlight_outputs[index];
            let mut name = format!("__hl_{}", baseline.name);
            let mut steps = IndexMap::new();
            if baseline.branches.is_empty() {
                if participants.len() != 1 || !aliases.insert(key(&name)) {
                    return None;
                }
                steps.insert(
                    self.highlight_site?,
                    PairValue::Calculate(baseline.pair?, &participants[0].filters),
                );
            } else {
                // A forwarded alias must not shadow an authored measure, a
                // grouping key or an extension at either end of the projection.
                let base = name.clone();
                let mut suffix = 1;
                while self.is_measure(&name)
                    || self.locals.contains(&key(&name))
                    || self.nodes(self.ast.root()).any(|n| {
                        (self.ast.is_label(n) || self.ast.kind(n) == BracketedName)
                            && eq(self.ast.name(n), &name)
                    })
                    || !aliases.insert(key(&name))
                {
                    name = format!("{base}_{suffix}");
                    suffix += 1;
                }
                for branch in &baseline.branches {
                    let participant = participants
                        .iter()
                        .find(|e| self.participates(branch.consumer, e.target));
                    // Some packets reuse the same numeric slot for a header
                    // count and body amounts. Never treat that count as sales.
                    let is_header = |effect: &HighlightEffect| {
                        branch.counted.is_some_and(|counted| {
                            baseline.branches.iter().any(|other| {
                                other.source.is_some()
                                    && self.ast.args(other.projection).first().is_some_and(
                                        |&input| self.packet_rows(input) == Ok(counted),
                                    )
                                    && self.participates(other.consumer, effect.target)
                            })
                        })
                    };
                    let Some(effect) = participant.filter(|e| !branch.padding && !is_header(e))
                    else {
                        if let Some(PairValue::Calculate(..) | PairValue::Forward) =
                            steps.insert(branch.projection, PairValue::Blank)
                        {
                            return None;
                        }
                        continue;
                    };
                    let (site, expr) = branch.source?;
                    if let Some(previous) = steps.get(&site) {
                        let PairValue::Calculate(previous, filters) = previous else {
                            return None;
                        };
                        let contexts = |filters: &[Filter]| {
                            filters
                                .iter()
                                .map(|f| f.context_key(&self.model))
                                .collect::<Result<HashSet<_>, _>>()
                                .ok()
                        };
                        if *previous != expr || contexts(filters)? != contexts(&effect.filters)? {
                            return None;
                        }
                    }
                    steps.insert(site, PairValue::Calculate(expr, &effect.filters));
                    for &projection in branch.forwards.iter().chain([&branch.projection]) {
                        if site != projection
                            && let Some(PairValue::Calculate(..) | PairValue::Blank) =
                                steps.insert(projection, PairValue::Forward)
                        {
                            return None;
                        }
                    }
                }
                if !steps.keys().all(|&site| self.can_widen(site)) {
                    return None;
                }
            }
            pairs.push(HighlightPair {
                baseline,
                name,
                steps,
                after: baseline.branches.first().and_then(|b| b.after),
                targets: participants.iter().filter_map(|e| e.target).collect(),
            });
        }
        pairs.sort_by_key(|p| p.after);
        Some(pairs)
    }
}
