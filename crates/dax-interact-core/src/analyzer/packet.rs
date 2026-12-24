use super::*;

impl Plan {
    // Prove the dataflow, not just a matching slot name: one period feeds both
    // summaries; one ranked result feeds exactly the body and the header count.
    pub(super) fn packet_sites(&self, branches: &[Id]) -> Option<(Id, Id, Id)> {
        let ast = &self.ast;
        let &[header, body] = branches else {
            return None;
        };
        if self.has_hints || !self.parameters.is_empty() || self.variables.len() != 3 {
            return None;
        }
        let header_cols = self.packet_columns(header, "SELECTCOLUMNS", 1)?;
        let body_cols = self.packet_columns(body, "SELECTCOLUMNS", 1)?;
        let title = ast.args(header)[0];
        let title_cols = self.packet_columns(title, "SUMMARIZECOLUMNS", 1)?;
        let [text] = title_cols.as_slice() else {
            return None;
        };
        if ast.function(text.expression) != "IGNORE" || !self.packet_measure(text.expression) {
            return None;
        }

        let ranked = ast.args(body)[0];
        let window = self.resolve_variable(ranked, false)?;
        let top = ast.unwrap(window.expression);
        let rank = ast.args(top);
        let [limit, input, by, direction, tie @ ..] = rank.as_slice() else {
            return None;
        };
        if ast.kind(ranked) != IdentifierName
            || ast.function(top) != "TOPN"
            || self.omitted(top)
            || ast.text(*limit).parse::<u32>().ok()? == 0
            || ast.kind(*input) != IdentifierName
            || ast.kind(*by) != BracketedName
            || !matches!(key(ast.text(*direction)).as_str(), "0" | "DESC")
        {
            return None;
        }
        let source = self.resolve_variable(*input, false)?;
        if self.visible_uses(source) != [*input] {
            return None;
        }
        let summary = ast.unwrap(source.expression);
        let measures = self.packet_columns(summary, "SUMMARIZECOLUMNS", 2)?;
        let args = ast.args(summary);
        let group = self.qualified(args[0])?;
        let is_group = |id| {
            self.qualified(id)
                .is_some_and(|(t, c)| eq(t, group.0) && eq(c, group.1))
        };
        if self.evaluates(args[0])
            || !tie.is_empty()
                && !matches!(tie, [field, dir] if is_group(*field) && matches!(key(ast.text(*dir)).as_str(), "1" | "ASC"))
            || !measures
                .iter()
                .any(|p| eq(&p.alias, ast.name(*by)) && ast.function(p.expression) != "IGNORE")
            || measures.iter().any(|p| {
                eq(&p.alias, group.1)
                    || self.is_measure(&p.alias)
                    || !self.packet_measure(p.expression)
            })
            || !self.shared_period(args[1], ast.args(title)[0])
        {
            return None;
        }

        let counted = self.packet_count(&header_cols, &body_cols, &text.alias, group, &measures)?;
        (ast.var_declaration(counted) == Some(window.declaration)
            && self.visible_uses(window).len() == 2)
            .then_some((title, summary, top))
    }

