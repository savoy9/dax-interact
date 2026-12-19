using System.Collections.Concurrent;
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
    private readonly ConcurrentDictionary<int, Plan> plans = new();
    private int next;

    public PreparedQuery PrepareQuery(string dax, QueryConfig? config = null, ModelSchema? schema = null)
    {
        var start = Stopwatch.GetTimestamp();
        var plan = new Plan(dax, config, schema);
        int handle = Interlocked.Increment(ref next);
        plans[handle] = plan;
        double ms = Stopwatch.GetElapsedTime(start).TotalMilliseconds;
        return new(handle, plan.Analysis, new(ms, 0, ms));
    }

    public bool Release(int handle) => plans.TryRemove(handle, out _);

    public RewriteResult RewritePrepared(int handle, InteractionRequest interaction) =>
        plans.TryGetValue(handle, out var plan) ? DaxRewriter.Run(plan, interaction) :
            new("refused", null, null, new(null, false, [], 0),
                [new("DAXR1003_HANDLE", "error", new(1, 1, 0), "Unknown handle.", "Prepare the query first.")], new(0, 0, 0));
}

public static class DaxRewriter
{
    public static RewriteResult Rewrite(string dax, InteractionRequest request, ModelSchema? schema = null)
    {
        var registry = new PreparedQueryRegistry();
        var prepared = registry.PrepareQuery(dax, request.Config, schema);
        var result = registry.RewritePrepared(prepared.Handle, request);
        double ms = prepared.Metrics.PrepareMs;
        return result with { Metrics = new(ms, result.Metrics.RewriteMs, ms + result.Metrics.RewriteMs) };
    }

    internal static RewriteResult Run(Plan plan, InteractionRequest request)
    {
        var start = Stopwatch.GetTimestamp();
        var diagnostics = plan.Analysis.Diagnostics.ToList();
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
                diagnostics.ToArray(), new(0, ms, ms), dax is null ? null : hash);
        }
        if (diagnostics.Any(d => d.Severity == "error")) return Result();
        try
        {
            var filters = compiler.CompileAll(request.Filters);
            var highlights = compiler.CompileAll(request.Highlights);
            if (highlights.Any(f => f.Predicate.Mode != "keepFilters" || f.Predicate.Parameter is not null))
                throw new Refusal("Highlights require intersecting predicates, not bindings.");
            if (highlights.Length > 0)
            {
                mode = request.HighlightMode;
                if (mode == "auto")
                {
                    if (request.BaselineCached && plan.Tops.Count == 0) mode = "highlightOnly";
                    else if (plan.Analysis.Capabilities.SingleQueryHighlight) mode = "singleQuery";
                    else
                    {
                        mode = request.BaselineCached ? "highlightOnly" : "dualQuery";
                        degraded = true;
                        diagnostics.Add(plan.Report("DAXR3012_HIGHLIGHT_FALLBACK", $"Using {mode}.",
                            "Expose direct measure projections for singleQuery.", plan.Evaluate!.Expression.Span, "warning"));
                    }
                }
                if (mode == "singleQuery" && !plan.Analysis.Capabilities.SingleQueryHighlight)
                    throw new Refusal("Cannot synthesize paired measures.", "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT",
                        plan.Output, "Use auto or dualQuery.");
                if (mode is not ("singleQuery" or "highlightOnly" or "dualQuery"))
                    throw new Refusal("Unknown highlight mode.");
            }
            string Emit(bool subset)
            {
                var writer = new Writer(plan, request);
                var remaining = writer.Bind(filters);
                writer.Inject(remaining, subset ? highlights : []);
                if (mode == "singleQuery") writer.Pair(highlights);
                writer.Sort();
                var parsed = writer.Render();
                string state = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(parsed.Text.Text)));
                hash ??= state;
                if (request.StartAt is { } cursor)
                {
                    if (cursor.StateHash == hash) parsed = writer.WithCursor(cursor);
                    else if (!subset || mode == "highlightOnly")
                        diagnostics.Add(plan.Report("DAXR3030_STALE_CURSOR", "Dropped stale cursor.",
                            "Restart from the first page.", plan.Evaluate!.Span, "info"));
                }
                if (parsed.GetDiagnostics().Count != 0 || parsed.Root is not QueryCompilationUnitSyntax { Statements.Count: 1 } ||
                    parsed.Root.DescendantNodes().OfType<PrefixUnaryExpressionSyntax>().Any(p => p.OperatorToken.Text == "@"))
                    throw new Refusal("Rewritten query failed syntax validation.", "DAXR2099_OUTPUT", plan.Evaluate);
                sites += writer.Injected;
                return parsed.Text.Text;
            }
            return Result(Emit(mode == "highlightOnly"), mode == "dualQuery" ? Emit(true) : null);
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
internal sealed partial class Writer(Plan plan, InteractionRequest request)
{
    private readonly List<(int Start, int End, string Text)> edits = [];
    private readonly List<string> definitions = [];
    private readonly Dictionary<string, string> hoisted = new(StringComparer.Ordinal);
    internal int Injected { get; private set; }
    private void Insert(int position, string text) => edits.Add((position, position, text));
    private void Replace(SyntaxNode n, string text) => edits.Add((n.Span.Start, n.Span.End, text));

