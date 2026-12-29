use super::highlights::BranchOutput;
use super::*;

pub(crate) struct HighlightOutput {
    pub name: String,
    pub ordinal: Option<usize>,
    pub(super) supported: bool,
    pub(super) pair: Option<Id>,
    pub(super) branches: Vec<BranchOutput>,
    pub(super) evaluations: HashSet<Id>,
}

pub(super) struct ProjectionFact {
    name: String,
    ordinal: Option<usize>,
    expression: Option<Id>,
    evaluations: HashSet<Id>,
    role: &'static str,
}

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
    expression: Option<Id>,
    // Recomputing the full query can reevaluate upstream expressions even
    // when this column has no expression that is safe to replay locally.
    evaluations: HashSet<Id>,
    // A free member can still bind to the outer row of a GENERATE.
    unresolved: HashSet<Id>,
}

impl<'a> Column<'a> {
    fn unknown(name: &'a str) -> Self {
        Self {
            name,
            table: None,
            role: "unknown",
            lineage: Lineage::Unknown,
            expression: None,
            evaluations: HashSet::new(),
            unresolved: HashSet::new(),
        }
    }

    fn merge_dependencies(&mut self, source: Self) {
        self.evaluations.extend(source.evaluations);
        self.unresolved.extend(source.unresolved);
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
#[derive(Clone, Default)]
struct Shape<'a> {
    base: Option<&'a str>,
    inherited_tables: HashSet<&'a str>,
    columns: Vec<Column<'a>>,
    complete: bool,
    // SELECTCOLUMNS can publish a complete shape while dropping grouping keys.
    grouping_keys_complete: bool,
}

impl Plan {
    pub(super) fn output_columns(
        &mut self,
        ordinary_query: bool,
    ) -> (Vec<Value>, bool, bool, Vec<ProjectionFact>) {
        let Some(expr) = self
            .evaluate
            .and_then(|e| self.ast.expr(e))
            .filter(|_| ordinary_query)
        else {
            return (vec![], false, false, vec![]);
        };
        let shape = self.shape(expr, 0, &mut HashMap::new());
        let mut backing = HashSet::new();
        for c in &shape.columns {
            if let Lineage::Direct(m) = c.lineage
                && let Some(sort) = m.meta["sortByColumn"].as_str()
                && let Some(table) = m.meta["table"].as_str()
            {
                backing.insert((key(table), key(sort)));
            }
        }
        let complete = shape.complete;
        let grouping_keys_complete = complete && shape.grouping_keys_complete;
        let mut names: HashSet<_> = shape.columns.iter().map(|c| key(c.name)).collect();
        for table in shape.inherited_tables {
            for column in list(&self.model.schema["columns"]) {
                if same(&column["table"], table)
                    && let Some(name) = column["name"].as_str()
                {
                    names.insert(key(name));
                }
            }
        }
        let mut columns = Vec::with_capacity(shape.columns.len());
        let mut projections = Vec::with_capacity(shape.columns.len());
        let mut syntax_measures = HashSet::new();
        for (ordinal, mut c) in shape.columns.into_iter().enumerate() {
            let is_grouping_key = c.role == "groupingKey";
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
            let ordinal = complete.then_some(ordinal);
            let mut output = c.json(ordinal);
            if c.role == "sortHelper" {
                output["isGroupingKey"] = is_grouping_key.into();
            }
            columns.push(output);
            // Output labels do not bind references in their own expressions.
            // Resolve this before filter placement, not just during selection.
            if self.model.schema.is_null() {
                syntax_measures.extend(c.unresolved);
            }
            projections.push(ProjectionFact {
                name: c.name.to_owned(),
                ordinal,
                expression: c
                    .expression
                    .filter(|_| !names.contains(&key(&format!("__hl_{}", c.name)))),
                evaluations: c.evaluations,
                role: c.role,
            });
        }
        self.syntax_measures = syntax_measures;
        (columns, complete, grouping_keys_complete, projections)
    }

