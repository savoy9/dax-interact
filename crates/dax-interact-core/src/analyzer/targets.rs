use super::*;

pub(crate) struct TargetFilter {
    pub filter: Filter,
    pub context: String,
    consumers: indexmap::IndexSet<Id>,
}

// Compare exact decimal coefficients and powers of ten, without expanding
// exponents or rounding distinct integer selectors through f64.
fn decimal_key(text: &str) -> Option<(bool, String, i64)> {
    let negative = text.starts_with('-');
    let text = text.strip_prefix(['+', '-']).unwrap_or(text).trim_start();
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let power = exponent.parse::<i64>().ok()?;
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some((false, String::new(), 0));
    }
    let significant = digits.trim_end_matches('0');
    let shift = (digits.len() - significant.len()) as i64 - fraction.len() as i64;
    Some((negative, significant.to_owned(), power.checked_add(shift)?))
}

impl Plan {
    pub(super) fn resolve_targets(&mut self, targets: &serde_json::Map<String, Value>) {
        let Some(root) = self.evaluate.and_then(|e| self.ast.expr(e)) else {
            return;
        };
        if self.packet_sites.is_empty()
            && !matches!(
                self.ast.function(self.resolve_input(root)),
                "UNION" | "CROSSJOIN"
            )
        {
            self.packet_sites
                .insert(root, self.sites.iter().map(|s| s.node).collect());
        }
        for (id, selectors) in targets {
            for selector in list(selectors) {
                match self.match_selector(root, selector) {
                    Ok(consumers) if !consumers.is_empty() => {
                        for consumer in consumers {
                            if let Some(previous) = self.target_owners.get(&consumer) {
                                if previous != id {
                                    self.diagnostic(AMBIGUOUS,
                                        &format!("Targets '{previous}' and '{id}' own the same table expression."),
                                        "Assign each expression to just one target. Narrow the selectors with another discriminator.",
                                        consumer, "error");
                                }
                            } else {
                                self.target_owners.insert(consumer, id.clone());
                            }
                        }
                    }
                    Ok(_) => self.diagnostic(
                        AMBIGUOUS,
                        &format!("Target '{id}' has no matching authored table for {selector}."),
                        "Select literal output columns or a named table VAR used as a table input.",
                        root,
                        "error",
                    ),
                    Err((node, message)) => self.diagnostic(
                        AMBIGUOUS,
                        &format!("Target '{id}': {message}"),
                        "Use unique names and literal discriminator values.",
                        node,
                        "error",
                    ),
                }
            }
        }
        if self
            .target_owners
            .keys()
            .any(|id| !self.packet_sites.contains_key(id))
        {
            self.index_nested_targets();
        }
    }

    pub(crate) fn has_nested_target(&self, id: &str) -> bool {
        self.target_owners
            .iter()
            .any(|(node, owner)| owner == id && !self.packet_sites.contains_key(node))
    }

    fn projected_join(&self, consumer: Id) -> Option<(Id, Vec<Id>)> {
        let mut call = self.resolve_input(consumer);
        let mut scalars = vec![];
        while matches!(self.ast.function(call), "SELECTCOLUMNS" | "TOPN")
            && let Some(input) = self.projection_input(call)
        {
            scalars.extend(self.ast.args(call).into_iter().filter(|&arg| arg != input));
            call = self.resolve_input(input);
            if self.ast.function(call) == "CROSSJOIN" {
                return Some((call, scalars));
            }
        }
        None
    }

    // Keep packet_sites ordered by final projections. Only filters can split
    // a projection into its named cards, and every sibling remains a consumer.
    fn index_nested_targets(&mut self) {
        let mut sites = self.packet_sites.clone();
        for branch in self.packet_sites.keys().copied().collect::<Vec<_>>() {
            let Some((join, scalars)) = self.projected_join(branch) else {
                continue;
            };
            let cards = self.ast.args(join);
            if !cards.iter().any(|id| self.target_owners.contains_key(id)) {
                continue;
            }
            if let Some(owner) = self.target_owners.get(&branch) {
                if let Some(other) = cards
                    .iter()
                    .filter_map(|id| self.target_owners.get(id))
                    .find(|id| *id != owner)
                {
                    self.diagnostic(
                        AMBIGUOUS,
                        &format!("Targets '{owner}' and '{other}' own the same table expression."),
                        "Select the whole projection or its individual cards, not both.",
                        branch,
                        "error",
                    );
                }
                continue;
            }
            // A TOPN count or MAXX may consume the same join via another VAR
            // reference. Exclude only the table-input path, not the join node.
            let outside = self.consumer_nodes(scalars);
            for side in cards {
                let nodes = self.consumer_sites(side);
                sites[&branch].retain(|node| !nodes.contains(node) || outside.contains(node));
                sites.insert(side, nodes);
            }
        }
        self.nested_filter_sites = Some(sites);
    }

