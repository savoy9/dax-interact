use super::*;

impl Plan {
    pub(super) fn card_column_argument(&self, node: Id) -> bool {
        let ast = &self.ast;
        parameters::requires_table_or_column(ast, node)
            || parameters::argument_call(ast, node).is_some_and(|call| {
                let args = ast.args(call);
                ast.function(call) == "LOOKUPVALUE"
                    && args
                        .iter()
                        .position(|&arg| arg == node)
                        .is_some_and(|i| i == 0 || i % 2 == 1 && i + 1 < args.len())
            })
    }

    // Follow scalar data flow, not the spelling of the arithmetic or formatting
    // functions. A table or column input can instead produce a table (DATESYTD,
    // for example), so it needs independent evidence from the consumer.
    fn scalar_card_inputs(&self, expr: Id) -> bool {
        let ast = &self.ast;
        let mut pending = vec![expr];
        let mut seen = HashSet::new();
        while let Some(input) = pending.pop() {
            let value = self.resolve_input(input);
            if !seen.insert(value) {
                continue;
            }
            match ast.kind(value) {
                LiteralExpression
                | BinaryExpression
                | PrefixUnaryExpression
                | MembershipExpression
                | BracketedName => {}
                QualifiedName
                    if self
                        .qualified(value)
                        .is_some_and(|(t, m)| self.is_measure_in_table(t, m)) => {}
                CallExpression if scalar_function(ast.function(value)) => {}
                CallExpression if !table_function(ast.function(value)) => {
                    pending.extend(ast.args(value));
                }
                _ => return false,
            }
        }
        true
    }

    pub(super) fn ambiguous_card_value(&self, expr: Id) -> bool {
        let ast = &self.ast;
        let value = self.resolve_input(expr);
        let scalar_inputs = self.scalar_card_inputs(value);
        ast.kind(value) == TableConstructorExpression
            || matches!(
                ast.function(value),
                "SAMPLE" | "TOPNSKIP" | "WINDOW" | "INDEX" | "OFFSET"
            )
            || self.has_bound_use(expr, |usage| {
                if self.card_column_argument(usage) || parameters::is_filter_argument(ast, usage) {
                    return true;
                }
                let Some(call) = parameters::argument_call(ast, usage) else {
                    return !matches!(
                        self.parent_kind(usage),
                        Some(BinaryExpression | PrefixUnaryExpression | MembershipExpression)
                    );
                };
                match ast.function(call) {
                    "ROW" | "SUMMARIZECOLUMNS" => {
                        !ast.projections(call).iter().any(|p| p.expression == usage)
                    }
                    "IGNORE" | "FORMAT" => false,
                    name if iterator_aggregate(name) => ast.args(call).first() == Some(&usage),
                    name => !scalar_inputs && !scalar_function(name),
                }
            })
    }

    pub(super) fn card_projection(&self, operand: Id) -> Option<Id> {
        let ast = &self.ast;
        let node = self.resolve_input(operand);
        let projection = match ast.function(node) {
            "ROW" | "SUMMARIZECOLUMNS" => node,
            "CALCULATETABLE" => {
                let row = self.resolve_input(*ast.args(node).first()?);
                if ast.function(row) != "ROW" {
                    return None;
                }
                row
            }
            _ => return None,
        };
        let args = ast.args(projection);
        let first = args.iter().position(|&a| ast.is_label(a))?;
        if ast.function(projection) == "ROW" && first != 0
            || args[..first].iter().any(|&arg| {
                let arg = ast.unwrap(arg);
                ast.is_grouping_column(arg) || ast.function(arg).starts_with("ROLLUP")
            })
            || self.omitted(projection)
            || first + 2 * ast.projections(projection).len() != args.len()
        {
            return None;
        }
        Some(projection)
    }

