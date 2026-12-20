using Semanticus.Dax.Syntax;

namespace DaxInteract.Core;

public sealed record RewriteDecision(string Code, string Role, SourceSpan Span, string Reason,
    string? Output = null, string? HighlightMode = null);

public sealed record RewriteExplanation(RewriteDecision[] Decisions)
{
    public string Summary => string.Join("\n", Decisions.Select(d =>
        $"{d.Span.Line}:{d.Span.Col} {d.Role}{(d.Output is null ? "" : $" ({d.Output})")}: {d.Reason}"));
}

// Per rewrite, never cached on the plan. Only fixed vocabulary belongs here:
// even a diagnostic message, function name or parameter name can contain user data.
internal sealed class RewriteTrace(Plan plan)
{
    private readonly List<RewriteDecision> decisions = [];
    internal string? Output { get; set; }

    internal void Analyze()
    {
        foreach (var diagnostic in plan.Analysis.Diagnostics)
        {
            if (diagnostic.Code == "DAXR3010_FILTER_RESET")
                decisions.Add(new("DAXR3010_FILTER_RESET", ResetRole(diagnostic.Span), diagnostic.Span,
                    "Authored reset may clear filter context. Check its scope."));
            else if (diagnostic.Code == "DAXR3001_SCHEMA_UNAVAILABLE")
                decisions.Add(new("DAXR3001_SCHEMA_UNAVAILABLE", "query", diagnostic.Span,
                    "No model schema; using syntax-only analysis."));
            else if (diagnostic is { Code: "DAXR2004_AMBIGUOUS_FILTER_TARGET", Severity: "error" })
                decisions.Add(new("DAXR2004_AMBIGUOUS_FILTER_TARGET", "variable", diagnostic.Span,
                    "Shadowed variable. Use unique variable names."));
        }
    }

    private string ResetRole(SourceSpan span)
    {
        var position = (span.Line - 1, span.Col - 1);
        Site? enclosing = null;
        foreach (var site in plan.Sites)
        {
            var range = site.Node.Span;
            if (enclosing is not null && enclosing.Node.Span.Length <= range.Length) continue;
            var start = plan.Tree.GetLinePosition(range.Start);
            var end = plan.Tree.GetLinePosition(range.End);
            if (position.CompareTo((start.Line, start.Character)) >= 0 && position.CompareTo((end.Line, end.Character)) < 0)
                enclosing = site;
        }
        return enclosing is null ? "filterReset" : Role(enclosing);
    }

    private string Role(Site site) => site.Kind switch
    {
        "scalar" => plan.GrainScalars.Contains(site.Node.Span.Start) ? "rowBound" : "scalarVariable",
        "SUMMARIZECOLUMNS" or "SUMMARIZE" or "GROUPBY" => "aggregation",
        "ranking" => "ranking",
        "ROW" or "ADDCOLUMNS" => "projection",
        _ => site.EnumeratedKey is null ? "table" : "enumeration"
    };

    internal void Add(string code, string role, SyntaxNode node, string reason) =>
        decisions.Add(new(code, role, plan.Location(node.Span), reason, Output));

    internal void Place(Site site)
    {
        var (code, reason) = site switch
        {
            { Forced: true } => ("filter.hint", "Selected by a filter-target hint."),
            { EnumeratedKey: not null } => ("filter.intersect", "Intersect the enumerated keys directly."),
            { Evaluates: true } => ("filter.evaluation", "This expression evaluates a measure, aggregate or calculation."),
            _ when plan.SyntaxTarget(site) => ("filter.syntax", "Apply at a syntax-only output target."),
            _ => ("filter.reachable", "The filter reaches a table used here.")
        };
        Add(code, Role(site), site.Node, reason);
    }

    internal void Strategy(string code, string mode, string reason) =>
        decisions.Add(new(code, "output", plan.Location(plan.Evaluate!.Expression.Span),
            $"Use {mode}. {reason}", HighlightMode: mode));

    internal void Ambiguous(SyntaxNode? node, string remedy) =>
        Add("DAXR2004_AMBIGUOUS_FILTER_TARGET", "filterTarget", node ?? plan.Evaluate!.Expression, remedy);

    internal RewriteExplanation Finish() => new(decisions.ToArray());
}