    internal DaxSyntaxTree Render()
    {
        List<TextChange> changes = [];
        int pos = 0;
        foreach (var group in edits.GroupBy(e => e.Start).OrderBy(g => g.Key))
        {
            if (group.Key < pos || group.Count(e => e.End > e.Start) > 1)
                throw new Refusal("Conflicting rewrite sites.", "DAXR2004_AMBIGUOUS_FILTER_TARGET");
            pos = group.Max(e => e.End);
            changes.Add(new(new(group.Key, pos - group.Key), string.Concat(group.OrderBy(e => e.End).Select(e => e.Text))));
        }
        return plan.Tree.WithChanges(changes);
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

    internal void Inject(Filter[] filters, Filter[] highlights)
    {
        var applications = new Dictionary<Site, List<string>>();
        foreach (var filter in filters.Concat(highlights))
        {
            var p = filter.Predicate;
            if (p.Mode == "replace" || p.Parameter is not null)
                throw new Refusal("Replacement or named predicate requires a matching parameter with a default.");
            bool forced = plan.Sites.Any(s => s.Forced);
            var targets = plan.Sites.Where(s => forced ? s.Forced : s.Evaluates ||
                plan.Model.Schema is null && s.Node == plan.Output && s.Kind == "SUMMARIZECOLUMNS" ||
                p.Fields.Any(f => s.Tables.Any(t => plan.Model.Reaches(f.Table, t)))).ToArray();
            if (p.Mode == "nonVisual") targets = targets.Where(t => t.Kind == "SUMMARIZECOLUMNS").ToArray();
            if (targets.Length == 0 || !forced && plan.Analysis.Diagnostics.Any(d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET"))
                throw new Refusal("No unambiguous target for filter.", "DAXR2004_AMBIGUOUS_FILTER_TARGET",
                    plan.Output, "Add a filterSlot or filter-target hint.");
            bool highlight = highlights.Contains(filter);
            string expr = targets.Length > 1 || highlight || p.Kind != "set" || p.Values?.Length > 1 || p.Fields.Length > 1
                ? Hoist(filter, highlight) : filter.Expression;
            foreach (var target in targets)
            {
                if (!applications.TryGetValue(target, out var args)) applications[target] = args = [];
                args.Add(filter.Apply(expr));
            }
        }
        foreach (var (site, args) in applications)
        {
            Injected++;
            string text = string.Join(", ", args);
            if (site.Node is Call call && site.Kind is "SUMMARIZECOLUMNS" or "CALCULATETABLE")
            {
                var first = site.Kind == "SUMMARIZECOLUMNS" ? call.Args().FirstOrDefault(a => a.IsLabel()) : null;
                if (first is not null) Insert(first.Span.Start, text + ", ");
                else Insert(call.ArgumentList.CloseParenToken.Span.Start, ", " + text);
            }
            else
            {
                Insert(site.Node.Span.Start, site.Kind == "scalar" ? "CALCULATE(" : "CALCULATETABLE(");
                Insert(site.Node.Span.End, ", " + text + ")");
            }
        }
    }

    internal void Pair(Filter[] highlights)
    {
        string args = string.Join(", ", highlights.Select(h => h.Apply(Hoist(h, true))));
        var pairs = new StringBuilder();
        foreach (var p in plan.Highlights)
        {
            bool ignore = p.Expression is Call;
            var expr = ignore ? ((Call)p.Expression).Args()[0] : p.Expression;
            string calculation = $"CALCULATE({expr}, {args})";
            pairs.Append(", ").Append(QuoteStringLiteral("__hl_" + p.Alias)).Append(", ")
                .Append(ignore ? $"IGNORE({calculation})" : calculation);
        }
        Insert(plan.HighlightSite!.ArgumentList.CloseParenToken.Span.Start, pairs.ToString());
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