    fn filter_consumers(&self) -> &IndexMap<Id, Vec<Id>> {
        self.nested_filter_sites
            .as_ref()
            .unwrap_or(&self.packet_sites)
    }

    fn match_selector(&self, root: Id, selector: &Value) -> Result<Vec<Id>, (Id, String)> {
        let mut matches = vec![];
        if let Some(name) = selector["tableVar"].as_str() {
            let mut seen = HashSet::new();
            let mut vars = self
                .live_nodes(vec![root])
                .filter(|&id| self.ast.kind(id) == IdentifierName && eq(self.ast.name(id), name))
                .filter_map(|id| self.resolve_variable(id, true))
                .filter(|v| seen.insert(v.declaration) && self.is_table(v.expression));
            let Some(var) = vars.next() else {
                return Ok(matches);
            };
            if vars.next().is_some() {
                return Err((
                    var.declaration,
                    format!("Expected a unique table VAR '{name}'."),
                ));
            }
            if self.uses_table_input(root, var.declaration) {
                return Ok(self.packet_sites.keys().copied().collect());
            }
            for &consumer in self.packet_sites.keys() {
                if self.uses_table_input(consumer, var.declaration) {
                    matches.push(consumer);
                } else if let Some((join, _)) = self.projected_join(consumer) {
                    matches.extend(
                        self.ast
                            .args(join)
                            .into_iter()
                            .filter(|&side| self.uses_table_input(side, var.declaration)),
                    );
                }
            }
            return Ok(matches);
        }
        let columns = selector["discriminators"].as_object().unwrap();
        for &consumer in self.packet_sites.keys() {
            let mut matched = true;
            for (name, expected) in columns {
                if !self
                    .discriminator(consumer, name)?
                    .is_some_and(|expr| self.matches_literal(expr, expected))
                {
                    matched = false;
                    break;
                }
            }
            if matched {
                matches.push(consumer);
            }
        }
        Ok(matches)
    }

