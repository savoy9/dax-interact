use super::*;

impl Plan {
    // Site discovery is deduplicated, but ownership is many-to-many. Follow
    // references again after deduplication, including uses inside COUNTROWS.
    pub(super) fn index_packet_sites(&mut self) {
        let Some(root) = self.evaluate.and_then(|e| self.ast.expr(e)) else {
            return;
        };
        let packet = self.resolve_input(root);
        if self.state.ambiguous || !matches!(self.ast.function(packet), "UNION" | "CROSSJOIN") {
            return;
        }
        for branch in self.ast.args(packet) {
            let live: HashSet<_> = self.live_nodes(vec![branch]).collect();
            let sites = self
                .sites
                .iter()
                .map(|s| s.node)
                .filter(|n| live.contains(n))
                .collect();
            self.packet_sites.insert(branch, sites);
        }
    }

    pub(super) fn visit_packet(&mut self, union: Id, branches: &[Id]) {
        let sources = match self.packet_sources(union, branches) {
            Ok(sources) => sources,
            Err((node, reason)) => {
                self.state.ambiguous = true;
                let reason = if self.ast.kind(node) == IdentifierName {
                    format!("{reason} VAR '{}'.", self.ast.name(node))
                } else {
                    reason.to_owned()
                };
                self.diagnostic(
                    "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                    &reason,
                    "Project the evaluated summary directly, count the same table as the body, or bind a filterSlot at the source.",
                    node, "warning",
                );
                return;
            }
        };
        self.filter_only_packet = true;
        for source in sources {
            if self.ast.function(source) == "SELECTCOLUMNS" {
                self.sites
                    .push(Site::new(source, "table", true, self.tables(source), false));
            } else {
                if self.ast.function(source) == "TOPN" {
                    self.mark_materialized_input(source);
                }
                self.visit(source, false, "", true);
            }
        }
        self.ranked_packet = !self.tops.is_empty();
        // One branch's measure must not hide a sibling that only reads the
        // filter context (e.g. a SELECTEDVALUE caption without a grouping key).
        for i in 0..self.sites.len() {
            let site = &self.sites[i];
            if site.evaluates {
                continue;
            }
            let projection = match site.kind.as_str() {
                "SUMMARIZECOLUMNS" | "ROW" => site.node,
                "CALCULATETABLE" if let Some(row) = self.card_projection(site.node) => row,
                _ => continue,
            };
            let columns = self.ast.projections(projection);
            self.sites[i].evaluates = columns
                .iter()
                .any(|p| self.model.schema.is_null() || self.reads(p.expression));
        }
    }

    // SELECTCOLUMNS can read values computed before TOPN. Trace its inputs,
    // not the result of the projection or the UNION.
    fn packet_sources(&self, union: Id, branches: &[Id]) -> Result<Vec<Id>, (Id, &'static str)> {
        let ast = &self.ast;
        if self.has_hints || branches.len() < 2 {
            return Err((union, "Cannot infer the inputs of this UNION."));
        }
        let mut sources = Vec::new();
        let names = self.packet_output_names(branches[0]);
        for &branch in branches {
            let call = self.resolve_input(branch);
            let kind = ast.function(call);
            let columns = ast.projections(call);
            if self.omitted(call)
                || columns.is_empty()
                || !matches!(kind, "SELECTCOLUMNS" | "ROW" | "SUMMARIZECOLUMNS")
            {
                return Err((
                    branch,
                    "Cannot identify this UNION branch's projected evaluations.",
                ));
            }
            let width = if kind == "SUMMARIZECOLUMNS" {
                self.packet_output_names(call).len()
            } else {
                columns.len()
            };
            if width != names.len() {
                return Err((branch, "UNION branches have different projected widths."));
            }
            if kind != "SELECTCOLUMNS" {
                if kind != "ROW" || !columns.iter().all(|p| self.packet_constant(p.expression)) {
                    sources.push(call);
                }
                continue;
            }
            let args = ast.args(call);
            if args.len() != 1 + 2 * columns.len() {
                return Err((
                    call,
                    "Cannot establish this UNION projection's input columns.",
                ));
            }
            let input = self.resolve_input(args[0]);
            // A literal row supplies labels, not measures. Only its consuming
            // projections can see context; leave the shared VAR untouched.
            if ast.function(input) == "ROW"
                && ast
                    .projections(input)
                    .iter()
                    .all(|p| self.packet_constant(p.expression))
            {
                if columns
                    .iter()
                    .any(|p| !self.packet_read(input, p.expression))
                {
                    if !columns.iter().all(|p| {
                        self.packet_read(input, p.expression) || self.packet_measure(p.expression)
                    }) {
                        return Err((
                            call,
                            "Cannot resolve the calculation over this static UNION input.",
                        ));
                    }
                    sources.push(call);
                }
                continue;
            }
            if !matches!(
                ast.function(input),
                "TOPN"
                    | "SUMMARIZECOLUMNS"
                    | "ADDMISSINGITEMS"
                    | "CALCULATETABLE"
                    | "ROW"
                    | "CROSSJOIN"
            ) {
                return Err((args[0], "Cannot trace this UNION branch to an evaluation."));
            }
            if ast.function(input) == "TOPN" {
                let rank = ast.args(input);
                if rank.len() < 3
                    || rank
                        .iter()
                        .skip(2)
                        .step_by(2)
                        .any(|&by| !self.packet_read(rank[1], by))
                {
                    return Err((
                        input,
                        "Cannot establish the source of this UNION branch's ranking.",
                    ));
                }
            }
            sources.push(input);
            for col in &columns {
                let value = col.expression;
                if let Some(counted) = self.count_input(value) {
                    if !self.packet_body(branches, call, &columns, counted) {
                        return Err((
                            counted,
                            "This header does not count a matching UNION body in the same context.",
                        ));
                    }
                } else if ast.function(value) == "MAXX"
                    && let [table, member] = ast.args(value)[..]
                    && ast.kind(table) == IdentifierName
                    && ast.function(self.resolve_input(table)) == "SUMMARIZECOLUMNS"
                    && self.packet_read(table, member)
                {
                    sources.push(self.resolve_input(table));
                } else if !self.packet_read(input, value) {
                    return Err((
                        value,
                        "Cannot resolve this UNION projection against its materialized input.",
                    ));
                }
            }
        }
        for item in self.order_items() {
            if !ast.expr(item).is_some_and(|e| {
                ast.kind(e) == BracketedName
                    && !self.is_measure(ast.name(e))
                    && names.contains(&key(ast.name(e)))
            }) {
                return Err((item, "UNION ordering must read a projected column."));
            }
        }
        let live: HashSet<_> = self.live_nodes(vec![union]).collect();
        for var in self.active_dependencies(union) {
            if !self.is_table(var.expression) {
                continue;
            }
            if ast.total_var_uses(var.declaration) != ast.var_uses(var.declaration).len() {
                return Err((
                    var.declaration,
                    "A definition also consumes this UNION input.",
                ));
            }
            if let Some(&other) = ast
                .var_uses(var.declaration)
                .iter()
                .find(|id| !live.contains(id))
            {
                return Err((
                    other,
                    "This table VAR has a consumer outside the traced UNION branches.",
                ));
            }
        }
        Ok(sources)
    }