    // UNION aligns columns by position. The header may only add the title and
    // count; the body may only read the grouping key and materialized aliases.
    fn packet_count(
        &self,
        header_cols: &[Projection],
        body_cols: &[Projection],
        title: &str,
        group: (&str, &str),
        measures: &[Projection],
    ) -> Option<Id> {
        let ast = &self.ast;
        if header_cols.len() != body_cols.len()
            || !self.order_items().iter().all(|&i| {
                ast.expr(i).is_some_and(|e| {
                    ast.kind(e) == BracketedName
                        && header_cols.iter().any(|p| eq(&p.alias, ast.name(e)))
                })
            })
        {
            return None;
        }
        let blank =
            |id| ast.function(id) == "BLANK" && ast.args(id).is_empty() && !self.omitted(id);
        let mut slots = false;
        let mut parts = false;
        let mut label = false;
        let mut title_read = false;
        let mut count = None;
        let mut remaining: HashSet<_> = measures.iter().map(|p| key(&p.alias)).collect();
        for (h, b) in header_cols.iter().zip(body_cols) {
            let (x, y) = (h.expression, b.expression);
            if !eq(&h.alias, &b.alias) || self.is_measure(&h.alias) {
                return None;
            }
            match key(&h.alias).as_str() {
                "__SLOT"
                    if ast.is_label(x)
                        && ast.is_label(y)
                        && !ast.name(x).is_empty()
                        && ast.name(x) == ast.name(y) =>
                {
                    slots = true
                }
                "__PART" if ast.text(x) == "0" && ast.text(y) == "1" => parts = true,
                "__SLOT" | "__PART" => return None,
                _ if blank(x) && blank(y) => {}
                _ if blank(x)
                    && !label
                    && self
                        .qualified(y)
                        .is_some_and(|(t, c)| eq(t, group.0) && eq(c, group.1)) =>
                {
                    label = true
                }
                _ if blank(x)
                    && ast.kind(y) == BracketedName
                    && remaining.remove(&key(ast.name(y))) => {}
                _ if blank(y)
                    && !title_read
                    && ast.kind(x) == BracketedName
                    && eq(ast.name(x), title) =>
                {
                    title_read = true
                }
                _ if blank(y) && count.is_none() => count = Some(self.count_input(x)?),
                _ => return None,
            }
        }
        count.filter(|_| slots && parts && label && title_read && remaining.is_empty())
    }

    fn packet_columns(&self, call: Id, function: &str, prefix: usize) -> Option<Vec<Projection>> {
        if self.ast.function(call) != function || self.omitted(call) {
            return None;
        }
        let cols = self.ast.projections(call);
        let mut seen = HashSet::new();
        (!cols.is_empty()
            && self.ast.args(call).len() == prefix + 2 * cols.len()
            && cols
                .iter()
                .all(|p| !p.alias.is_empty() && seen.insert(key(&p.alias))))
        .then_some(cols)
    }

    fn packet_measure(&self, expression: Id) -> bool {
        let value = self.ast.without_ignore(expression);
        let (table, name) = match self.qualified(value) {
            Some((table, name)) => (Some(table), name),
            None if self.ast.kind(value) == BracketedName => (None, self.ast.name(value)),
            _ => return false,
        };
        !self.omitted(expression)
            && (self.model.schema.is_null()
                || self.local_measures.contains(&key(name))
                || self.model.is_measure(name, table))
    }

    fn shared_period(&self, left: Id, right: Id) -> bool {
        let ast = &self.ast;
        let Some(period) = self.resolve_variable(left, false) else {
            return false;
        };
        let call = ast.unwrap(period.expression);
        let [values, column] = ast.args(call)[..] else {
            return false;
        };
        ast.kind(left) == IdentifierName
            && ast.kind(right) == IdentifierName
            && ast.var_declaration(right) == Some(period.declaration)
            && self.visible_uses(period).len() == 2
            && ast.function(call) == "TREATAS"
            && !self.omitted(call)
            && self.qualified(column).is_some()
            && !self.evaluates(column)
            && ast.kind(values) == TableConstructorExpression
            && matches!(ast.children(values)[..], [value] if ast.kind(value) == LiteralExpression)
    }

    fn count_input(&self, mut expr: Id) -> Option<Id> {
        let ast = &self.ast;
        if ast.function(expr) == "COALESCE"
            && !self.omitted(expr)
            && let [count, fallback] = ast.args(expr)[..]
            && ast.text(fallback) == "0"
        {
            expr = count;
        }
        let [input] = ast.args(expr)[..] else {
            return None;
        };
        (ast.function(expr) == "COUNTROWS"
            && !self.omitted(expr)
            && ast.kind(input) == IdentifierName)
            .then_some(input)
    }
}
