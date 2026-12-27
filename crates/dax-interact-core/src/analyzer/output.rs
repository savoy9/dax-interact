use super::*;

#[derive(Clone, Copy, PartialEq)]
struct Member<'a> {
    kind: &'static str,
    meta: &'a Value,
}

impl Member<'_> {
    fn source(self) -> Value {
        json!({"kind": self.kind, "table": self.meta["table"], "name": self.meta["name"]})
    }
}

#[derive(Clone)]
enum Lineage<'a> {
    Direct(Member<'a>),
    Derived(Vec<Member<'a>>),
    Unknown,
}

#[derive(Clone)]
struct Column<'a> {
    name: &'a str,
    table: Option<&'a str>,
    role: &'static str,
    lineage: Lineage<'a>,
}

impl<'a> Column<'a> {
    fn unknown(name: &'a str) -> Self {
        Self {
            name,
            table: None,
            role: "unknown",
            lineage: Lineage::Unknown,
        }
    }

    fn json(&self, ordinal: Option<usize>) -> Value {
        let mut result = json!({"ordinal": ordinal, "name": self.name, "role": self.role});
        if let Some(table) = self.table {
            result["table"] = table.into();
        }
        result["lineage"] = match &self.lineage {
            Lineage::Direct(member) => {
                if let Some(ty) = known_data_type(member.meta["dataType"].as_str()) {
                    result["dataType"] = ty.into();
                }
                json!({"kind":"direct", "source": member.source()})
            }
            Lineage::Derived(deps) => json!({
                "kind":"derived", "dependencies": deps.iter().map(|m| m.source()).collect::<Vec<_>>()
            }),
            Lineage::Unknown => json!({"kind":"unknown"}),
        };
        result
    }
}

// A schema lists members, not their physical result order. A bare table can
// resolve references without supplying ordinals for an inherited prefix.
#[derive(Default)]
struct Shape<'a> {
    base: Option<&'a str>,
    columns: Vec<Column<'a>>,
    complete: bool,
}

impl Plan {
    pub(super) fn output_columns(&self, ordinary_query: bool) -> (Vec<Value>, bool) {
        let Some(expr) = self
            .evaluate
            .and_then(|e| self.ast.expr(e))
            .filter(|_| ordinary_query)
        else {
            return (vec![], false);
        };
        let shape = self.shape(expr, 0);
        let mut backing = HashSet::new();
        for c in &shape.columns {
            if let Lineage::Direct(m) = c.lineage
                && let Some(sort) = m.meta["sortByColumn"].as_str()
                && let Some(table) = m.meta["table"].as_str()
            {
                backing.insert((key(table), key(sort)));
            }
        }
        let mut columns = Vec::with_capacity(shape.columns.len());
        for (ordinal, mut c) in shape.columns.into_iter().enumerate() {
            if !backing.is_empty()
                && let Lineage::Direct(m) = c.lineage
                && m.kind == "column"
                && backing.contains(&(
                    key(m.meta["table"].as_str().unwrap()),
                    key(m.meta["name"].as_str().unwrap()),
                ))
            {
                c.role = "sortHelper";
            }
            columns.push(c.json(shape.complete.then_some(ordinal)));
        }
        (columns, shape.complete)
    }

    fn shape(&self, expr: Id, depth: usize) -> Shape<'_> {
        if depth >= 64 {
            return Shape::default();
        }
        let ast = &self.ast;
        let e = self.resolve_input(expr);
        if matches!(ast.kind(e), IdentifierName | QuotedName) && self.table_exists(ast.name(e)) {
            return Shape {
                base: Some(ast.name(e)),
                ..Shape::default()
            };
        }
        if ast.kind(e) != CallExpression || ast.has_omitted_argument(e) {
            return Shape::default();
        }
        let args = ast.args(e);
        let kind = ast.function(e);
        let input = |id| self.shape(id, depth + 1);
        let mut shape = Shape {
            complete: true,
            ..Shape::default()
        };
        let mut projections = args.as_slice();
        match (kind, projections) {
            ("TOPN", [_, table, ..]) => return input(*table),
            ("FILTER" | "CALCULATETABLE", [table, ..]) => return input(*table),
            ("ADDMISSINGITEMS", _) => {
                return args
                    .iter()
                    .copied()
                    .find(|&a| self.is_missing_items_source(a))
                    .map(input)
                    .unwrap_or_default();
            }
            ("VALUES" | "DISTINCT" | "ALL", [arg]) => {
                if let Some(c) = self.group_column(ast.unwrap(*arg)) {
                    shape.columns.push(c);
                    return shape;
                }
                return input(*arg);
            }
            ("UNION", [first, _, ..]) => {
                // UNION takes names by position from its first operand, not
                // necessarily that operand's lineage or data types.
                shape = input(*first);
                shape.base = None;
                for c in &mut shape.columns {
                    c.role = "unknown";
                    c.lineage = Lineage::Unknown;
                }
                return shape;
            }
            ("ROW", _) => {}
            ("SUMMARIZECOLUMNS", _) => {
                let mut flags = vec![];
                while let [arg, rest @ ..] = projections {
                    if ast.is_label(*arg) {
                        break;
                    }
                    projections = rest;
                    let arg = ast.unwrap(*arg);
                    if let Some(c) = self.group_column(arg) {
                        shape.columns.push(c);
                    } else if ast.kind(arg) == VariationExpression {
                        shape.complete = false;
                    } else if ast.function(arg) == "ROLLUPADDISSUBTOTAL" {
                        for pair in ast.args(arg).windows(2).filter(|p| ast.is_label(p[1])) {
                            let group = pair[0];
                            let keys = if ast.function(group) == "ROLLUPGROUP" {
                                ast.args(group)
                            } else {
                                vec![group]
                            };
                            for k in keys {
                                let Some(c) = self.group_column(k) else {
                                    return Shape::default();
                                };
                                shape.columns.push(c);
                            }
                            flags.push(Column {
                                role: "rollupFlag",
                                ..Column::unknown(ast.name(pair[1]))
                            });
                        }
                    } else if ast.function(arg).starts_with("ROLLUP") {
                        return Shape::default();
                    }
                }
                shape.columns.extend(flags);
            }
            ("SELECTCOLUMNS" | "ADDCOLUMNS", [table, rest @ ..]) => {
                shape = input(*table);
                projections = rest;
            }
            _ => return Shape::default(),
        }

