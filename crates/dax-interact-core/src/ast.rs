use super::*;
use NodeKind::*;
use dax_core::{
    LineIndex, NodeId, OrderByItem as DaxOrderByItem, ParseArena, ParseOptions, ReferenceKind,
    SourceKind, TextSpan,
};

pub type Id = usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl From<TextSpan> for Span {
    fn from(s: TextSpan) -> Self {
        Self {
            start: s.start as usize,
            end: s.end() as usize,
        }
    }
}

impl Span {
    pub fn contains(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
}

pub(crate) fn node(id: Id) -> NodeId {
    NodeId::new(id as u32).unwrap()
}

pub fn parse_query(dax: &str) -> ParseArena {
    dax_core::parse(
        dax,
        ParseOptions {
            source_kind: SourceKind::Query,
            ..Default::default()
        },
    )
}

pub struct Ast {
    lines: LineIndex<'static>,
    pub tree: ParseArena,
    spans: Vec<Span>,
    names: HashMap<Id, String>,
    functions: HashMap<Id, String>,
    var_declarations: HashMap<Id, Option<Id>>,
    var_uses: HashMap<Id, Vec<Id>>,
    forward_uses: HashMap<Id, Vec<Id>>,
}

impl Ast {
    pub fn new(dax: String) -> Self {
        let tree = parse_query(&dax);
        let mut names = HashMap::new();
        let mut functions = HashMap::new();
        let mut var_declarations = HashMap::new();
        let mut var_uses: HashMap<Id, Vec<Id>> = HashMap::new();
        let mut forward_uses: HashMap<Id, Vec<Id>> = HashMap::new();

        let spans: Vec<Span> = (0..tree.nodes.len())
            .map(|i| {
                let id = node(i);
                let kind = tree.nodes[i].kind;
                if let Some(decl) = tree.declaration(id) {
                    if let Some(tok) = decl.name.token().or_else(|| {
                        decl.name
                            .node()
                            .and_then(|n| tree.descendant_tokens(n, false).next())
                    }) {
                        names.insert(i, tree.tokens[tok.index()].value_text(&dax).into_owned());
                    }
                } else if matches!(
                    kind,
                    IdentifierName | QuotedName | BracketedName | LiteralExpression | QualifiedName
                ) && let Some(tok) = tree.descendant_tokens(id, false).next()
                {
                    names.insert(i, tree.tokens[tok.index()].value_text(&dax).into_owned());
                }
                tree.trimmed_span(id).into()
            })
            .collect();

        for r in tree.references(&dax) {
            match r.kind {
                ReferenceKind::Function => {
                    if let Some(call) = tree.nodes[r.node.index()].parent {
                        functions.insert(call.index(), key(&r.name));
                    }
                }
                ReferenceKind::Variable if tree.nodes[r.node.index()].kind == IdentifierName => {
                    let ref_id = r.node.index();
                    let declaration = r.declaration.map(NodeId::index);
                    if let Some(decl_id) = declaration {
                        // DEFINE references count in either order, but only completed
                        // declarations can be followed without introducing cycles.
                        if spans[decl_id].end > spans[ref_id].start {
                            forward_uses.entry(decl_id).or_default().push(ref_id);
                            continue;
                        }
                        var_uses.entry(decl_id).or_default().push(ref_id);
                    }
                    // Duplicate DEFINE names are variables without a unique declaration.
                    var_declarations.insert(ref_id, declaration);
                }
                _ => {}
            }
        }

        let lines = LineIndex::from_string(dax);
        Self {
            lines,
            tree,
            names,
            functions,
            var_declarations,
            var_uses,
            forward_uses,
            spans,
        }
    }

    pub fn dax(&self) -> &str {
        self.lines.source()
    }

    pub fn root(&self) -> Id {
        self.tree.root().unwrap().index()
    }

    pub fn kind(&self, i: Id) -> NodeKind {
        self.tree.nodes[i].kind
    }

    pub fn parent(&self, i: Id) -> Option<Id> {
        self.tree.nodes[i].parent.map(NodeId::index)
    }

    pub fn span(&self, i: Id) -> Span {
        self.spans[i]
    }

    pub fn text(&self, i: Id) -> &str {
        let s = self.span(i);
        &self.dax()[s.start..s.end]
    }