    pub(super) fn register_highlights(&mut self, projections: Vec<ProjectionFact>) {
        let can_pair =
            self.highlight_site.is_some() && !self.model.schema.is_null() && !self.state.ambiguous;
        let mut branches = self.highlight_branches(projections.len()).into_iter();
        for ProjectionFact {
            name,
            ordinal,
            expression,
            evaluations,
            role,
        } in projections
        {
            let supported = self.recalculable(role, &evaluations);
            let pair =
                expression.filter(|e| supported && can_pair && self.state.pairable.contains(e));
            self.highlight_outputs.push(HighlightOutput {
                name,
                ordinal,
                supported,
                pair,
                branches: branches.next().unwrap_or_default(),
                evaluations,
            });
        }
    }

    fn recalculable(&mut self, role: &str, evaluations: &HashSet<Id>) -> bool {
        role == "measure"
            || matches!(role, "unknown" | "expression")
                && evaluations
                    .iter()
                    .any(|&e| self.depends_on_evaluation(e) || self.reads_filter_context(e))
    }

    // UNION merges dependencies by ordinal. Keep each operand's own facts for
    // selecting a logical output and checking its summary's blank suppression.
    pub(super) fn branch_calculations(&mut self, branch: Id) -> Vec<(bool, HashSet<Id>)> {
        let columns: Vec<_> = self
            .shape(branch, 0, &mut HashMap::new())
            .columns
            .into_iter()
            .map(|c| (c.role, c.evaluations))
            .collect();
        columns
            .into_iter()
            .map(|(role, evaluations)| (self.recalculable(role, &evaluations), evaluations))
            .collect()
    }

    // Follow VAR initializers only from their uses. Both alias binding and
    // relationship checks must ignore names in dead declarations.
    pub(super) fn live_nodes(&self, mut pending: Vec<Id>) -> impl Iterator<Item = Id> + '_ {
        let ast = &self.ast;
        let mut seen = HashSet::new();
        std::iter::from_fn(move || {
            loop {
                let id = pending.pop()?;
                if !seen.insert(id) {
                    continue;
                }
                match ast.kind(id) {
                    VariableExpression => pending.extend(ast.expr(id)),
                    IdentifierName if ast.is_variable(id) => {
                        if let Some(v) = self.resolve_variable(id, true)
                            && !self.ignored(v)
                        {
                            pending.push(v.expression);
                        }
                    }
                    QualifiedName => {}
                    _ => pending.extend(ast.children(id)),
                }
                return Some(id);
            }
        })
    }

    // A table argument (e.g. COUNTROWS) can make column lineage unknown.
    fn evaluation_table(&self, id: Id) -> Option<&str> {
        let ast = &self.ast;
        let name = ast.name(id);
        match ast.kind(id) {
            QualifiedName | QuotedName => Some(name),
            IdentifierName
                if self.is_reference(id) && !ast.is_variable(id) && self.table_exists(name) =>
            {
                Some(name)
            }
            BracketedName if ast.is_unqualified_member(id) => {
                let Lineage::Direct(member) = self.reference(id, None).lineage else {
                    return None;
                };
                if ast.ancestors(id).into_iter().any(|call| {
                    self.iterator_input(call, id)
                        .is_some_and(|(input, _)| self.has_alias(input, name, &mut HashSet::new()))
                }) {
                    return None;
                }
                member.meta["table"].as_str()
            }
            _ => None,
        }
    }