    fn packet_constant(&self, id: Id) -> bool {
        self.ast.kind(id) == LiteralExpression
            || self.ast.function(id) == "BLANK" && self.ast.args(id).is_empty() && !self.omitted(id)
    }

    fn packet_read(&self, input: Id, id: Id) -> bool {
        let ast = &self.ast;
        let input = self.resolve_input(input);
        if self.packet_constant(id) {
            return true;
        }
        match ast.kind(id) {
            BracketedName => {
                if ast.function(input) == "CROSSJOIN" {
                    return ast
                        .args(input)
                        .iter()
                        .any(|&side| self.packet_read(side, id));
                }
                self.has_alias(input, ast.name(id), &mut HashSet::new())
            }
            QualifiedName => self.projection_lineage(input).iter().any(|&call| {
                ast.function(call) == "SUMMARIZECOLUMNS"
                    && ast
                        .args(call)
                        .into_iter()
                        .take_while(|&a| !ast.is_label(a))
                        .any(|a| self.same_column(a, id))
            }),
            CallExpression if matches!(ast.function(id), "IF" | "FORMAT" | "ISBLANK") => {
                !self.omitted(id)
                    && ast
                        .args(id)
                        .into_iter()
                        .all(|arg| self.packet_read(input, arg))
            }
            _ => false,
        }
    }

    fn packet_body(&self, branches: &[Id], call: Id, header: &[Projection], counted: Id) -> bool {
        let ast = &self.ast;
        let title = self.resolve_input(ast.args(call)[0]);
        let table = self.resolve_input(counted);
        if ast.function(title) != "SUMMARIZECOLUMNS"
            || !ast
                .projections(title)
                .iter()
                .all(|p| self.packet_measure(p.expression))
        {
            return false;
        }
        let filters = |call| {
            ast.args(call)
                .into_iter()
                .take_while(|&a| !ast.is_label(a))
                .filter(|&a| !ast.is_grouping_column(a))
                .map(|a| self.resolve_input(a))
                .collect::<Vec<_>>()
        };
        if !self.projection_lineage(table).iter().any(|&summary| {
            ast.function(summary) == "SUMMARIZECOLUMNS" && filters(summary) == filters(title)
        }) {
            return false;
        }
        branches.iter().any(|&branch| {
            let body = self.resolve_input(branch);
            body != call
                && ast.function(body) == "SELECTCOLUMNS"
                && ast
                    .args(body)
                    .first()
                    .is_some_and(|&input| self.resolve_input(input) == table)
                && header.iter().zip(ast.projections(body)).all(|(h, b)| {
                    self.count_input(b.expression).is_none()
                        && eq(&h.alias, &b.alias)
                        && (!ast.is_label(h.expression)
                            || !ast.is_label(b.expression)
                            || ast.name(h.expression) == ast.name(b.expression))
                })
        })
    }

    // FILTER reads a materialized alias. The window measure is evaluated in
    // the inner summary, not in the later title, body or ADDMISSINGITEMS.
    pub(super) fn packet_window(&self, filter: Id) -> Option<Id> {
        let ast = &self.ast;
        let [kept, predicate] = ast.args(filter)[..] else {
            return None;
        };
        let [summary] = ast.args(kept)[..] else {
            return None;
        };
        let [member, value] = ast.children(predicate)[..] else {
            return None;
        };
        (ast.function(kept) == "KEEPFILTERS"
            && ast.function(summary) == "SUMMARIZECOLUMNS"
            && ast.kind(predicate) == BinaryExpression
            && ast.kind(member) == BracketedName
            && ast.kind(value) == LiteralExpression
            && self.packet_read(summary, member))
        .then_some(summary)
    }

    // Prove the dataflow, not just a matching slot name: one period feeds both
    // summaries; one ranked result feeds exactly the body and the header count.
    pub(super) fn single_scope_sites(&self, branches: &[Id]) -> Option<(Id, Id, Id)> {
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
        if ast.total_var_uses(source.declaration) != 1 {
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
            && ast.total_var_uses(window.declaration) == 2)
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
            && ast.total_var_uses(period.declaration) == 2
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
