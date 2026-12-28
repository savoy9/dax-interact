use crate::*;
use NodeKind::*;
use dax_core::{quote_bracketed_name as bracket, quote_string_literal};

fn error(message: impl Into<String>, node: Id) -> Refusal {
    Refusal::new(message).code("DAXR2030_SORT").at(node)
}

impl Writer<'_, '_> {
    fn field_of(&self, mut e: Id) -> Option<Value> {
        let ast = &self.plan.ast;
        if ast.kind(e) == BracketedName
            && let Some(alias) = self.plan.aliases.get(&key(ast.name(e)))
        {
            e = *alias
        }
        e = ast.without_ignore(e);
        if ast.function(e) == "RELATED"
            && let [v] = ast.args(e)[..]
        {
            e = v
        }
        ast.qualified_name(e)
            .map(|(table, column)| json!({ "table": table, "column": column }))
    }

    fn base_table(&self, mut i: Id, field: Option<&Value>) -> Option<String> {
        let ast = &self.plan.ast;
        let mut seen = HashSet::new();
        while seen.insert(i) {
            i = ast.unwrap(i);
            if ast.kind(i) == QuotedName {
                return Some(ast.name(i).into());
            }
            if ast.kind(i) == IdentifierName {
                let Some(v) = self.plan.resolve_variable(i, true) else {
                    return Some(ast.name(i).into());
                };
                i = v.expression;
                continue;
            }
            let args = ast.args(i);
            i = match ast.function(i) {
                "TOPN" => *args.get(1)?,
                "ADDCOLUMNS" | "CALCULATETABLE" | "FILTER" => *args.first()?,
                "DISTINCT" | "VALUES" if args.len() == 1 && !ast.is_grouping_column(args[0]) => {
                    args[0]
                }
                "SUMMARIZECOLUMNS" | "SUMMARIZE" | "VALUES" | "DISTINCT" => {
                    let f = field?;
                    return args
                        .into_iter()
                        .take_while(|&a| !ast.is_label(a))
                        .any(|a| {
                            ast.kind(a) == QualifiedName
                                && self.field_of(a).is_some_and(|v| matches(&v, f))
                        })
                        .then(|| f["table"].as_str().unwrap_or_default().into());
                }
                _ => return None,
            }
        }
        None
    }

    fn projected(&self, i: Id, f: &Value) -> bool {
        self.base_table(i, Some(f))
            .is_some_and(|t| key(&t) == key(f["table"].as_str().unwrap_or_default()))
    }

    fn validate_rank(&self, e: Id) -> Result<(), Refusal> {
        let plan = self.plan;
        let ast = &plan.ast;
        let Some(&top) = plan.tops.first().filter(|_| !plan.top_after_output) else {
            return Ok(());
        };
        for n in std::iter::once(e).chain(ast.descendants(e)) {
            let parent = ast.parent(n).map(|p| ast.kind(p));
            let name = ast.name(n);
            if ast.kind(n) == IdentifierName
                && !matches!(parent, Some(QualifiedName | CallExpression))
            {
                let outside = if let Some(local) = plan.local_declaration(n) {
                    ast.span(local).start < ast.span(e).start && !plan.encloses(local, top)
                } else {
                    plan.resolve_variable(n, false)
                        .is_some_and(|v| ast.span(v.declaration).end > ast.span(top).start)
                };
                if outside {
                    return Err(error(
                        format!("VAR {} is not in scope at TOPN.", ast.text(n)),
                        n,
                    ));
                }
            }
            if ast.kind(n) == VariationExpression {
                return Err(error("Cannot resolve a variation at TOPN.", n));
            }
            if ast.is_unqualified_member(n) {
                let input = ast.args(top)[1];
                if plan.computed_after_top(name, top)
                    || !(plan.is_measure(name)
                        || plan.rank_alias(name, top)
                        || list(&plan.model.schema["columns"]).iter().any(|c| {
                            key(c["name"].as_str().unwrap_or_default()) == key(name)
                                && self.projected(
                                    input,
                                    &json!({ "table": c["table"], "column": c["name"] }),
                                )
                        }))
                {
                    return Err(error(format!("Cannot resolve {} at TOPN.", ast.text(n)), n));
                }
            }
        }
        Ok(())
    }