    pub fn name(&self, i: Id) -> &str {
        self.names
            .get(&i)
            .map_or_else(|| self.text(i), String::as_str)
    }

    pub fn function(&self, i: Id) -> &str {
        self.functions.get(&i).map_or("", String::as_str)
    }

    pub fn is_variable(&self, i: Id) -> bool {
        self.var_declarations.contains_key(&i)
    }

    pub fn var_declaration(&self, i: Id) -> Option<Id> {
        self.var_declarations.get(&i).copied().flatten()
    }

    pub fn var_uses(&self, declaration: Id) -> &[Id] {
        self.var_uses.get(&declaration).map_or(&[], Vec::as_slice)
    }

    pub fn all_var_uses(&self, declaration: Id) -> impl Iterator<Item = Id> + '_ {
        self.var_uses(declaration)
            .iter()
            .chain(self.forward_uses.get(&declaration).into_iter().flatten())
            .copied()
    }

    pub fn total_var_uses(&self, declaration: Id) -> usize {
        self.var_uses(declaration).len() + self.forward_uses.get(&declaration).map_or(0, Vec::len)
    }

    pub fn children(&self, i: Id) -> Vec<Id> {
        self.tree
            .children(node(i))
            .iter()
            .filter_map(|c| c.node().map(NodeId::index))
            .collect()
    }

    pub fn child(&self, i: Id, k: NodeKind) -> Option<Id> {
        self.children(i).into_iter().find(|&c| self.kind(c) == k)
    }

    pub fn ancestors(&self, i: Id) -> Vec<Id> {
        self.tree.ancestors(node(i)).map(NodeId::index).collect()
    }

    pub fn descendants(&self, i: Id) -> Vec<Id> {
        self.tree
            .descendant_nodes(node(i), false)
            .map(NodeId::index)
            .collect()
    }

    pub fn args(&self, i: Id) -> Vec<Id> {
        self.tree.arguments(node(i)).map(NodeId::index).collect()
    }

    pub fn grouping_keys(&self, arg: Id) -> Vec<Id> {
        let arg = self.unwrap(arg);
        let groups = match self.function(arg) {
            "ROLLUP" => self.args(arg),
            "ROLLUPGROUP" => return self.args(arg).into_iter().map(|k| self.unwrap(k)).collect(),
            _ => return vec![arg],
        };
        let mut keys = Vec::new();
        for group in groups {
            let group = self.unwrap(group);
            if self.function(group) == "ROLLUPGROUP" {
                keys.extend(self.args(group).into_iter().map(|k| self.unwrap(k)));
            } else {
                keys.push(group);
            }
        }
        keys
    }

    pub fn argument_slot_count(&self, i: Id) -> usize {
        self.tree.argument_slots(node(i)).count()
    }

    pub fn has_omitted_argument(&self, i: Id) -> bool {
        self.tree.argument_slots(node(i)).any(|slot| slot.is_none())
    }

    pub fn delimiters(&self, i: Id) -> Option<(Span, Span)> {
        self.tree
            .delimiters(node(i))
            .map(|(open, close)| (open.into(), close.into()))
    }

    pub fn shadows_column(&self, table: &str, col: &str) -> bool {
        let Some(define) = self.child(self.root(), DefineSection) else {
            return false;
        };
        self.children(define)
            .into_iter()
            .any(|d| match self.kind(d) {
                TableDefinition => key(self.name(d)) == key(table),
                ColumnDefinition | MeasureDefinition => self
                    .children(d)
                    .first()
                    .and_then(|&q| self.qualified_name(q))
                    .is_some_and(|(t, c)| key(t) == key(table) && key(c) == key(col)),
                _ => false,
            })
    }

    pub fn qualified_name(&self, i: Id) -> Option<(&str, &str)> {
        let (table, member) = self.tree.qualified_name(node(i))?;
        Some((self.name(table.index()), self.name(member.index())))
    }

    // A variation is a grouping key, not a projection of its base column.
    pub fn is_grouping_column(&self, i: Id) -> bool {
        matches!(self.kind(i), QualifiedName | VariationExpression)
    }

    pub fn is_unqualified_member(&self, i: Id) -> bool {
        self.kind(i) == BracketedName && !self.parent(i).is_some_and(|p| self.is_grouping_column(p))
    }

