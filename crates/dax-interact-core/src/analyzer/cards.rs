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

    // Only needed for earlier VARs of unknown type, never for the scalar
    // program inside a card. An arbitrary argument may take a table (e.g.
    // SAMEPERIODLASTYEAR), so require a scalar position at every use.
    pub(super) fn ambiguous_card_value(&self, expr: Id) -> bool {
        let ast = &self.ast;
        let value = self.resolve_input(expr);
        ast.kind(value) == TableConstructorExpression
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
                    name => !scalar_function(name),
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
        for &operand in args {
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