    fn keep_rank(&mut self, e: Id) -> Result<(), Refusal> {
        if self.deferred.is_empty() {
            return Ok(());
        }
        for id in std::iter::once(e).chain(
            self.plan
                .dependencies(e, true)
                .into_iter()
                .map(|v| v.expression),
        ) {
            if let Some(filters) = self.deferred.remove(&self.plan.ast.span(id).start) {
                let mut apps = Applications::new();
                for (s, p, t) in filters {
                    self.pending.remove(&t);
                    self.add(&mut apps, &s, &p, t)?;
                }
                self.apply_filters(apps);
            }
        }
        Ok(())
    }

    fn filter_rank(&mut self, expr: String, target: Id) -> String {
        // An inner TOPN and its outer ORDER BY can have different reset scopes.
        let span = self.plan.ast.span(target);
        let filters: Vec<_> = self
            .ranking_filters
            .iter()
            .filter(|(_, resets)| !resets.iter().any(|input| input.contains(span)))
            .map(|(filter, _)| filter.as_str())
            .collect();
        if filters.is_empty() {
            return expr;
        }
        for &filter in &filters {
            self.pending.remove(filter);
        }
        self.injected += 1;
        if let Some(t) = self.trace.as_deref_mut() {
            t.add(
                "filter.rank",
                "ranking",
                target,
                "Apply filter context to the dynamic ranking expression.",
            );
        }
        format!("CALCULATE({expr}, {})", filters.join(", "))
    }

    fn alias_for(&mut self, f: &Value) -> Result<Option<(String, String)>, Refusal> {
        for (name, &id) in &self.plan.aliases {
            if self.field_of(id).is_some_and(|v| matches(f, &v)) {
                self.validate_rank(id)?;
                let ast = &self.plan.ast;
                let original = ast
                    .ancestors(id)
                    .into_iter()
                    .find(|&i| ast.kind(i) == CallExpression)
                    .and_then(|i| ast.projections(i).into_iter().find(|p| p.expression == id))
                    .map(|p| p.alias);
                let rendered = self.render(Some(ast.without_ignore(id)))?;
                return Ok(Some((
                    rendered,
                    bracket(original.as_deref().unwrap_or(name)),
                )));
            }
        }
        Ok(None)
    }

    fn key_type(&mut self, f: Option<&Value>) {
        self.key_types.push(
            f.and_then(|v| type_of(&self.plan.model, v))
                .map(str::to_owned),
        );
    }