    fn discriminator<'a>(
        &'a self,
        mut input: Id,
        mut name: &'a str,
    ) -> Result<Option<Id>, (Id, String)> {
        let ast = &self.ast;
        loop {
            input = self.resolve_input(input);
            let kind = ast.function(input);
            if kind == "CROSSJOIN" {
                let mut origin = None;
                for side in ast.args(input) {
                    if let Some(expr) = self.discriminator(side, name)?
                        && origin.replace(expr).is_some()
                    {
                        return Err((input, format!("Ambiguous discriminator '{name}'.")));
                    }
                }
                return Ok(origin);
            }
            if matches!(
                kind,
                "SELECTCOLUMNS" | "ADDCOLUMNS" | "ROW" | "SUMMARIZECOLUMNS" | "SUMMARIZE"
            ) {
                let mut found = ast
                    .projections(input)
                    .into_iter()
                    .filter(|p| eq(&p.alias, name));
                if let Some(p) = found.next() {
                    if found.next().is_some() {
                        return Err((input, format!("Ambiguous discriminator '{name}'.")));
                    }
                    let expr = ast.unwrap(p.expression);
                    if !matches!(kind, "SELECTCOLUMNS" | "ADDCOLUMNS")
                        || ast.kind(expr) != BracketedName
                    {
                        return Ok(Some(expr));
                    }
                    name = ast.name(expr);
                } else if kind != "ADDCOLUMNS" {
                    return Ok(None);
                }
            }
            let Some(source) = self.projection_input(input) else {
                return Ok(None);
            };
            input = source;
        }
    }

    // Only the table argument supplies rows. A reference inside a scalar
    // (e.g. a header's COUNTROWS) shares work but does not own that header.
    fn uses_table_input(&self, mut input: Id, declaration: Id) -> bool {
        loop {
            input = self.ast.unwrap(input);
            if let Some(v) = self.resolve_variable(input, true) {
                if v.declaration == declaration {
                    return true;
                }
                input = v.expression;
            } else if self.ast.kind(input) == VariableExpression
                && let Some(ret) = self.ast.expr(input)
            {
                input = ret;
            } else if matches!(
                self.ast.function(input),
                "GENERATE" | "GENERATEALL" | "NATURALINNERJOIN" | "NATURALLEFTOUTERJOIN"
            ) {
                return self
                    .ast
                    .args(input)
                    .into_iter()
                    .any(|side| self.uses_table_input(side, declaration));
            } else {
                let Some(next) = self.projection_input(input) else {
                    return false;
                };
                input = next;
            }
        }
    }

    fn matches_literal(&self, expr: Id, expected: &Value) -> bool {
        let ast = &self.ast;
        let expr = ast.unwrap(expr);
        if let Some(text) = expected.as_str() {
            return ast.is_label(expr) && ast.name(expr) == text;
        }
        if expected.is_boolean() || expected.is_null() {
            let token = match expected.as_bool() {
                Some(true) => "TRUE",
                Some(false) => "FALSE",
                None => "BLANK",
            };
            return ast.function(expr) == token && ast.argument_slot_count(expr) == 0
                || expected.is_boolean() && ast.text(expr).eq_ignore_ascii_case(token);
        }
        self.packet_constant(expr)
            && literal(expected, None).is_ok_and(|number| {
                decimal_key(&number).is_some_and(|key| decimal_key(ast.text(expr)) == Some(key))
            })
    }

    pub(crate) fn target_filters(&self, request: &Value) -> Result<Vec<TargetFilter>, Refusal> {
        let Some(targets) = request["targets"].as_object() else {
            return Ok(vec![]);
        };
        let mut scoped = IndexMap::<String, TargetFilter>::new();
        for (id, effect) in targets {
            if !self.target_owners.values().any(|owner| owner == id) {
                return Err(Refusal::new(format!("Unknown interaction target '{id}'."))
                    .hint("Declare the target in query configuration before preparation."));
            }
            let compile = |kind: &str| {
                if list(&effect[kind]).iter().any(|p| {
                    p.get("mode").is_some_and(|mode| mode != "keepFilters")
                        || !p["parameter"].is_null()
                }) {
                    return Err(Refusal::new(format!(
                        "Target '{id}' requires additive, unbound {kind}."
                    ))
                    .hint("Use global filters for replacement modes and parameter bindings."));
                }
                compile_all(&self.model, &effect[kind]).map_err(|mut e| {
                    e.message = format!("Target '{id}' {kind}: {}", e.message);
                    e
                })
            };
            let highlights = compile("highlights")?;
            if !highlights.is_empty() && self.has_nested_target(id) {
                return Err(Refusal::new(format!(
                    "Target '{id}' highlights require a top-level projection."
                ))
                .hint("Clear the highlight or use a separate query for this card."));
            }
            if !highlights.is_empty() {
                return Err(Refusal::new(format!(
                    "Target '{id}' requires a target-aware highlight strategy."
                ))
                .hint("Remove the highlight or use a separate query for this target."));
            }
            for filter in compile("filters")? {
                let entry = match scoped.entry(filter.context_key(&self.model)?) {
                    indexmap::map::Entry::Vacant(slot) => {
                        let context = slot.key().clone();
                        slot.insert(TargetFilter {
                            filter,
                            context,
                            consumers: indexmap::IndexSet::new(),
                        })
                    }
                    indexmap::map::Entry::Occupied(slot) => {
                        let entry = slot.into_mut();
                        if filter.placement_order() < entry.filter.placement_order() {
                            entry.filter = filter;
                        }
                        entry
                    }
                };
                for (&consumer, owner) in &self.target_owners {
                    if owner == id && self.filter_consumers().contains_key(&consumer) {
                        entry.consumers.insert(consumer);
                    }
                }
            }
        }
        scoped.sort_unstable_by(|a, _, b, _| a.encode_utf16().cmp(b.encode_utf16()));
        Ok(scoped.into_values().collect())
    }

    pub(crate) fn target_includes(&self, scope: &TargetFilter, node: Id) -> bool {
        scope
            .consumers
            .iter()
            .any(|id| self.filter_consumers()[id].contains(&node))
    }

    pub(crate) fn restrict_sites(
        &self,
        scope: &TargetFilter,
        sites: &mut Vec<&Site>,
    ) -> Result<(), Refusal> {
        sites.retain(|s| self.target_includes(scope, s.node));
        let mut covered = HashSet::new();
        for (consumer, nodes) in self.filter_consumers() {
            if let Some(site) = sites.iter().find(|s| nodes.contains(&s.node)) {
                if !scope.consumers.contains(consumer) {
                    return Err(self.shared_target_conflict(site.node));
                }
                covered.insert(&self.target_owners[consumer]);
            } else if !nodes.is_empty() && scope.consumers.contains(consumer) {
                return Err(self.missing_target_site(*consumer));
            }
        }
        for consumer in &scope.consumers {
            if !covered.contains(&self.target_owners[consumer]) {
                return Err(self.missing_target_site(*consumer));
            }
            if let Some(input) = self.missing_measure_site(*consumer, sites) {
                let target = &self.target_owners[consumer];
                let name = self.ast.name(input);
                return Err(Refusal::new(format!(
                    "Target '{target}' uses a measure that reads VAR {name} without a filter site."
                ))
                .code(AMBIGUOUS)
                .at(input)
                .hint(
                    "Expose the VAR as a table input or move the calculation into the measure.",
                ));
            }
            self.check_card_membership(*consumer, scope)?;
        }
        Ok(())
    }

    fn check_card_membership(&self, consumer: Id, scope: &TargetFilter) -> Result<(), Refusal> {
        let ast = &self.ast;
        let Some(join) = ast
            .ancestors(consumer)
            .into_iter()
            .find(|&node| ast.kind(node) == CallExpression)
        else {
            return Ok(());
        };
        if ast.function(join) != "CROSSJOIN" || self.preserves_card_row(consumer) {
            return Ok(());
        }
        let all_selected = ast
            .args(join)
            .iter()
            .all(|side| scope.consumers.contains(side));
        if all_selected
            && !self.filter_consumers().iter().any(|(&branch, sites)| {
                !sites.is_empty()
                    && !scope.consumers.contains(&branch)
                    && self
                        .projected_join(branch)
                        .is_some_and(|(source, _)| source == join)
            })
        {
            return Ok(());
        }
        let target = &self.target_owners[&consumer];
        Err(Refusal::new(format!("Target '{target}' can suppress unselected CROSSJOIN outputs when its table returns no row."))
            .code(AMBIGUOUS).at(self.resolve_input(consumer))
            .hint("Use ROW, wrap every ungrouped summary expression in IGNORE, or filter the whole projection."))
    }

    fn preserves_card_row(&self, consumer: Id) -> bool {
        let ast = &self.ast;
        let Some(projection) = self.card_projection(consumer) else {
            // An explicit placement hint can admit a variable-size table.
            return false;
        };
        if ast.function(projection) == "ROW" {
            return true;
        }
        let columns = ast.projections(projection);
        columns
            .iter()
            .all(|p| ast.function(ast.unwrap(p.expression)) == "IGNORE")
            || columns.iter().any(|p| {
                self.packet_constant(p.expression)
                    && ast.function(ast.unwrap(p.expression)) != "BLANK"
            })
    }

    fn missing_target_site(&self, consumer: Id) -> Refusal {
        let id = &self.target_owners[&consumer];
        Refusal::new(format!("No safe evaluation site for target '{id}'."))
            .code(AMBIGUOUS)
            .at(consumer)
            .hint("Select an expression that evaluates the requested filter.")
    }

    fn shared_target_conflict(&self, site: Id) -> Refusal {
        let evaluation = self
            .variables
            .values()
            .find(|v| self.ast.span(v.expression).contains(self.ast.span(site)))
            .map_or_else(
                || self.ast.function(site).to_owned(),
                |v| format!("VAR {}", self.ast.name(v.declaration)),
            );
        let consumers = self
            .filter_consumers()
            .iter()
            .filter(|(_, nodes)| nodes.contains(&site))
            .map(|(consumer, _)| {
                let span = self.ast.source_span(self.ast.span(*consumer));
                let id = self
                    .target_owners
                    .get(consumer)
                    .map_or("global only", String::as_str);
                format!("{id} at {}:{}", span["line"], span["col"])
            })
            .collect::<Vec<_>>()
            .join(", ");
        Refusal::new(format!("{evaluation} is shared by consumers with conflicting filters: {consumers}."))
            .code(AMBIGUOUS).at(site)
            .hint("Give these consumers the same filters or author separate table VARs for independent evaluations.")
    }
}
