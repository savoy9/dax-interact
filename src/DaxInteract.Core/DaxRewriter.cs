using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using Semanticus.Dax.Syntax;
using Semanticus.Dax.Text;
using Call = Semanticus.Dax.Syntax.CallExpressionSyntax;
using static Semanticus.Dax.Syntax.DaxSyntaxFacts;

namespace DaxInteract.Core;

public sealed class PreparedQueryRegistry
{
    private readonly SortedDictionary<int, Plan> plans = new();
    private readonly int capacity;
    private int next;

    public PreparedQueryRegistry(int maxEntries = 256)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(maxEntries);
        capacity = maxEntries;
    }

    public PreparedQuery PrepareQuery(string dax, QueryConfig? config = null, ModelSchema? schema = null)
    {
        ArgumentNullException.ThrowIfNull(dax);
        var start = Stopwatch.GetTimestamp();
        var plan = new Plan(dax, config, schema);
        int handle;
        lock (plans)
        {
            if (plans.Count == capacity) plans.Remove(plans.First().Key);
            handle = checked(++next);
            plans.Add(handle, plan);
        }
        double ms = Stopwatch.GetElapsedTime(start).TotalMilliseconds;
        return new(handle, plan.Analysis, new(ms, 0, ms));
    }

    public bool Release(int handle)
    {
        lock (plans) return plans.Remove(handle);
    }

    public RewriteResult RewritePrepared(int handle, InteractionRequest interaction)
    {
        ArgumentNullException.ThrowIfNull(interaction);
        Plan? plan;
        lock (plans) plans.TryGetValue(handle, out plan);
        return plan is not null ? DaxRewriter.Run(plan, interaction) :
            new("refused", null, null, new(null, false, [], 0),
                [new("DAXR1003_HANDLE", "error", new(1, 1, 0), "Unknown handle.", "Prepare the query first.")], new(0, 0, 0));
    }
}

public static class DaxRewriter
{
    public static RewriteResult Rewrite(string dax, InteractionRequest request, ModelSchema? schema = null)
    {
        ArgumentNullException.ThrowIfNull(request);
        var registry = new PreparedQueryRegistry();
        var prepared = registry.PrepareQuery(dax, request.Config, schema);
        var result = registry.RewritePrepared(prepared.Handle, request with { Config = null });
        double ms = prepared.Metrics.PrepareMs;
        return result with { Metrics = new(ms, result.Metrics.RewriteMs, ms + result.Metrics.RewriteMs) };
    }