        let mut added = Vec::new();
        while let [first, rest @ ..] = projections {
            let (name, table, expr) = if ast.is_label(*first) && !rest.is_empty() {
                projections = &rest[1..];
                (ast.name(*first), None, rest[0])
            } else if kind == "SELECTCOLUMNS"
                && matches!(ast.kind(*first), QualifiedName | BracketedName)
            {
                projections = rest;
                match ast.qualified_name(*first) {
                    Some((table, name)) => (name, Some(table), *first),
                    None => (ast.name(*first), None, *first),
                }
            } else {
                return Shape::default();
            };
            let scope = matches!(kind, "SELECTCOLUMNS" | "ADDCOLUMNS").then_some(&shape);
            let expr = ast.unwrap(ast.without_ignore(ast.unwrap(expr)));
            let mut c = self.projection(expr, scope);
            c.name = name;
            c.table = table;
            added.push(c);
        }
        if kind == "SELECTCOLUMNS" {
            return Shape {
                columns: added,
                complete: true,
                base: None,
            };
        }
        shape.columns.extend(added);
        shape
    }

    fn group_column(&self, id: Id) -> Option<Column<'_>> {
        let (table, name) = self.ast.qualified_name(id)?;
        let mut c = self.reference(id, None);
        if c.role != "column" {
            c.lineage = Lineage::Unknown;
        }
        c.role = "groupingKey";
        c.table = Some(table);
        c.name = name;
        Some(c)
    }

    fn reference<'a>(&'a self, id: Id, scope: Option<&Shape<'a>>) -> Column<'a> {
        let ast = &self.ast;
        let (table, name) = ast
            .qualified_name(id)
            .map_or((None, ast.name(id)), |(t, n)| (Some(t), n));
        let unknown = || Column::unknown(name);
        if let Some(scope) = scope {
            let mut matches = scope.columns.iter().filter(|c| {
                eq(c.name, name) && table.is_none_or(|t| c.table.is_some_and(|s| eq(s, t)))
            });
            if let Some(c) = matches.next() {
                let unique = scope.complete
                    || scope
                        .base
                        .is_some_and(|t| self.model.column(t, name).is_none());
                return if matches.next().is_none()
                    && unique
                    && (table.is_some() || !self.is_measure(name))
                {
                    c.clone()
                } else {
                    unknown()
                };
            }
            if !scope.complete && scope.base.is_none() {
                return unknown();
            }
        }
        if self.local_measures.contains(&key(name)) {
            return unknown();
        }
        let mut measures = list(&self.model.schema["measures"])
            .iter()
            .filter(|m| same(&m["name"], name) && table.is_none_or(|t| same(&m["table"], t)));
        let measure = measures.next();
        let base = scope.and_then(|s| s.base);
        let column = if let Some(t) = table.or(base) {
            let mut columns = list(&self.model.schema["columns"])
                .iter()
                .filter(|c| same(&c["table"], t) && same(&c["name"], name));
            let first = columns.next();
            if first.is_some() && columns.next().is_some() {
                return unknown();
            }
            first
        } else {
            None
        };
        let (kind, meta) = match (column, measure) {
            (Some(c), None) if scope.is_none() || base.is_some_and(|b| same(&c["table"], b)) => {
                ("column", c)
            }
            (None, Some(m)) if measures.next().is_none() => ("measure", m),
            _ => return unknown(),
        };
        if meta["table"]
            .as_str()
            .is_some_and(|t| ast.shadows_column(t, name))
        {
            return unknown();
        }
        Column {
            name,
            table,
            role: kind,
            lineage: Lineage::Direct(Member { kind, meta }),
        }
    }

    fn projection<'a>(&'a self, expr: Id, scope: Option<&Shape<'a>>) -> Column<'a> {
        let ast = &self.ast;
        if matches!(ast.kind(expr), QualifiedName | BracketedName) {
            return self.reference(expr, scope);
        }
        let mut c = Column {
            role: "expression",
            ..Column::unknown("")
        };
        let mut deps = vec![];
        for id in self.nodes(expr) {
            match ast.kind(id) {
                QualifiedName => {}
                BracketedName if ast.is_unqualified_member(id) => {}
                IdentifierName if self.is_reference(id) => return c,
                QuotedName if self.parent_kind(id) != Some(QualifiedName) => return c,
                CallExpression if table_function(ast.function(id)) => return c,
                VariableExpression => return c,
                _ => continue,
            }
            // A qualified dependency inside e.g. RELATED need not belong to
            // the projected table. It is not itself a direct output.
            let input = if ast.kind(id) == QualifiedName {
                None
            } else {
                scope
            };
            match self.reference(id, input).lineage {
                Lineage::Direct(m) => deps.push(m),
                Lineage::Derived(members) => deps.extend(members),
                Lineage::Unknown => return c,
            }
        }
        let mut seen = HashSet::new();
        deps.retain(|m| seen.insert((m.kind, &m.meta["table"], &m.meta["name"])));
        c.lineage = Lineage::Derived(deps);
        c
    }
}
