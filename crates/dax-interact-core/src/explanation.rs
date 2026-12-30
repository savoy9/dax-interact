use crate::*;

// Per rewrite, never cached on the plan. Only fixed vocabulary belongs here:
// even a diagnostic message, function name or parameter name can contain user data.
pub(crate) struct RewriteTrace<'a> {
    plan: &'a Plan,
    decisions: Vec<Value>,
    pub output: Option<&'static str>,
}

impl<'a> RewriteTrace<'a> {
    pub fn new(plan: &'a Plan) -> Self {
        Self {
            plan,
            decisions: vec![],
            output: None,
        }
    }

    pub fn analyze(&mut self) {
        for diagnostic in list(&self.plan.analysis["diagnostics"]) {
            let code = diagnostic["code"].as_str().unwrap_or_default();
            let span = &diagnostic["span"];
            if code == "DAXR3010_FILTER_RESET" {
                self.push(
                    "DAXR3010_FILTER_RESET",
                    self.reset_role(span),
                    span.clone(),
                    "Authored reset may clear filter context. Check its scope.",
                    None,
                    None,
                );
            } else if code == "DAXR3001_SCHEMA_UNAVAILABLE" {
                self.push(
                    "DAXR3001_SCHEMA_UNAVAILABLE",
                    "query",
                    span.clone(),
                    "No model schema; using syntax-only analysis.",
                    None,
                    None,
                );
            } else if code == "DAXR2004_AMBIGUOUS_FILTER_TARGET"
                && diagnostic["severity"] == "error"
            {
                let shadowed = diagnostic["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("Shadowed VAR "));
                self.push(
                    "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                    if shadowed { "variable" } else { "filterTarget" },
                    span.clone(),
                    if shadowed { "Shadowed variable. Use unique variable names." } else { "Check that target selectors resolve to distinct authored table expressions." },
                    None,
                    None,
                );
            }
        }
    }

    fn reset_role(&self, span: &Value) -> &'static str {
        let pos = (
            span["line"].as_u64().unwrap_or(1) as u32,
            span["col"].as_u64().unwrap_or(1) as u32,
        );
        let mut enclosing: Option<&Site> = None;
        for site in &self.plan.sites {
            let range = self.plan.ast.span(site.node);
            if let Some(current) = enclosing {
                let cur = self.plan.ast.span(current.node);
                if cur.end - cur.start <= range.end - range.start {
                    continue;
                }
            }
            let start = self.plan.ast.position(range.start);
            let end = self.plan.ast.position(range.end);
            if pos >= start && pos < end {
                enclosing = Some(site);
            }
        }
        enclosing.map_or("filterReset", |site| self.role(site))
    }

    fn role(&self, site: &Site) -> &'static str {
        match site.kind.as_str() {
            "scalar" => {
                if self
                    .plan
                    .grain_scalars
                    .contains(&self.plan.ast.span(site.node).start)
                {
                    "rowBound"
                } else {
                    "scalarVariable"
                }
            }
            "SUMMARIZECOLUMNS" | "SUMMARIZE" | "GROUPBY" => "aggregation",
            "ranking" => "ranking",
            "enumeratedTable" => "enumeration",
            "ROW" | "ADDCOLUMNS" => "projection",
            _ => {
                if site.enumerated_key.is_none() {
                    "table"
                } else {
                    "enumeration"
                }
            }
        }
    }

    pub fn add(&mut self, code: &str, role: &str, node: Id, reason: &str) {
        let span = self.plan.ast.source_span(self.plan.ast.span(node));
        self.push(code, role, span, reason, self.output, None);
    }

    pub fn place(&mut self, site: &Site) {
        let (code, reason) = if site.forced {
            ("filter.hint", "Selected by a filter-target hint.")
        } else if site.enumerated_key.is_some() || site.kind == "enumeratedTable" {
            (
                "filter.intersect",
                "Intersect the enumerated keys directly.",
            )
        } else if site.evaluates {
            (
                "filter.evaluation",
                "This expression evaluates a measure, aggregate or calculation.",
            )
        } else if self.plan.syntax_target(site) {
            ("filter.syntax", "Apply at a syntax-only output target.")
        } else {
            ("filter.reachable", "The filter reaches a table used here.")
        };
        self.add(code, self.role(site), site.node, reason);
    }

    pub fn strategy(&mut self, code: &str, mode: &str, reason: &str) {
        let expr = self
            .plan
            .evaluate
            .and_then(|e| self.plan.ast.expr(e))
            .unwrap_or_else(|| self.plan.ast.root());
        let span = self.plan.ast.source_span(self.plan.ast.span(expr));
        self.push(
            code,
            "output",
            span,
            &format!("Use {mode}. {reason}"),
            None,
            Some(mode),
        );
    }

    pub fn ambiguous(&mut self, node: Option<Id>, remedy: &str) {
        let target = node
            .or_else(|| self.plan.evaluate.and_then(|e| self.plan.ast.expr(e)))
            .unwrap_or_else(|| self.plan.ast.root());
        self.add(
            "DAXR2004_AMBIGUOUS_FILTER_TARGET",
            "filterTarget",
            target,
            remedy,
        );
    }

    fn push(
        &mut self,
        code: &str,
        role: &str,
        span: Value,
        reason: &str,
        output: Option<&str>,
        highlight_mode: Option<&str>,
    ) {
        let mut entry = json!({
            "code": code,
            "role": role,
            "span": span,
            "reason": reason
        });
        if let Some(output) = output {
            entry["output"] = output.into();
        }
        if let Some(mode) = highlight_mode {
            entry["highlightMode"] = mode.into();
        }
        self.decisions.push(entry);
    }

    pub fn finish(&self) -> Value {
        let summary = self
            .decisions
            .iter()
            .map(|d| {
                let line = d["span"]["line"].as_u64().unwrap_or(1);
                let col = d["span"]["col"].as_u64().unwrap_or(1);
                let role = d["role"].as_str().unwrap_or_default();
                let reason = d["reason"].as_str().unwrap_or_default();
                if let Some(output) = d["output"].as_str() {
                    format!("{line}:{col} {role} ({output}): {reason}")
                } else {
                    format!("{line}:{col} {role}: {reason}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        json!({
            "decisions": self.decisions,
            "summary": summary
        })
    }
}