    internal static RewriteResult Run(Plan plan, InteractionRequest request)
    {
        var start = Stopwatch.GetTimestamp();
        var diagnostics = plan.Analysis.Diagnostics.ToList();
        var trace = request.Explain ? new RewriteTrace(plan) : null;
        trace?.Analyze();
        var compiler = new Filters(plan.Model);
        string? mode = null;
        bool degraded = plan.Model.Schema is null;
        int sites = 0;
        string? hash = null;
        RewriteResult Result(string? dax = null, string? highlight = null)
        {
            double ms = Stopwatch.GetElapsedTime(start).TotalMilliseconds;
            return new(dax is null ? "refused" : degraded ? "degraded" : "ok", dax, highlight,
                new(mode, plan.Model.Schema is not null, plan.Parameters.Select(p => p.Operand.ToString())
                    .Distinct(Names.Comparer).Order(StringComparer.Ordinal).ToArray(), sites),
                diagnostics.ToArray(), new(0, ms, ms), dax is null ? null : hash)
            { Explanation = trace?.Finish() };
        }
        if (diagnostics.Any(d => d.Severity == "error")) return Result();
        try
        {
            if (request.Config is not null) throw new Refusal("Supply config only at preparation.", "DAXR2021_BINDING");
            var filters = compiler.CompileAll(request.Filters);
            var highlights = compiler.CompileAll(request.Highlights);
            if (highlights.Any(f => f.Predicate.Mode != "keepFilters" || f.Predicate.Parameter is not null))
                throw new Refusal("Highlights require intersecting predicates, not bindings.");
            if (highlights.Length > 0)
            {
                mode = request.HighlightMode;
                if (mode == "auto")
                {
                    if (request.BaselineCached && plan.Tops.Count == 0)
                    {
                        mode = "highlightOnly";
                        trace?.Strategy("highlight.cached", mode, "Unranked output has a cached baseline.");
                    }
                    else if (plan.Analysis.Capabilities.SingleQueryHighlight)
                    {
                        mode = "singleQuery";
                        trace?.Strategy("highlight.paired", mode, "Direct measure projections can be paired.");
                    }
                    else
                    {
                        mode = request.BaselineCached ? "highlightOnly" : "dualQuery";
                        degraded = true;
                        trace?.Strategy("DAXR3012_HIGHLIGHT_FALLBACK", mode, plan.Model.Schema is null
                            ? "Pairing requires a model schema." : "No safe paired measure projection.");
                        diagnostics.Add(plan.Report("DAXR3012_HIGHLIGHT_FALLBACK", $"Using {mode}.",
                            "Expose direct measure projections for singleQuery.", plan.Evaluate!.Expression.Span, "warning"));
                    }
                }
                if (mode == "singleQuery" && !plan.Analysis.Capabilities.SingleQueryHighlight)
                {
                    trace?.Add("DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT", "output", plan.Evaluate!.Expression,
                        "Cannot pair measures for singleQuery. Request auto or dualQuery instead.");
                    throw new Refusal("Cannot synthesize paired measures.", "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT",
                        plan.Output, "Use auto or dualQuery.");
                }
                if (mode is not ("singleQuery" or "highlightOnly" or "dualQuery"))
                    throw new Refusal("Unknown highlight mode.");
                if (request.HighlightMode != "auto")
                    trace?.Strategy("highlight.explicit", mode, "Requested explicitly.");
            }
            (Writer Writer, DaxSyntaxTree Tree) Build(bool subset)
            {
                if (trace is not null) trace.Output = mode == "dualQuery" && subset ? "highlightDax" : "dax";
                var writer = new Writer(plan, request, trace);
                var remaining = writer.Bind(filters);
                writer.Inject(remaining, subset ? highlights : []);
                if (mode == "singleQuery") writer.Pair(highlights);
                writer.Sort();
                sites += writer.Injected;
                return (writer, writer.Render());
            }
            var first = Build(mode == "highlightOnly");
            var second = mode == "dualQuery" ? Build(true) : default;
            string state = first.Tree.Text.Text;
            if (second.Tree is not null) state = $"{state.Length}:{state}{second.Tree.Text.Text}";
            hash = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(state)));
            if (request.StartAt is { } cursor && cursor.StateHash != hash)
                diagnostics.Add(plan.Report("DAXR3030_STALE_CURSOR", "Dropped stale cursor.",
                    "Restart from the first page.", plan.Evaluate!.Span, "info"));

            string Emit((Writer Writer, DaxSyntaxTree Tree) query)
            {
                var parsed = request.StartAt is { } page && page.StateHash == hash
                    ? query.Writer.WithCursor(page) : query.Tree;
                if (parsed.GetDiagnostics().Count != 0 || parsed.Root is not QueryCompilationUnitSyntax { Statements.Count: 1 } ||
                    parsed.Text.Text.Contains('@') &&
                    parsed.Root.DescendantNodes().OfType<PrefixUnaryExpressionSyntax>().Any(p => p.OperatorToken.Text == "@"))
                    throw new Refusal("Rewritten query failed syntax validation.", "DAXR2099_OUTPUT", plan.Evaluate);
                if (plan.Evaluate!.StartAt is not null && request.StartAt is null &&
                    request.OrderBy is not { Length: > 0 } && filters.Length == 0 && highlights.Length == 0 &&
                    plan.Parameters.Count == 0) return plan.Dax;
                return parsed.Text.Text;
            }
            return Result(Emit(first), second.Tree is not null ? Emit(second) : null);
        }
        catch (Refusal e)
        {
            diagnostics.Add(e.Diagnostic(plan));
            return Result();
        }
    }
}

