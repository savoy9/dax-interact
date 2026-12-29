use super::*;

impl Plan {
    // Unknown initializer functions may return tables. A direct card value
    // or scalar operator establishes the role; an arbitrary argument cannot.
    pub(super) fn scalar_card_uses(&self, var: Variable) -> bool {
        let ast = &self.ast;
        let mut pending = self.visible_uses(var);
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            let expr = self.consumer_expression(id);
            match self.parent_kind(expr) {
                Some(BinaryExpression | PrefixUnaryExpression) => continue,
                Some(VariableDeclaration | QueryVariableDefinition) => {
                    let declaration = ast.parent(expr).unwrap();
                    if seen.insert(declaration) {
                        pending.extend_from_slice(ast.var_uses(declaration));
                    }
                }
                Some(Argument) => {
                    let Some(call) = parameters::argument_call(ast, expr) else {
                        return false;
                    };
                    if ast.function(call) == "IGNORE" {
                        pending.push(call);
                    } else if !matches!(ast.function(call), "ROW" | "SUMMARIZECOLUMNS")
                        || !ast.projections(call).iter().any(|p| p.expression == expr)
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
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