    pub(super) fn visit_cards(&mut self, args: &[Id]) {
        // A sibling may also use this materialization. Settle explicit
        // placement before a consumer can visit its definition implicitly.
        let mut placements = IndexMap::new();
        if self.has_hints {
            for &operand in args {
                let mut hint = "";
                let mut conflict = false;
                let mut resolve = |input, hint: &mut &'static str| {
                    self.follow_input(input, |node| {
                        let placement = self.hint(node);
                        if !placement.is_empty() {
                            conflict |= !hint.is_empty() && *hint != placement;
                            *hint = placement;
                        }
                    })
                };
                let source = resolve(operand, &mut hint);
                if hint.is_empty() {
                    continue;
                }
                let mut target = source;
                while hint == "target"
                    && self.ast.function(target) == "TOPN"
                    && let Some(&input) = self.ast.args(target).get(1)
                {
                    target = resolve(input, &mut hint);
                }
                if conflict {
                    self.invalid_card_placement(operand);
                    return;
                }
                for node in [source, target] {
                    if let Some(previous) = self.state.card_placements.insert(node, hint)
                        && previous != hint
                    {
                        self.invalid_card_placement(operand);
                        return;
                    }
                }
                placements.insert(source, (operand, hint, target));
            }
            for &(operand, hint, target) in placements.values() {
                self.visit(operand, false, hint, false);
                if hint == "target" && !self.sites.iter().any(|s| s.node == target && s.forced) {
                    self.invalid_card_placement(operand);
                    return;
                }
            }
        }
        for &operand in args {
            if !placements.is_empty() && placements.contains_key(&self.resolve_input(operand)) {
                continue;
            }
            let Some(projection) = self.card_projection(operand) else {
                self.state.ambiguous = true;
                self.diagnostic(
                    "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                    "Cannot identify the card evaluation for this CROSSJOIN operand.",
                    "Expose a ROW or ungrouped SUMMARIZECOLUMNS, or bind a filterSlot at the source evaluation.",
                    operand,
                    "warning",
                );
                return;
            };
            self.visit(operand, false, "", false);
            self.mark_card_evaluation(operand, projection);
        }
    }

    fn invalid_card_placement(&mut self, operand: Id) {
        // Another forced site must not override a missing explicit target.
        self.diagnostic(
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
            "Cannot honor the explicit placement for this CROSSJOIN operand.",
            "Use one consistent hint at the source evaluation or bind a filterSlot.",
            operand,
            "error",
        );
    }

    // Sibling filters are evaluated before the incoming selection takes effect.
    pub(super) fn check_card_filters(&mut self, call: Id, filters: &[Id]) {
        if filters.is_empty() || self.card_projection(call).is_none() {
            return;
        }
        for &filter in filters {
            let name = self.ast.function(self.ast.unwrap(filter));
            if filter_modifier(name) && name != "KEEPFILTERS" {
                continue;
            }
            if self.reads(filter)
                || self.evaluates(filter)
                || self.nodes(filter).any(|n| {
                    self.ast.kind(n) == CallExpression
                        && !table_function(self.ast.function(n))
                        && !self.scalar_card_inputs(n)
                })
            {
                self.state.ambiguous = true;
                self.diagnostic(
                    "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                    "A card filter reads context before the incoming selection is applied.",
                    "Use a static period or bind a filterSlot where the filter is evaluated.",
                    filter,
                    "warning",
                );
                return;
            }
        }
    }

    pub(super) fn mark_card_evaluation(&mut self, operand: Id, projection: Id) {
        // A card has no grouping columns to supply lineage. Without a
        // schema, even a qualified member may be a measure.
        let source = self.resolve_input(operand);
        if self.model.schema.is_null()
            || self
                .ast
                .projections(projection)
                .iter()
                .any(|p| self.reads(p.expression))
        {
            for site in &mut self.sites {
                if site.node == projection || site.node == source {
                    site.evaluates = true;
                }
            }
        }
    }

    pub(super) fn filtered_row_input(&self, row: Id) -> Option<Span> {
        let ast = &self.ast;
        if ast.function(row) != "ROW" {
            return None;
        }
        let call = ast
            .ancestors(row)
            .into_iter()
            .find(|&id| ast.kind(id) == CallExpression)?;
        if ast.function(call) != "CALCULATETABLE" {
            return None;
        }
        let args = ast.args(call);
        let (&input, filters) = args.split_first()?;
        // Leave modifier-only calculations to the reset placement rules.
        (self.resolve_input(input) == row
            && filters.iter().any(|&filter| {
                let name = ast.function(ast.unwrap(filter));
                !filter_modifier(name) || name == "KEEPFILTERS"
            }))
        .then(|| ast.span(input))
    }
}