// Edits use original AST coordinates. Nested wrappers and sibling insertions share
// a single ordered emission pass; overlapping replacements are never guessed.
internal sealed partial class Writer(Plan plan, InteractionRequest request, RewriteTrace? trace)
{
    private readonly List<(int Start, int End, string Text)> edits = [];
    private readonly List<string> definitions = [];
    private readonly Dictionary<string, string> hoisted = new(StringComparer.Ordinal);
    private readonly HashSet<int> intersected = [];
    private readonly List<string> rankingFilters = [];
    private readonly HashSet<string> pendingRankingFilters = new(StringComparer.Ordinal);
    private readonly Dictionary<int, List<(Site Site, Predicate Predicate, string Text)>> deferredRankVars = [];
    internal int Injected { get; private set; }
    private void Insert(int position, string text) => edits.Add((position, position, text));
    private void Replace(SyntaxNode n, string text) => edits.Add((n.Span.Start, n.Span.End, text));

    internal DaxSyntaxTree Render() => plan.Tree.WithChanges(Changes(plan.Tree.Root.FullSpan));

    private IEnumerable<TextChange> Changes(TextSpan span, bool expression = false)
    {
        int pos = span.Start;
        foreach (var group in edits.Where(e => span.Start <= e.Start && e.End <= span.End &&
            (!expression || e.Start < span.End))
            .GroupBy(e => e.Start).OrderBy(g => g.Key))
        {
            if (group.Key < pos || group.Count(e => e.End > e.Start) > 1)
                throw AmbiguousTarget("Conflicting rewrite sites.", null, "Correct the interaction or bind an explicit parameter.");
            pos = group.Max(e => e.End);
            yield return new(new(group.Key, pos - group.Key), string.Concat(group.OrderBy(e => e.End).Select(e => e.Text)));
        }
    }

    private string RenderExpression(ExpressionSyntax expression)
    {
        var span = expression.Span;
        var text = new StringBuilder();
        int pos = span.Start;
        foreach (var change in Changes(span, expression: true))
        {
            text.Append(plan.Dax, pos, change.Span.Start - pos).Append(change.NewText);
            pos = change.Span.End;
        }
        return text.Append(plan.Dax, pos, span.End - pos).ToString();
    }

    private string Hoist(Filter f, bool highlight)
    {
        if (hoisted.TryGetValue(f.Expression, out var existing)) return existing;
        string prefix = highlight ? "__ix_hl" : "__ix_f";
        int suffix = 1;
        string name;
        do name = prefix + suffix++;
        while (plan.Dax.Contains(name, StringComparison.OrdinalIgnoreCase) || hoisted.ContainsValue(name));
        definitions.Add($"VAR {name} = {f.Expression}\n");
        hoisted.Add(f.Expression, name);
        return name;
    }

    private Refusal AmbiguousTarget(string message, SyntaxNode? node, string hint)
    {
        trace?.Ambiguous(node, $"{message} {hint}");
        return new(message, "DAXR2004_AMBIGUOUS_FILTER_TARGET", node, hint);
    }

    private Refusal MissingTarget() => AmbiguousTarget("No unambiguous target for filter.",
        plan.Output, "Add a filterSlot or filter-target hint.");