    pub(crate) fn reaches_query(
        &self,
        sources: &[String],
        highlights: &[Value],
    ) -> Result<Option<bool>, &'static str> {
        fn dependencies(output: &Value) -> impl Iterator<Item = &str> {
            let lineage = &output["lineage"];
            list(&lineage["dependencies"])
                .iter()
                .chain(lineage.get("source"))
                .filter_map(|source| source["table"].as_str())
        }
        if self.model.schema.is_null() || sources.is_empty() {
            return Ok(None);
        }
        let outputs = list(&self.analysis["outputColumns"]);
        let reaches = |indices: std::ops::Range<usize>| {
            let mut tables = HashSet::new();
            let mut roots = Vec::new();
            for index in indices {
                tables.extend(dependencies(&outputs[index]));
                roots.extend(&self.highlight_outputs[index].evaluations);
            }
            if highlights.is_empty() {
                // Filters also apply to row enumeration, not just projected values.
                roots.extend(self.sites.iter().map(|site| site.node));
            }
            for id in self.live_nodes(roots) {
                if !self.local_measures.is_empty() {
                    let member = match self.qualified(id) {
                        Some((table, name)) if self.model.column(table, name).is_none() => {
                            Some(name)
                        }
                        _ if self.ast.is_unqualified_member(id) => Some(self.ast.name(id)),
                        _ => None,
                    };
                    if member.is_some_and(|name| self.local_measures.contains(&key(name))) {
                        // A query-defined measure has no model lineage.
                        return None;
                    }
                }
                tables.extend(self.evaluation_table(id));
            }
            (!tables.is_empty()).then(|| {
                sources
                    .iter()
                    .all(|s| tables.iter().any(|t| self.model.reaches(s, t)))
            })
        };
        if highlights.is_empty() {
            return Ok(reaches(0..outputs.len()));
        }
        // A reachable projection cannot supply evidence for a different selection.
        let mut result = Some(true);
        for reference in highlights {
            let index = self.output_index(reference, false)?;
            match reaches(index..index + 1) {
                Some(false) => return Ok(Some(false)),
                None => result = None,
                Some(true) => {}
            }
        }
        Ok(result)
    }

    fn output_index(&self, reference: &Value, grouping: bool) -> Result<usize, &'static str> {
        let name = reference["name"].as_str();
        let ordinal = reference.get("ordinal");
        if name.is_none() && ordinal.is_none()
            || name.is_some_and(|s| s.trim().is_empty() || s == "*")
        {
            return Err(if grouping {
                "Expected an explicit grouping key name or ordinal."
            } else {
                "Expected an explicit highlight output name or ordinal."
            });
        }
        let mut matches = self.highlight_outputs.iter().enumerate().filter(|(_, o)| {
            name.is_none_or(|s| eq(s, &o.name))
                && ordinal.is_none_or(|n| o.ordinal.is_some_and(|i| n == i))
        });
        let (index, _) = matches.next().ok_or(if grouping {
            "Grouping key not found."
        } else {
            "Highlight output not found."
        })?;
        if matches.next().is_some() {
            return Err(if grouping {
                "Ambiguous grouping key name."
            } else {
                "Ambiguous highlight output name."
            });
        }
        Ok(index)
    }

    fn binding_keys(&self, refs: &Value, columns: &[Value]) -> Result<(), String> {
        let mut keys = HashSet::new();
        for reference in list(refs) {
            let index = self
                .output_index(reference, true)
                .map_err(|e| format!("{reference}: {e}"))?;
            if !keys.insert(index) {
                return Err(format!("Repeated grouping key {reference}."));
            }
            match columns[index]["role"].as_str() {
                Some("column" | "groupingKey" | "rollupFlag" | "sortHelper") => {}
                Some("unknown") => {
                    return Err(format!(
                        "Cannot determine the role of grouping key {reference}. Supply a model schema or use a projection with classified keys."
                    ));
                }
                _ => {
                    return Err(format!(
                        "{reference} is not a grouping column or rollup flag."
                    ));
                }
            }
        }
        for (index, column) in columns.iter().enumerate() {
            if (matches!(column["role"].as_str(), Some("groupingKey" | "rollupFlag"))
                || column["isGroupingKey"] == true)
                && !keys.contains(&index)
            {
                return Err(format!(
                    "Missing grouping key {} at output index {index}.",
                    column["name"]
                ));
            }
        }
        Ok(())
    }

    pub(super) fn validate_outputs(&mut self, config: &Value, columns: &[Value], complete: bool) {
        let node = self.evaluate.unwrap_or(self.ast.root());
        if let Some(bindings) = config["bindings"].as_object() {
            for (id, binding) in bindings {
                let result = self
                    .binding_keys(&binding["groupingKeys"], columns)
                    .and_then(|()| {
                        self.select_highlights(&binding["highlightOutputs"])
                            .map_err(|e| {
                                format!(
                                    "highlightOutputs {}: {}",
                                    binding["highlightOutputs"], e.message
                                )
                            })
                    });
                if let Err(error) = result {
                    self.diagnostic(
                        "DAXR2025_QUERY_BINDING",
                        &format!("Binding '{id}': {error}"),
                        "Include all grouping keys and flags. Select distinct recalculable outputs; use ordinals for duplicate names.",
                        node, "error",
                    );
                }
            }
        }
        if let Some(expected) = config["expectedOutputs"].as_array() {
            let difference = if !complete {
                Some("Cannot verify expectedOutputs against an incomplete projection.".to_owned())
            } else {
                (0..expected.len().max(columns.len()))
                    .find(|&i| expected.get(i) != columns.get(i))
                    .map(|i| {
                        format!(
                            "expectedOutputs[{i}] differs: expected {}, found {}.",
                            expected.get(i).unwrap_or(&Value::Null),
                            columns.get(i).unwrap_or(&Value::Null)
                        )
                    })
            };
            if let Some(message) = difference {
                self.diagnostic(
                    "DAXR2025_QUERY_BINDING", &message,
                    "Compare outputColumns with the checked-in contract. Restore the projection or review and explicitly update expectedOutputs.",
                    node, "error",
                );
            }
        }
    }

    pub(super) fn select_highlights(&self, refs: &Value) -> Result<Vec<usize>, Refusal> {
        let invalid = |message| {
            Refusal::new(message)
            .hint("Set highlightOutputs to distinct measures or calculated outputs from outputColumns; supply a zero-based ordinal for duplicate names.")
        };
        if list(refs).is_empty() {
            return Err(invalid(
                "Active highlights require nonempty highlightOutputs.",
            ));
        }
        let mut selected = indexmap::IndexSet::new();
        for reference in list(refs) {
            let index = self.output_index(reference, false).map_err(invalid)?;
            let output = &self.highlight_outputs[index];
            if !selected.insert(index) {
                return Err(invalid("Repeated highlight output."));
            }
            if !output.supported {
                return Err(invalid(
                    "Highlight output is not a recalculable measure or expression.",
                ));
            }
        }
        Ok(selected.into_iter().collect())
    }

    pub(super) fn packet_output_names(&self, branch: Id) -> Vec<String> {
        let shape = self.shape(branch, 0, &mut HashMap::new());
        if !shape.complete {
            return vec![];
        }
        shape
            .columns
            .iter()
            .map(|column| key(column.name))
            .collect()
    }

    pub(super) fn packet_group_key(&self, input: Id, id: Id) -> bool {
        let Some((table, name)) = self.qualified(id) else {
            return false;
        };
        self.shape(input, 0, &mut HashMap::new())
            .columns
            .iter()
            .any(|c| {
                c.role == "groupingKey" && c.table.is_some_and(|t| eq(t, table)) && eq(c.name, name)
            })
    }

    fn shape<'a>(
        &'a self,
        expr: Id,
        depth: usize,
        cache: &mut HashMap<Id, Shape<'a>>,
    ) -> Shape<'a> {
        if depth >= 64 {
            return Shape::default();
        }
        let ast = &self.ast;
        let e = self.resolve_input(expr);
        if let Some(shape) = cache.get(&e) {
            return shape.clone();
        }
        if matches!(ast.kind(e), IdentifierName | QuotedName) && self.table_exists(ast.name(e)) {
            return Shape {
                base: Some(ast.name(e)),
                inherited_tables: HashSet::from([ast.name(e)]),
                ..Shape::default()
            };
        }
        if ast.kind(e) != CallExpression || ast.has_omitted_argument(e) {
            return Shape::default();
        }
        let args = ast.args(e);
        let kind = ast.function(e);
        let mut input = |id| self.shape(id, depth + 1, cache);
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
                    shape.grouping_keys_complete = true;
                    return shape;
                }
                return input(*arg);
            }
            ("CROSSJOIN", operands)
                if operands.len() >= 2
                    && operands
                        .iter()
                        .all(|&arg| self.card_projection(arg).is_some()) =>
            {
                for &operand in operands {
                    let side = input(operand);
                    shape.complete &= side.complete;
                    shape.columns.extend(side.columns);
                }
                projections = &[];
            }
            ("UNION", [first, others @ ..]) if !others.is_empty() => {
                // UNION takes names by position from its first operand, not
                // necessarily that operand's lineage or data types.
                shape = input(*first);
                shape.base = None;
                shape.grouping_keys_complete = false;
                for c in &mut shape.columns {
                    c.role = "unknown";
                    c.lineage = Lineage::Unknown;
                    c.expression = None;
                }
                if shape.complete {
                    for &other in others {
                        let side = input(other);
                        if side.complete && side.columns.len() == shape.columns.len() {
                            for (c, source) in shape.columns.iter_mut().zip(side.columns) {
                                c.merge_dependencies(source);
                            }
                        }
                    }
                }
                projections = &[];
            }
            (
                "NATURALLEFTOUTERJOIN" | "NATURALINNERJOIN" | "GENERATE" | "GENERATEALL",
                [left, right],
            ) => {
                // Keep visible names, not ordinals or lineage across the join.
                shape.complete = false;
                let left = input(*left);
                let mut right_shape = input(*right);
                if matches!(kind, "GENERATE" | "GENERATEALL") {
                    for column in &mut right_shape.columns {
                        let members = std::mem::take(&mut column.unresolved);
                        for member in members {
                            if ast.span(*right).contains(ast.span(member)) {
                                self.bind_member(column, member, Some(&left));
                            } else {
                                column.unresolved.insert(member);
                            }
                        }
                    }
                }
                for side in [left, right_shape] {
                    shape.inherited_tables.extend(side.inherited_tables);
                    for mut c in side.columns {
                        if kind.starts_with("NATURAL")
                            && let Some(shared) = shape
                                .columns
                                .iter_mut()
                                .find(|other| eq(c.name, other.name) && c.table == other.table)
                        {
                            shared.merge_dependencies(c);
                            continue;
                        }
                        c.role = "unknown";
                        c.lineage = Lineage::Unknown;
                        shape.columns.push(c);
                    }
                }
                projections = &[];
            }
            ("DATATABLE", [definitions @ .., _]) => {
                let (pairs, rest) = definitions.as_chunks::<2>();
                if !rest.is_empty() || pairs.iter().any(|p| !ast.is_label(p[0])) {
                    return Shape::default();
                }
                shape
                    .columns
                    .extend(pairs.iter().map(|p| Column::unknown(ast.name(p[0]))));
                projections = &[];
            }
            ("ROW", _) => {}
            ("SUMMARIZECOLUMNS", _) | ("SUMMARIZE" | "GROUPBY", [_, ..]) => {
                let mut unflagged_rollup = false;
                if kind != "SUMMARIZECOLUMNS" {
                    projections = &projections[1..];
                    shape.complete = kind == "SUMMARIZE";
                }
                let mut flags = vec![];
                while let [arg, rest @ ..] = projections {
                    if ast.is_label(*arg) {
                        break;
                    }
                    projections = rest;
                    let arg = ast.unwrap(*arg);
                    if matches!(
                        ast.function(arg),
                        "ROLLUPADDISSUBTOTAL" | "ROLLUPISSUBTOTAL"
                    ) {
                        // Level filters are not outputs. Only a group followed
                        // by its flag name contributes columns.
                        for pair in ast.args(arg).windows(2).filter(|p| ast.is_label(p[1])) {
                            self.add_grouping_keys(&mut shape, pair[0]);
                            flags.push(Column {
                                role: "rollupFlag",
                                ..Column::unknown(ast.name(pair[1]))
                            });
                        }
                    } else if ast.is_grouping_column(arg)
                        || ast.function(arg).starts_with("ROLLUP")
                        || kind != "SUMMARIZECOLUMNS" && ast.kind(arg) == BracketedName
                    {
                        unflagged_rollup |= ast.function(arg) == "ROLLUP";
                        self.add_grouping_keys(&mut shape, arg);
                    } else if kind != "SUMMARIZECOLUMNS" {
                        return Shape::default();
                    }
                }
                shape.grouping_keys_complete = !shape.columns.is_empty() && !unflagged_rollup;
                shape.columns.extend(flags);
            }
            ("SELECTCOLUMNS" | "ADDCOLUMNS", [table, rest @ ..]) => {
                shape = input(*table);
                projections = rest;
            }
            _ => return Shape::default(),
        }

        let grouped_input = matches!(kind, "SUMMARIZE" | "GROUPBY").then(|| input(args[0]));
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
            if kind == "SUMMARIZE" && ast.function(ast.unwrap(expr)) == "ISSUBTOTAL" {
                added.push(Column {
                    role: "rollupFlag",
                    ..Column::unknown(name)
                });
                continue;
            }
            let scope = matches!(kind, "SELECTCOLUMNS" | "ADDCOLUMNS").then_some(&shape);
            let mut c = self.projection(ast.unwrap(ast.without_ignore(ast.unwrap(expr))), scope);
            c.evaluations.insert(expr);
            for id in self
                .live_nodes(vec![expr])
                .filter(|&id| ast.is_unqualified_member(id))
            {
                if ast.span(expr).contains(ast.span(id)) {
                    self.bind_member(&mut c, id, scope.or(grouped_input.as_ref()));
                } else {
                    // Earlier VARs see the row at their declaration.
                    c.unresolved.insert(id);
                }
            }
            if kind == "GROUPBY" {
                c.role = "unknown";
                c.lineage = Lineage::Unknown;
            }
            // A rename retains the original calculation. Replaying its
            // materialized alias at a later projection would not reevaluate it.
            c.expression.get_or_insert(expr);
            c.name = name;
            c.table = table;
            added.push(c);
        }
        if kind == "SELECTCOLUMNS" {
            shape = Shape {
                columns: added,
                complete: true,
                ..Shape::default()
            };
        } else {
            shape.columns.extend(added);
        }
        cache.insert(e, shape.clone());
        shape
    }

    fn bind_member(&self, column: &mut Column<'_>, member: Id, scope: Option<&Shape<'_>>) {
        let mut matches = scope
            .into_iter()
            .flat_map(|s| &s.columns)
            .filter(|input| eq(input.name, self.ast.name(member)));
        if let Some(source) = matches.next() {
            if matches.next().is_none() {
                column.evaluations.extend(&source.evaluations);
                column.unresolved.extend(&source.unresolved);
            }
        } else if scope.is_none_or(|s| s.complete) || !self.model.schema.is_null() {
            column.unresolved.insert(member);
        }
    }

    fn add_grouping_keys<'a>(&'a self, shape: &mut Shape<'a>, arg: Id) {
        for key in self.ast.grouping_keys(arg) {
            if let Some(c) = self.group_column(key) {
                shape.columns.push(c);
            } else if self.ast.kind(key) == BracketedName {
                shape.columns.push(Column {
                    role: "groupingKey",
                    ..Column::unknown(self.ast.name(key))
                });
            } else {
                shape.complete = false;
            }
        }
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
            expression: None,
            evaluations: HashSet::new(),
            unresolved: HashSet::new(),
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