    pub fn order_by_items(&self, i: Id) -> Vec<Id> {
        self.tree
            .order_by_items(node(i))
            .map(NodeId::index)
            .collect()
    }

    pub fn order_by_item(&self, i: Id) -> Option<DaxOrderByItem> {
        self.tree.order_by_item(node(i))
    }

    pub fn order_direction(&self, item: Id) -> &'static str {
        let Some(parsed) = self.order_by_item(item) else {
            return "ASC";
        };
        if let Some(tok) = parsed.direction_token {
            let text = self.tree.tokens[tok.index()].span.text(self.dax());
            if text.eq_ignore_ascii_case("DESC") {
                return "DESC";
            }
        }
        "ASC"
    }

    pub fn declarations(&self, i: Id) -> Vec<Id> {
        self.tree.declarations(node(i)).map(NodeId::index).collect()
    }

    pub fn expr(&self, i: Id) -> Option<Id> {
        let id = node(i);
        if let Some(ret) = self.tree.return_expression(id) {
            return Some(ret.index());
        }
        if let Some(decl) = self.tree.declaration(id) {
            return decl.initializer.map(NodeId::index);
        }
        if let Some(expr) = self.tree.expression(id) {
            return Some(expr.index());
        }
        self.children(i).first().copied()
    }

    pub fn unwrap(&self, mut i: Id) -> Id {
        while self.kind(i) == ParenthesizedExpression
            && let Some(inner) = self.expr(i)
        {
            i = inner;
        }
        i
    }

    pub fn is_label(&self, i: Id) -> bool {
        self.kind(i) == LiteralExpression && self.text(i).starts_with('"')
    }

    pub fn rollup_flags(&self, summary: Id) -> Vec<Id> {
        if self.function(summary) != "SUMMARIZECOLUMNS" {
            return vec![];
        }
        self.args(summary)
            .into_iter()
            .take_while(|&arg| !self.is_label(arg))
            .map(|arg| self.unwrap(arg))
            .filter(|&arg| self.function(arg) == "ROLLUPADDISSUBTOTAL")
            .flat_map(|arg| self.args(arg))
            .filter(|&arg| self.is_label(arg))
            .collect()
    }

    pub fn without_ignore(&self, i: Id) -> Id {
        if self.function(i) == "IGNORE"
            && let [v] = self.args(i)[..]
        {
            return v;
        }
        i
    }

    pub fn projections(&self, i: Id) -> Vec<Projection> {
        let args = self.args(i);
        if self.function(i) == "SELECTCOLUMNS" {
            let mut result = vec![];
            let mut columns = args.into_iter().skip(1);
            while let Some(name) = columns.next() {
                let expression = if self.is_label(name) {
                    let Some(value) = columns.next() else { break };
                    value
                } else if self.kind(name) == BracketedName {
                    // An implicit extension keeps its input alias. Qualified
                    // columns, in contrast, are not extension aliases.
                    name
                } else {
                    continue;
                };
                result.push(Projection {
                    alias: self.name(name).to_owned(),
                    expression,
                });
            }
            return result;
        }
        let start = args
            .iter()
            .position(|&a| self.is_label(a))
            .unwrap_or(args.len());
        args[start..]
            .as_chunks::<2>()
            .0
            .iter()
            .take_while(|p| self.is_label(p[0]))
            .map(|p| Projection {
                alias: self.name(p[0]).to_owned(),
                expression: p[1],
            })
            .collect()
    }

    pub fn comments(&self, i: Id) -> Vec<&str> {
        let dax = self.dax();
        self.tree
            .preceding_comments(node(i), dax)
            .map(|t| t.span.text(dax))
            .collect()
    }

    pub fn errors(&self) -> Vec<(Span, &'static str)> {
        self.tree
            .diagnostics()
            .map(|d| (d.span.into(), d.code.default_message()))
            .collect()
    }

    pub fn position(&self, byte: usize) -> (u32, u32) {
        self.lines.position(byte as u32).unwrap_or((1, 1))
    }

    pub fn source_span(&self, s: Span) -> Value {
        let (line, col) = self.position(s.start);
        let length = self.dax()[s.start..s.end].encode_utf16().count();
        json!({ "line": line, "col": col, "length": length })
    }
}