    internal void Inject(Filter[] filters, Filter[] highlights)
    {
        var applications = new Dictionary<Site, List<string>>();
        foreach (var (filter, highlight) in filters.Select(f => (f, false)).Concat(highlights.Select(f => (f, true))))
        {
            var p = filter.Predicate;
            if (p.Mode == "replace" || p.Parameter is not null)
                throw new Refusal("Replacement or named predicate requires a matching parameter with a default.");
            bool forced = plan.Sites.Any(s => s.Forced);
            IEnumerable<Site> sites = request.OrderBy?.Length > 0 ? plan.DynamicSortSites : plan.Sites;
            var targets = sites.Where(s => forced ? s.Forced : s.Evaluates || plan.SyntaxTarget(s) ||
                p.Fields.Any(f => s.Tables.Any(t => plan.Model.Reaches(f.Table, t)))).ToArray();
            if (p.Mode == "nonVisual") targets = targets.Where(t => t.Kind == "SUMMARIZECOLUMNS").ToArray();
            if (highlight)
            {
                var affectedGrain = sites.Where(t => (t.Kind == "scalar" && plan.GrainScalars.Contains(t.Node.Span.Start) ||
                    plan.GrainTableSpans.Any(span => span.Start <= t.Node.Span.Start && t.Node.Span.End <= span.End)) &&
                    (t.Evaluates || plan.Model.Schema is null || p.Fields.Any(f => t.Tables.Any(table => plan.Model.Reaches(f.Table, table)))))
                    .Select(t => t.Node.Span).ToArray();
                if (affectedGrain.Any(span => plan.SharedBoundScalars.Contains(span.Start)))
                    throw AmbiguousTarget("Highlight would change a bound shared with the output.",
                        plan.Output, "Use separate VARs for the bound and the projected value.");
                targets = targets.Where(t => (t.Kind != "scalar" || !plan.GrainScalars.Contains(t.Node.Span.Start)) &&
                    !plan.GrainTableSpans.Any(span => span.Start <= t.Node.Span.Start && t.Node.Span.End <= span.End)).ToArray();
                foreach (var target in targets)
                {
                    if (plan.SharedTopCountTables.Any(span => span.Start <= target.Node.Span.Start && target.Node.Span.End <= span.End))
                        throw AmbiguousTarget("Highlight would alter a table shared with the TOPN count.",
                            target.Node, "Use a separate table VAR for the TOPN count.");
                    if (plan.InlineTopCounts.Any(count => target.Node.Span.Start <= count.Span.Start && count.Span.End <= target.Node.Span.End &&
                        (count.Evaluates || plan.Model.Schema is null || p.Fields.Any(f => count.Tables.Any(t => plan.Model.Reaches(f.Table, t))))))
                        throw AmbiguousTarget("Highlight would alter an inline TOPN count expression.",
                            target.Node, "Extract the TOPN count into a query-level VAR.");
                    bool Enclosed(TextSpan span) => target.Node.Span.Start <= span.Start && span.End <= target.Node.Span.End;
                    if (plan.SharedTopCountTables.Any(Enclosed) || affectedGrain.Any(Enclosed))
                        throw AmbiguousTarget("Highlight would change the inputs that determine the result rows.",
                            target.Node, "Extract the row selection inputs into query-level VARs.");
                }
            }
            // Filtering only a scalar or sort expression cannot narrow the enumerated output.
            if (!forced && sites.Any(s => s.EnumeratedKey is not null && !targets.Contains(s)))
                throw MissingTarget();
            if (targets.Length == 0 || !forced && plan.Analysis.Diagnostics.Any(d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET"))
                throw MissingTarget();
            string expr = targets.Length > 1 || highlight || p.Kind != "set" || p.Values?.Length > 1 || p.Fields.Length > 1
                ? Hoist(filter, highlight) : filter.Expression;
            bool canRank = request.OrderBy?.Length > 0 && p.Mode == "keepFilters";
            string appliedFilter = filter.Apply(expr);
            if (canRank) rankingFilters.Add(appliedFilter);
            bool applied = false;
            foreach (var target in targets)
            {
                if (target.Kind == "ranking" && request.OrderBy?.Length > 0 && plan.OutputRanks.ContainsKey(target.Node.Span.Start)) continue;
                if (request.OrderBy?.Length > 0 && plan.RankOnlyOwners.TryGetValue(target.Node.Span.Start, out var owner))
                {
                    if (!deferredRankVars.TryGetValue(owner, out var pending))
                        deferredRankVars[owner] = pending = [];
                    pending.Add((target, p, appliedFilter));
                    continue;
                }
                applied = true;
                AddApplication(applications, target, p, target.EnumeratedKey is null ? appliedFilter : expr);
            }
            if (!applied)
            {
                if (!canRank) throw MissingTarget();
                pendingRankingFilters.Add(appliedFilter);
            }
        }
        ApplyFilters(applications);
    }

    private void AddApplication(Dictionary<Site, List<string>> applications, Site target, Predicate predicate, string text)
    {
        if (target.EnumeratedKey is { } key && (predicate.Fields is not [var field] || !key.Matches(field)))
            throw MissingTarget();
        if (target.Kind is "SUMMARIZECOLUMNS" or "ADDMISSINGITEMS" && predicate.Mode == "keepFilters")
            IntersectCluster((Call)target.Node, predicate.Fields);
        if (!applications.TryGetValue(target, out var args)) applications[target] = args = [];
        args.Add(text);
    }

    private void ApplyFilters(Dictionary<Site, List<string>> applications)
    {
        foreach (var (site, args) in applications)
        {
            Injected++;
            trace?.Place(site);
            if (site.EnumeratedKey is not null)
            {
                // ALL clears outer context. INTERSECT keeps the lineage of its first argument.
                foreach (var filter in args)
                {
                    Insert(site.Node.Span.Start, "INTERSECT(");
                    Insert(site.Node.Span.End, ", " + filter + ")");
                }
                continue;
            }
            string text = string.Join(", ", args);
            if (site.Node is Call call && site.Kind is "SUMMARIZECOLUMNS" or "CALCULATETABLE" or "ADDMISSINGITEMS")
            {
                var first = site.Kind == "SUMMARIZECOLUMNS" ? call.Args().FirstOrDefault(a => a.IsLabel()) : null;
                if (first is not null) Insert(first.Span.Start, text + ", ");
                else Insert(call.ArgumentList.CloseParenToken.Span.Start, ", " + text);
            }
            else
            {
                Insert(site.Node.Span.Start, site.Kind is "scalar" or "ranking" ? "CALCULATE(" : "CALCULATETABLE(");
                Insert(site.Node.Span.End, ", " + text + ")");
            }
        }
    }

    private void IntersectCluster(Call call, Field[] fields)
    {
        var args = call.Args().TakeWhile(a => !a.IsLabel());
        if (call.Function() == "ADDMISSINGITEMS") args = args.SkipWhile(a => a is QualifiedNameSyntax).Skip(1);
        foreach (var arg in args)
        {
            var unwrapped = Plan.Unwrap(arg);
            if (unwrapped is QualifiedNameSyntax || removed.TryGetValue(call, out var indexes) &&
                indexes.Contains(Array.FindIndex(call.Args(), a => a.Span == arg.Span))) continue;
            var target = unwrapped is Call nonvisual && nonvisual.Function() == "NONVISUAL" && nonvisual.Args().Length == 1 ? nonvisual.Args()[0] : arg;
            var expression = Plan.Unwrap(target);
            if (expression is Call keep && keep.Function() is "KEEPFILTERS" or "ROLLUPADDISSUBTOTAL"
                or "ROLLUP" or "ROLLUPGROUP" or "ROLLUPISSUBTOTAL") continue;
            HashSet<string> seen = new(Names.Comparer);
            while (expression is IdentifierNameSyntax id && seen.Add(id.ValueText) && plan.Variables.TryGetValue(id.ValueText, out var v))
                expression = Plan.Unwrap(v.Expression);
            if (!plan.Tables(expression).Any(t => fields.Any(f => Names.Equal(f.Table, t))) ||
                !intersected.Add(target.Span.Start)) continue;
            if (call.Ancestors().OfType<Call>().Any(c => c.Function() is "CALCULATE" or "CALCULATETABLE"))
                throw new Refusal("Cannot safely change nested overriding filter.", node: target);
            Insert(target.Span.Start, "KEEPFILTERS(");
            Insert(target.Span.End, ")");
        }
    }

    internal void Pair(Filter[] highlights)
    {
        string args = string.Join(", ", highlights.Select(h => h.Apply(Hoist(h, true))));
        var pairs = new StringBuilder();
        foreach (var p in plan.Highlights)
        {
            bool ignore = plan.HighlightSite!.Function() == "SUMMARIZECOLUMNS";
            var expr = RenderExpression(p.Expression.WithoutIgnore());
            string calculation = $"CALCULATE({expr}, {args})";
            pairs.Append(", ").Append(QuoteStringLiteral("__hl_" + p.Alias)).Append(", ")
                .Append(ignore ? $"IGNORE({calculation})" : calculation);
        }
        Insert(plan.HighlightSite!.ArgumentList.CloseParenToken.Span.Start, pairs.ToString());
        trace?.Add("highlight.projection", "projection", plan.HighlightSite, "Add paired measures at this projection.");
        Injected++;
    }

    private void Define()
    {
        var root = (QueryCompilationUnitSyntax)plan.Tree.Root;
        if (definitions.Count == 0)
        {
            if (root.DefineSection is { } empty && empty.Definitions.All(d => declarations.Contains(d.Span.Start)))
                edits.Add((empty.DefineKeyword.Span.Start, empty.DefineKeyword.Span.End, ""));
            return;
        }
        if (root.DefineSection is { } section) Insert(section.DefineKeyword.Span.End, "\n" + string.Concat(definitions));
        else Insert(plan.Evaluate!.Span.Start, "DEFINE\n" + string.Concat(definitions));
    }
}