    pub fn sort(&mut self) -> Result<(), Refusal> {
        self.define();
        let plan = self.plan;
        let ast = &plan.ast;
        let eval = plan.evaluate.unwrap();
        let order = ast.child(eval, OrderByClause);
        self.cursor = ast
            .span(order.unwrap_or_else(|| ast.expr(eval).unwrap()))
            .end;
        if let Some(start) = ast.child(eval, StartAtClause) {
            self.replace(start, String::new());
        }
        let keys = list(&self.request["orderBy"]);
        let items = ast.order_by_items(eval);
        if keys.is_empty() {
            if !self.request["startAt"].is_null() {
                for item in items {
                    self.key_type(self.field_of(ast.expr(item).unwrap()).as_ref());
                }
            }
            return Ok(());
        }
        let Some(output) = plan
            .output
            .filter(|_| plan.analysis["capabilities"]["dynamicSort"] == true)
        else {
            return Err(error("Cannot identify a unique sortable result.", eval));
        };
        let mut outer = vec![];
        let mut inner = vec![];
        let mut resolved = HashSet::new();
        let mut leading = 0;
        let column = |f: &Value| {
            plan.model.column(
                f["table"].as_str().unwrap_or_default(),
                f["column"].as_str().unwrap_or_default(),
            )
        };
        for k in keys {
            if k.is_null() {
                return Err(error("Missing sort key.", output));
            }
            let dir = direction(
                k.get("direction")
                    .map_or("asc", |d| d.as_str().unwrap_or_default()),
            )?;
            let mut field = k.get("column").filter(|v| !v.is_null()).cloned();
            let (mut source, mut projected);
            let mut filter_source = false;
            if let Some(alias) = k["alias"].as_str()
                && field.is_none()
                && let Some(&expr) = plan.aliases.get(&key(alias))
            {
                projected = bracket(alias);
                let expr = ast.without_ignore(expr);
                self.validate_rank(expr)?;
                source = self.render(Some(expr))?;
                field = self.field_of(expr);
                filter_source = !plan.top_after_output
                    && !self.ranking_filters.is_empty()
                    && plan
                        .tops
                        .first()
                        .is_some_and(|&top| plan.rank_evaluates(expr, top));
            } else if let Some(f) = &field
                && k["alias"].is_null()
            {
                if ["table", "column"]
                    .iter()
                    .any(|&s| f[s].as_str().is_none_or(|v| v.trim().is_empty()))
                    || !plan.model.schema.is_null() && column(f).is_none()
                {
                    return Err(error("Unknown sort column.", output));
                }
                source = field_dax(f);
                projected = source.clone();
                if let Some(pair) = self.alias_for(f)? {
                    (source, projected) = pair;
                } else if !resolved.contains(&key(&source)) && !self.projected(output, f) {
                    return Err(error("Sort column is not projected.", output));
                }
            } else {
                return Err(error("Expected a projected alias or column.", output));
            }
            if let Some(f) = &field
                && let Some(backing) = column(f)
                    .and_then(|c| c["sortByColumn"].as_str())
                    .filter(|s| !s.is_empty())
            {
                let sort = json!({ "table": f["table"], "column": backing });
                source = field_dax(&sort);
                if resolved.contains(&key(&source)) {
                    continue;
                }
                if column(&sort).is_none() {
                    return Err(Refusal::new("Missing SortByColumn metadata.").at(output));
                }
                projected = source.clone();
                if let Some(pair) = self.alias_for(&sort)? {
                    (source, projected) = pair;
                } else if ast.function(output) == "SELECTCOLUMNS" {
                    let input = ast.args(output)[0];
                    if !self.projected(input, &sort) {
                        if !self.base_table(input, None).is_some_and(|from| {
                            plan.model
                                .can_relate(&from, sort["table"].as_str().unwrap_or_default())
                        }) {
                            return Err(error("No many-to-one path for backing column.", output));
                        }
                        source = format!("RELATED({source})");
                    }
                    let name = format!("__ix_sort{}", outer.len());
                    if plan.aliases.contains_key(&key(&name)) {
                        return Err(Refusal::new("Sort projection collision.").at(output));
                    }
                    let close = ast
                        .delimiters(output)
                        .map_or(ast.span(output).end - 1, |(_, c)| c.start);
                    self.insert(
                        close,
                        format!(", {}, {source}", quote_string_literal(&name)),
                    );
                    projected = bracket(&name);
                    self.added_output_columns
                        .push(json!({"name":name, "role":"sortHelper"}));
                } else if !self.projected(output, &sort) {
                    if ast.function(output) != "SUMMARIZECOLUMNS"
                        || plan.sites.iter().any(|s| s.kind == "ADDMISSINGITEMS")
                    {
                        return Err(error(
                            "Project the backing sort column in every grouping stage first.",
                            output,
                        ));
                    }
                    let open_end = ast.delimiters(output).map_or(
                        ast.span(ast.child(output, ArgumentList).unwrap()).start + 1,
                        |(o, _)| o.end,
                    );
                    self.insert(open_end, format!("{source}, "));
                    // A shared natural join key is already present in the final output.
                    if !plan
                        .output_join_lefts
                        .iter()
                        .any(|&left| self.projected(left, &sort))
                    {
                        let mut helper = json!({
                            "name": backing, "table": sort["table"], "role":"sortHelper"
                        });
                        if let Some(table) = sort["table"].as_str()
                            && !ast.shadows_column(table, backing)
                            && let Some(meta) = plan.model.unique_column(table, backing)
                            && let Some(ty) = known_data_type(meta["dataType"].as_str())
                        {
                            helper["dataType"] = ty.into();
                        }
                        self.added_output_columns.insert(leading, helper);
                        leading += 1;
                    }
                }
                field = Some(sort);
            }
            if !resolved.insert(key(&field
                .as_ref()
                .map_or_else(|| projected.clone(), field_dax)))
            {
                continue;
            }
            if plan.top_after_output {
                source = projected.clone();
            } else if filter_source {
                source = self.filter_rank(source, plan.tops[0]);
            }
            self.key_type(field.as_ref());
            outer.push(format!("{projected} {dir}"));
            inner.push(format!("{source}, {dir}"));
        }
        if let Some(&top) = plan.tops.first() {
            let args = ast.args(top);
            if order.is_some() && plan.aligned(top) {
                for (idx, &item) in items.iter().enumerate().skip(1) {
                    let e = ast.expr(item).unwrap();
                    let field = self.field_of(e);
                    let resolved_key = if let Some(f) = &field {
                        field_dax(f)
                    } else {
                        self.render(Some(e))?
                    };
                    if !resolved.insert(key(&resolved_key)) {
                        continue;
                    }
                    let dir = ast.order_direction(item);
                    let raw = args[2 + idx * 2];
                    let rank = ast.without_ignore(raw);
                    self.keep_rank(raw)?;
                    if rank != raw {
                        self.keep_rank(rank)?;
                    }
                    self.keep_rank(e)?;
                    let mut projected = self.render(Some(e))?;
                    let mut source = self.render(Some(rank))?;
                    if !self.ranking_filters.is_empty() && plan.rank_evaluates(rank, top) {
                        source = self.filter_rank(source, rank);
                    }
                    if !self.ranking_filters.is_empty() && plan.order_evaluates(e) {
                        projected = self.filter_rank(projected, e);
                    }
                    outer.push(format!("{projected} {dir}"));
                    inner.push(format!("{source}, {dir}"));
                    self.key_type(field.as_ref());
                }
            }
            let start = ast.span(args[1]).end;
            let end = ast
                .delimiters(top)
                .map_or(ast.span(top).end - 1, |(_, c)| c.start);
            self.edits.retain(|(a, b, _)| !(*a > start && *b <= end));
            self.edits
                .push((start, end, format!(", {}", inner.join(", "))));
        }
        if !self.pending.is_empty() {
            return Err(self.missing());
        }
        let clause = format!("ORDER BY {}", outer.join(", "));
        if let Some(o) = order {
            let s = ast.span(o);
            self.edits
                .retain(|(a, b, _)| !(*a >= s.start && *b <= s.end));
            self.replace(o, clause);
        } else {
            self.insert(self.cursor, format!("\n{clause}"));
        }
        Ok(())
    }

    pub fn with_cursor(&mut self, values: &Value) -> Result<String, Refusal> {
        if let Some(&top) = self.plan.tops.first() {
            return Err(
                Refusal::new("START AT cannot advance a capped TOPN window.")
                    .code("DAXR2032_CAPPED_CURSOR")
                    .at(top)
                    .hint("Remove the cap or author the keyset predicate inside TOPN."),
            );
        }
        if self.key_types.is_empty() || list(values).len() != self.key_types.len() {
            return Err(Refusal::new("Cursor width must match ORDER BY.")
                .code("DAXR2031_CURSOR")
                .at(self.plan.evaluate.unwrap()));
        }
        let text = list(values)
            .iter()
            .zip(&self.key_types)
            .map(|(v, t)| literal(v, t.as_deref()))
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        self.insert(self.cursor, format!("\nSTART AT {text}"));
        self.render(None)
    }
}
