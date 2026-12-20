using Semanticus.Dax.Syntax;
using Semanticus.Dax.Text;
using Call = Semanticus.Dax.Syntax.CallExpressionSyntax;

namespace DaxInteract.Core;

public static class QueryLinter
{
    public static QueryAnalysis Check(string dax, QueryConfig? config = null, ModelSchema? schema = null) =>
        QueryAnalyzer.AnalyzeQuery(dax, config, schema);
}

public static partial class QueryAnalyzer
{
    public static QueryAnalysis AnalyzeQuery(string dax, QueryConfig? config = null, ModelSchema? schema = null) =>
        new Plan(dax, config, schema).Analysis;
}

internal sealed record Projection(string Alias, ExpressionSyntax Expression);
internal sealed record Site(ExpressionSyntax Node, string Kind, bool Evaluates, string[] Tables, bool Forced,
    Field? EnumeratedKey = null);
internal sealed record Variable(SyntaxNode Declaration, ExpressionSyntax Expression);

internal static class Syntax
{
    internal static string Function(this Call call) => call.FunctionName.ToUpperInvariant();
    internal static ExpressionSyntax[] Args(this Call call) =>
        call.ArgumentList.Arguments.OfType<ArgumentSyntax>().Select(a => a.Expression).ToArray();
    internal static bool IsLabel(this ExpressionSyntax node) =>
        node is LiteralExpressionSyntax literal && literal.Token.Text.StartsWith('"');
    internal static ExpressionSyntax WithoutIgnore(this ExpressionSyntax expression) =>
        expression is Call call && call.Function() == "IGNORE" && call.Args() is [var value] ? value : expression;
    internal static IEnumerable<Projection> Projections(this Call call)
    {
        var args = call.Args();
        int start = Array.FindIndex(args, a => a.IsLabel());
        if (start < 0) yield break;
        for (int i = start; i + 1 < args.Length && args[i].IsLabel(); i += 2)
            yield return new(((LiteralExpressionSyntax)args[i]).Token.ValueText, args[i + 1]);
    }
}

internal sealed class Plan
{
    internal readonly string Dax;
    internal readonly DaxSyntaxTree Tree;
    internal readonly ModelIndex Model;
    internal readonly Dictionary<string, Binding> Bindings = new(Names.Comparer);
    internal readonly Dictionary<string, Variable> Variables = new(Names.Comparer);
    internal readonly List<PrefixUnaryExpressionSyntax> Parameters = [];
    internal readonly List<Site> Sites = [];
    internal readonly List<Call> Tops = [];
    internal readonly Dictionary<string, ExpressionSyntax> Aliases = new(Names.Comparer);
    internal readonly List<Projection> Highlights = [];
    internal readonly QueryAnalysis Analysis;
    internal readonly EvaluateStatementSyntax? Evaluate;
    internal Call? Output { get; private set; }
    internal Call? HighlightSite { get; private set; }
    private readonly List<Diagnostic> diagnostics = [];
    private readonly HashSet<(int, bool, bool)> visited = [];
    internal readonly Dictionary<int, TextSpan> OutputRanks = [];
    internal readonly Site[] DynamicSortSites;
    internal readonly Dictionary<int, int> RankOnlyOwners = [];
    internal readonly HashSet<int> GrainScalars = [];
    internal readonly HashSet<int> SharedBoundScalars = [];
    internal readonly List<(TextSpan Span, bool Evaluates, string[] Tables)> InlineTopCounts = [];
    internal readonly HashSet<TextSpan> GrainTableSpans = [];
    internal readonly HashSet<TextSpan> SharedTopCountTables = [];
    private readonly HashSet<TextSpan> countOnlyExpressions = [];
    private readonly Dictionary<int, bool> topCountVariables = [];
    private readonly HashSet<int> requiredScalars = [];
    private readonly Dictionary<int, Variable> requiredLocals = [];
    private readonly Dictionary<int, VariableDeclarationSyntax> localCountVariables = [];
    internal bool TopAfterOutput { get; private set; }
    private readonly HashSet<string> locals = new(Names.Comparer);
    private readonly HashSet<string> localMeasures = new(Names.Comparer);
    private readonly bool hasHints;
    private bool ambiguous;

    internal SourceSpan Location(TextSpan span)
    {
        var pos = Tree.GetLinePosition(span.Start);
        return new(pos.Line + 1, pos.Character + 1, span.Length);
    }

    internal Diagnostic Report(string code, string message, string hint, TextSpan span, string severity = "error") =>
        new(code, severity, Location(span), message, hint);

    internal bool SyntaxTarget(Site site) => Model.Schema is null &&
        (site.Node == Output && site.Kind == "SUMMARIZECOLUMNS" ||
         site.Kind == "CALCULATETABLE" && site.Node.Ancestors().All(n => n is not (VariableDeclarationSyntax or QueryVariableDefinitionSyntax)));

    internal Plan(string dax, QueryConfig? config, ModelSchema? schema)
    {
        Dax = dax;
        hasHints = dax.Contains("@dax-interact:", StringComparison.Ordinal);
        Tree = DaxSyntaxTree.ParseQuery(dax);
        Model = new(schema);
        var root = (QueryCompilationUnitSyntax)Tree.Root;
        Evaluate = root.Statements.OfType<EvaluateStatementSyntax>().FirstOrDefault();
        foreach (var d in Tree.GetDiagnostics())
            diagnostics.Add(Report("DAXR1000_PARSE", d.Message, "Correct the DAX syntax.", d.Span));
        if (Evaluate is null || root.Statements.Count != 1 || Evaluate.VisualShape is not null)
            diagnostics.Add(Report("DAXR1001_QUERY", "Expected a single ordinary EVALUATE.", "Split the query.", root.Span));
        if (schema is null)
            diagnostics.Add(Report("DAXR3001_SCHEMA_UNAVAILABLE", "Using syntax-only analysis.",
                "Supply a model schema for relationship propagation.", root.Span, "warning"));
        if (config?.Parameters is { } bindings)
            foreach (var (name, binding) in bindings)
                if (!Bindings.TryAdd(name, binding) || binding is null ||
                    binding.Kind is not ("filterValues" or "filterTable" or "filterSlot" or "scalar") ||
                    binding.OnEmpty is not (null or "useDefault" or "elide" or "error"))
                    diagnostics.Add(Report("DAXR2021_BINDING", $"Invalid binding @{name}.", "Check kind and onEmpty.", root.Span));

        if (!root.ContainsDiagnostics)
        {
            foreach (var node in root.DescendantNodes())
            {
                switch (node)
                {
                    case MeasureDefinitionSyntax { Name: QualifiedNameSyntax q }:
                        localMeasures.Add(q.ObjectName);
                        break;
                    case VariableDeclarationSyntax v when InQueryChain(v):
                        AddVariable(v.Identifier.ValueText, v, v.Initializer); break;
                    case QueryVariableDefinitionSyntax v: AddVariable(v.Identifier.ValueText, v, v.Initializer); break;
                    case PrefixUnaryExpressionSyntax p when p.OperatorToken.Text == "@":
                        if (InDefinition(p))
                        {
                            diagnostics.Add(Report("DAXR2021_BINDING", "Parameters in model definitions are unsupported.",
                                "Move the binding into a query VAR.", p.Span));
                            break;
                        }
                        Parameters.Add(p);
                        if (!Bindings.ContainsKey(p.Operand.ToString()))
                            diagnostics.Add(Report("DAXR2020_UNBOUND_REQUIRED_PARAMETER", $"Unbound {p}.",
                                "Add a matching parameters entry.", p.Span));
                        break;
                    case Call c when c.Function() is "REMOVEFILTERS" or "ALL":
                        diagnostics.Add(Report("DAXR3010_FILTER_RESET", $"{c.FunctionName} can clear interactions.",
                            "Check the intended filter scope.", c.Span, "warning"));
                        break;
                    case Call c when c.Function() is "SELECTCOLUMNS" or "ADDCOLUMNS" or "ROW" or "SUMMARIZECOLUMNS" or "SUMMARIZE" or "GROUPBY" or "DATATABLE":
                        foreach (var p in c.Projections()) locals.Add(p.Alias);
                        break;
                    case Call c when c.Function() == "GENERATESERIES": locals.Add("Value"); break;
                    case Call c when c.Function() is "CALENDAR" or "CALENDARAUTO": locals.Add("Date"); break;
                }
            }
            foreach (var (key, binding) in Bindings)
            {
                var site = Parameters.FirstOrDefault(p => Names.Equal(p.Operand.ToString(), key));
                if (site is null)
                    diagnostics.Add(Report("DAXR2022_UNUSED_PARAMETER", $"Unused binding @{key}.", "Remove the unused binding.", root.Span, "warning"));
                if (binding is null) continue;
                var fields = binding.Fields;
                if (fields.Any(f => f is null || schema is not null && Model.Column(f) is null) ||
                    binding.Kind == "filterValues" && fields.Length == 0 ||
                    binding.OnEmpty == "useDefault" && Writer.Empty(binding.Default))
                    diagnostics.Add(Report("DAXR2021_BINDING", $"Invalid fields or missing default for @{key}.",
                        "Check the binding against the model.", site?.Span ?? root.Span));
                else foreach (var p in Parameters.Where(p => Names.Equal(p.Operand.ToString(), key)))
                        if (!Writer.Compatible(p, binding, fields))
                            diagnostics.Add(Report("DAXR2021_BINDING", $"Incompatible {binding.Kind} position for @{key}.",
                                "Match scalar, TREATAS constructor or filter argument to the binding kind.", p.Span));
            }
            if (schema is not null) ValidateReferences(root, schema);
            if (Evaluate is not null) Visit(Evaluate.Expression, true);
            if (Evaluate?.OrderBy is { } order)
                foreach (var item in order.Items)
                {
                    OutputRanks[item.Expression.Span.Start] = item.Expression.Span;
                    VisitTableDependencies(item.Expression);
                    if (OrderEvaluates(item.Expression))
                        Sites.Add(new(item.Expression, "ranking", true, [], false));
                }
            foreach (var variable in Variables.Values)
                RegisterScalar(variable, required: requiredScalars.Contains(variable.Expression.Span.Start));
            foreach (var variable in requiredLocals.Values) RegisterScalar(variable, required: true);
            if (localCountVariables.Count > 0 || OutputRanks.Count > 0 || topCountVariables.Count > 0)
                ClassifyTopVariables();
            foreach (var site in Sites)
            {
                if (site.Kind == "SUMMARIZECOLUMNS")
                    foreach (var filter in ((Call)site.Node).Args().TakeWhile(a => !a.IsLabel()))
                        MarkGrain(filter, site.Node);
                else if (site.Kind is not ("ROW" or "scalar" or "ranking" or "ADDMISSINGITEMS" or "ADDCOLUMNS" or "SUMMARIZE" or "DISTINCT")
                    && !DependsOnEvaluation(site.Node)) MarkGrain(site.Node);
            }
            ClassifyGrainTables();
            var uniqueSites = new Dictionary<int, Site>();
            foreach (var site in Sites)
            {
                int start = site.Node.Span.Start;
                if (!uniqueSites.TryAdd(start, site) && site.Forced)
                    uniqueSites[start] = uniqueSites[start] with { Forced = true };
            }
            Sites.Clear();
            Sites.AddRange(uniqueSites.Values);
            if (Tops.Count == 1 && !Aligned(Tops[0]))
                diagnostics.Add(Report("DAXR3020_SORT_MISMATCH", "TOPN and ORDER BY differ.",
                    "Align keys and directions or supply orderBy.", Tops[0].Span, "warning"));
        }
        DynamicSortSites = Sites.Select(WithoutOutputRanks).ToArray();
        var variables = Variables.Select(pair =>
        {
            var e = pair.Value.Expression;
            bool evaluates = IsTable(e) ? Evaluates(e) : DependsOnEvaluation(e);
            var kind = e is Call c && c.Function() is "TREATAS" or "FILTER" or "ALL" or "KEEPFILTERS"
                ? "filterTable" : evaluates ? "evaluation" : "dimensionGrain";
            return new VariableAnalysis(pair.Key, kind, Tables(e));
        }).ToArray();
        bool valid = diagnostics.All(d => d.Severity != "error");
        bool automatic = !ambiguous && Sites.Count > 0;
        bool explicitFilter = Bindings.Values.Any(b => b is not null && b.Kind != "scalar");
        bool single = valid && schema is not null && !ambiguous && Highlights.Count > 0 && HighlightSite is not null;
        if (!single && Evaluate is not null)
            diagnostics.Add(Report("DAXR3011_NO_HIGHLIGHT", "No safe paired measure projection.",
                "Use dualQuery or expose direct measures.", Evaluate.Expression.Span, "info"));
        bool sort = valid && !ambiguous && Tops.Count <= 1 && Output is not null;
        string tier = !valid || (!automatic && !explicitFilter && Parameters.Count == 0) ? "Incompatible"
            : Parameters.Count == 0 ? "Canonical" : !automatic || Bindings.Values.Any(b => b?.Kind == "filterSlot")
                ? "Parameterized" : "Hybrid";
        Analysis = new(tier, new(valid && (automatic || explicitFilter), single, sort, false),
            variables, diagnostics.ToArray());
    }

    internal static bool InDefinition(SyntaxNode node) => node.Ancestors().Any(n =>
        n is MeasureDefinitionSyntax or ColumnDefinitionSyntax or TableDefinitionSyntax or FunctionDefinitionSyntax);

    private static bool InQueryChain(VariableDeclarationSyntax v)
    {
        SyntaxNode? scope = v.Parent;
        while (scope is VariableExpressionSyntax or ReturnClauseSyntax or ParenthesizedExpressionSyntax)
            scope = scope.Parent;
        return scope is EvaluateStatementSyntax;
    }

    internal static bool Visible(IdentifierNameSyntax id, SyntaxNode declaration)
    {
        if (id.Span.Start < declaration.Span.End || InDefinition(id) ||
            id.Parent is QualifiedNameSyntax or Call or PrefixUnaryExpressionSyntax { OperatorToken.Text: "@" }) return false;
        foreach (var scope in id.Ancestors().OfType<VariableExpressionSyntax>())
        {
            if (declaration.Parent?.Span == scope.Span) return true;
            if (scope.Declarations.Any(v => v.Span.End <= id.Span.Start && Names.Equal(v.Identifier.ValueText, id.ValueText)))
                return false;
        }
        return declaration is QueryVariableDefinitionSyntax;
    }

    private void RegisterScalar(Variable variable, bool required = false)
    {
        var expr = variable.Expression;
        if (Hint(variable.Declaration) == "ignore" || Hint(expr) == "ignore" || IsTable(expr)) return;
        bool evaluates = Evaluates(expr);
        var tables = Tables(expr);
        if (!evaluates && tables.Length == 0) return;
        bool count = topCountVariables.TryGetValue(expr.Span.Start, out bool forced);
        var value = Unwrap(expr);
        if (count && value is VariableExpressionSyntax) value = ResolveInput(value);
        if (value is TableConstructorExpressionSyntax or VariableExpressionSyntax ||
            value is Call unknown && !Aggregate(unknown.Function()) &&
            unknown.Function() is not ("CALCULATE" or "COALESCE" or "IF" or "EDATE" or "DATE" or "DIVIDE" or "ROUND"
                or "SELECTEDVALUE" or "HASONEVALUE" or "HASONEFILTER" or "ISFILTERED" or "ISCROSSFILTERED" or "ISINSCOPE" or "SWITCH"
                or "CONTAINS" or "CONTAINSROW" or "ISEMPTY" or "FIRSTNONBLANKVALUE" or "LASTNONBLANKVALUE"))
        {
            if (evaluates || count || required) Ambiguous(expr);
            return;
        }
        Sites.Add(new(expr, "scalar", evaluates, tables, forced));
        if (count) GrainScalars.Add(expr.Span.Start);
    }

    private void ClassifyCountVariable(ExpressionSyntax expression, IEnumerable<IdentifierNameSyntax> uses)
    {
        bool countOnly = uses.All(id => id.Ancestors().Prepend(id).OfType<ExpressionSyntax>()
            .Any(e => countOnlyExpressions.Contains(e.Span)));
        if (countOnly) countOnlyExpressions.Add(expression.Span);
        if (IsTable(expression))
            (countOnly ? GrainTableSpans : SharedTopCountTables).Add(expression.Span);
    }

    private void ClassifyTopVariables()
    {
        Dictionary<int, TextSpan> rankOnly = [];
        var identifiers = Tree.Root.DescendantNodes().OfType<IdentifierNameSyntax>().ToLookup(id => id.ValueText, Names.Comparer);
        // A consumer can contain its input declaration, so order by completion, not start.
        foreach (var local in localCountVariables.Values.OrderByDescending(d => d.Span.End))
            ClassifyCountVariable(local.Initializer, identifiers[local.Identifier.ValueText].Where(id => Visible(id, local)));
        var locals = Tree.Root.DescendantNodes().OfType<VariableDeclarationSyntax>()
            .Where(d => !InQueryChain(d))
            .Select(d => KeyValuePair.Create(d.Identifier.ValueText, new Variable(d, d.Initializer)));
        foreach (var (name, variable) in Variables.Concat(locals).OrderByDescending(pair => pair.Value.Declaration.Span.End))
        {
            var uses = identifiers[name].Where(id => Visible(id, variable.Declaration)).ToArray();
            if (uses.Length == 0) continue;
            var span = variable.Expression.Span;
            if (uses.All(id => id.Ancestors().Prepend(id).OfType<ExpressionSyntax>()
                .Any(e => OutputRanks.ContainsKey(e.Span.Start) || rankOnly.ContainsKey(e.Span.Start))))
                rankOnly.Add(span.Start, span);
            if (topCountVariables.ContainsKey(span.Start)) ClassifyCountVariable(variable.Expression, uses);
        }
        foreach (var site in Sites)
        {
            foreach (var owner in rankOnly.Values)
                if (owner.Start <= site.Node.Span.Start && site.Node.Span.End <= owner.End)
                {
                    RankOnlyOwners[site.Node.Span.Start] = owner.Start;
                    break;
                }
            var span = site.Node.Span;
            if (RankOnlyOwners.ContainsKey(span.Start) || OutputRanks.ContainsKey(span.Start)) continue;
            // Nested TOPN rankings also disappear when their enclosing key is replaced.
            foreach (var rank in OutputRanks.Values)
                if (rank.Start <= span.Start && span.End <= rank.End)
                {
                    RankOnlyOwners[span.Start] = rank.Start;
                    break;
                }
        }
    }

    private Variable? ResolveVariable(IdentifierNameSyntax id, bool includeLocals)
    {
        if (includeLocals && LocalDeclaration(id) is { } local && !InQueryChain(local))
            return new(local, local.Initializer);
        return Variables.TryGetValue(id.ValueText, out var query) && Visible(id, query.Declaration) ? query : null;
    }

    private bool Ignored(Variable v) => Hint(v.Declaration) == "ignore" || Hint(v.Expression) == "ignore";

    private bool InsideIgnoredDeclaration(IdentifierNameSyntax id, ExpressionSyntax root) =>
        id.Span != root.Span && id.Ancestors().TakeWhile(a => a.Span != root.Span)
            .OfType<VariableDeclarationSyntax>().Any(d => Hint(d) == "ignore" || Hint(d.Initializer) == "ignore");

    internal IEnumerable<Variable> Dependencies(ExpressionSyntax expression, bool includeLocals = false, bool skipIgnored = false,
        bool directOnly = false)
    {
        var pending = new Stack<ExpressionSyntax>();
        HashSet<int> seen = [];
        pending.Push(expression);
        while (pending.TryPop(out var current))
            foreach (var id in current.DescendantNodes().Prepend(current).OfType<IdentifierNameSyntax>())
            {
                if (ResolveVariable(id, includeLocals) is not { } v) continue;
                if (skipIgnored && hasHints && (Ignored(v) || InsideIgnoredDeclaration(id, current))) continue;
                if (!seen.Add(v.Expression.Span.Start)) continue;
                yield return v;
                if (!directOnly) pending.Push(v.Expression);
            }
    }

    private readonly HashSet<(int, int)> grainVisited = [];
    private readonly HashSet<TextSpan> grainExpressions = [];
    private readonly HashSet<int> generatorBounds = [];
    private readonly List<Variable> directGrainTables = [];

    private void MarkGrain(ExpressionSyntax expression, ExpressionSyntax? consumer = null)
    {
        expression = Unwrap(expression);
        if (!grainVisited.Add((expression.Span.Start, consumer?.Span.Start ?? -1))) return;
        if (expression is IdentifierNameSyntax id && ResolveVariable(id, includeLocals: true) is { } v &&
            !Ignored(v) && IsTable(v.Expression))
        {
            MarkGrain(v.Expression, consumer);
            return;
        }
        if (expression is VariableExpressionSyntax scope)
        {
            MarkGrain(scope.Return.Expression, consumer);
            return;
        }
        if (expression is Call call)
        {
            var args = call.Args();
            if (call.Function() is "FILTER" or "CALENDAR" or "GENERATESERIES")
            {
                bool filter = call.Function() == "FILTER";
                if (filter && args.Length > 0) MarkGrain(args[0], call);
                foreach (var bound in args.Skip(filter ? 1 : 0))
                {
                    if (!grainExpressions.Add(bound.Span)) continue;
                    foreach (var dependency in Dependencies(bound, includeLocals: true, skipIgnored: true))
                    {
                        if (filter && dependency.Declaration is VariableDeclarationSyntax local &&
                            !InQueryChain(local) && !Encloses(local, bound)) continue;
                        if (IsTable(dependency.Expression)) directGrainTables.Add(dependency);
                        else
                        {
                            GrainScalars.Add(dependency.Expression.Span.Start);
                            if (!filter) generatorBounds.Add(dependency.Expression.Span.Start);
                        }
                    }
                }
                return;
            }
            if (call.Function() == "SELECTCOLUMNS" && args.Length > 0)
            {
                MarkGrain(args[0], call);
                bool synthetic = ResolveInput(args[0]) is Call source && source.Function() is
                    "GENERATESERIES" or "CALENDAR" or "CALENDARAUTO" or "DATATABLE" or "ROW";
                foreach (var projection in call.Projections())
                    if (synthetic || !DependsOnEvaluation(projection.Expression) ||
                        consumer is not null && consumer.DescendantNodes().OfType<BracketedNameSyntax>()
                            .Any(b => b.Parent is not QualifiedNameSyntax && Names.Equal(b.ValueText, projection.Alias) &&
                                (b.Span.Start < call.Span.Start || b.Span.End > call.Span.End)))
                        MarkGrain(projection.Expression, call);
                return;
            }
            IEnumerable<ExpressionSyntax>? inputs = call.Function() switch
            {
                "ADDCOLUMNS" or "DISTINCT" => args.Take(1),
                "SUMMARIZECOLUMNS" or "SUMMARIZE" or "ROW" => args.TakeWhile(a => !a.IsLabel()),
                "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN" or "ADDMISSINGITEMS" => args,
                "TOPN" => args,
                _ => null
            };
            if (inputs is not null)
            {
                foreach (var input in inputs) MarkGrain(input, call);
                return;
            }
        }
        foreach (var dependency in Dependencies(expression, includeLocals: true, skipIgnored: true))
            if (!IsTable(dependency.Expression)) GrainScalars.Add(dependency.Expression.Span.Start);
    }

    private void ClassifyGrainTables()
    {
        if (generatorBounds.Count > 0 && Output is { } output)
            foreach (var projection in output.Projections())
                foreach (var dependency in Dependencies(projection.Expression, includeLocals: true, skipIgnored: true))
                    if (generatorBounds.Contains(dependency.Expression.Span.Start))
                        SharedBoundScalars.Add(dependency.Expression.Span.Start);
        // Predicates and bounds determine grain; the output table itself still receives highlights.
        var tables = Sites.Where(s => s.Kind == "scalar" && GrainScalars.Contains(s.Node.Span.Start))
            .SelectMany(s => Dependencies(s.Node, includeLocals: true, skipIgnored: true))
            .Concat(directGrainTables)
            .DistinctBy(v => v.Expression.Span.Start).Where(v => IsTable(v.Expression))
            .OrderByDescending(v => v.Declaration.Span.End);
        foreach (var table in tables)
        {
            var span = table.Expression.Span;
            if (GrainTableSpans.Contains(span) || SharedTopCountTables.Contains(span)) continue;
            bool grainOnly = VisibleUses(table).All(id => id.Ancestors().Prepend(id).OfType<ExpressionSyntax>().Any(e =>
                grainExpressions.Contains(e.Span) || GrainScalars.Contains(e.Span.Start) ||
                countOnlyExpressions.Contains(e.Span) || GrainTableSpans.Contains(e.Span)));
            (grainOnly ? GrainTableSpans : SharedTopCountTables).Add(span);
        }
    }

    private static bool Aggregate(string name) => name is "SUM" or "SUMX" or "COUNTROWS" or "AVERAGE" or "MIN" or "MAX"
        or "DISTINCTCOUNT" or "DISTINCTCOUNTNOBLANK" or "COUNT" or "COUNTA" or "COUNTAX" or "COUNTX" or "COUNTBLANK"
        or "AVERAGEX" or "AVERAGEA" or "MINA" or "MAXA" or "MINX" or "MAXX" or "PRODUCT" or "PRODUCTX" or "MEDIAN"
        or "MEDIANX" or "CONCATENATEX" or "STDEV.S" or "STDEV.P" or "STDEVX.S" or "STDEVX.P" or "VAR.S" or "VAR.P"
        or "VARX.S" or "VARX.P" or "PERCENTILE.INC" or "PERCENTILE.EXC" or "PERCENTILEX.INC" or "PERCENTILEX.EXC";

    internal static ExpressionSyntax Unwrap(ExpressionSyntax expression)
    {
        while (expression is ParenthesizedExpressionSyntax p) expression = p.Expression;
        return expression;
    }

    private ExpressionSyntax ResolveInput(ExpressionSyntax expression)
    {
        HashSet<int>? seen = null;
        while (true)
        {
            expression = Unwrap(expression);
            if (expression is VariableExpressionSyntax scope) expression = scope.Return.Expression;
            else if (expression is IdentifierNameSyntax id && LocalDeclaration(id) is { } local && !InQueryChain(local))
                expression = local.Initializer;
            else if (expression is IdentifierNameSyntax alias && Variables.TryGetValue(alias.ValueText, out var variable) &&
                Visible(alias, variable.Declaration) && (seen ??= []).Add(alias.Span.Start))
                expression = variable.Expression;
            else return expression;
        }
    }

    private bool IsTable(ExpressionSyntax expression)
    {
        var e = ResolveInput(expression);
        return e is QuotedNameSyntax ||
        e is IdentifierNameSyntax id && Model.Schema?.Tables.Any(t => Names.Equal(t.Name, id.ValueText)) == true ||
        e is Call fn && (IsFilterModifier(fn) || fn.Function() is "CALCULATETABLE" or "ADDCOLUMNS" or "SELECTCOLUMNS"
            or "CROSSJOIN" or "EXCEPT" or "INTERSECT" or "FIRSTDATE" or "LASTDATE" or "FIRSTNONBLANK" or "LASTNONBLANK"
            or "SUMMARIZECOLUMNS" or "SUMMARIZE" or "GROUPBY" or "ROW" or "TOPN" or "FILTER" or "TREATAS"
            or "ADDMISSINGITEMS" or "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN" or "UNION" or "VALUES" or "DISTINCT"
            or "GENERATESERIES" or "CALENDAR" or "CALENDARAUTO" or "DATATABLE");
    }

    private readonly Dictionary<TextSpan, bool> evaluationDependencies = [];

    private bool DependsOnEvaluation(ExpressionSyntax e)
    {
        if (evaluationDependencies.TryGetValue(e.Span, out var cached)) return cached;
        // Each visible declaration precedes its use. Follow each edge once, even for shared lists.
        return evaluationDependencies[e.Span] = Evaluates(e) ||
            Dependencies(e, includeLocals: true, skipIgnored: true, directOnly: true).Any(v => DependsOnEvaluation(v.Expression));
    }

    private void AddVariable(string name, SyntaxNode declaration, ExpressionSyntax expression)
    {
        if (!Variables.TryAdd(name, new(declaration, expression)))
            diagnostics.Add(Report("DAXR2004_AMBIGUOUS_FILTER_TARGET", $"Shadowed VAR {name}.",
                "Use unique VAR names.", declaration.Span));
    }

    internal static ExpressionSyntax ConsumerExpression(ExpressionSyntax node)
    {
        while (true)
        {
            if (node.Parent is ParenthesizedExpressionSyntax parens) node = parens;
            else if (node.Parent is ReturnClauseSyntax { Parent: VariableExpressionSyntax scope }) node = scope;
            else return node;
        }
    }

    private void ValidateReferences(SyntaxNode root, ModelSchema schema)
    {
        foreach (var n in root.DescendantNodes())
        {
            bool unknown = n switch
            {
                QualifiedNameSyntax q => !localMeasures.Contains(q.ObjectName) && Model.Column(new(q.QualifierName, q.ObjectName)) is null &&
                    !Model.IsMeasure(q.ObjectName, q.QualifierName),
                QuotedNameSyntax t when t.Parent is not QualifiedNameSyntax =>
                    !schema.Tables.Any(x => Names.Equal(x.Name, t.ValueText)),
                BracketedNameSyntax b when b.Parent is not QualifiedNameSyntax =>
                    !locals.Contains(b.ValueText) && !localMeasures.Contains(b.ValueText) && !Model.IsMeasure(b.ValueText) &&
                    !schema.Columns.Any(c => Names.Equal(c.Name, b.ValueText)),
                IdentifierNameSyntax id when !InDefinition(id) && IsTableReference(ConsumerExpression(id)) =>
                    !Variables.ContainsKey(id.ValueText) && !schema.Tables.Any(t => Names.Equal(t.Name, id.ValueText)) &&
                    LocalDeclaration(id) is null,
                _ => false
            };
            if (unknown) diagnostics.Add(Report("DAXR1002_UNKNOWN_REFERENCE", $"Unknown model reference {n}.",
                "Correct the reference or refresh the schema.", n.Span));
        }
    }

    private static bool IsTableReference(ExpressionSyntax use) => use.Parent is EvaluateStatementSyntax ||
        use.Parent is ArgumentSyntax { Parent.Parent: Call parent } && parent.Function() == "CALCULATETABLE" &&
        parent.Args().FirstOrDefault()?.Span == use.Span;

    private Site WithoutOutputRanks(Site site)
    {
        if (site.Kind == "ranking" || !OutputRanks.Values.Any(rank =>
            site.Node.Span.Start <= rank.Start && rank.End <= site.Node.Span.End)) return site;
        var input = site.Kind == "CALCULATETABLE" ? ((Call)site.Node).Args()[0] : site.Node;
        // Qualified rank references also contribute table reachability, not just measure evaluation.
        return site with
        {
            Evaluates = site.Evaluates && Evaluates(input, excludeRanks: true),
            Tables = site.Tables.Intersect(Tables(input, excludeRanks: true), Names.Comparer).ToArray()
        };
    }

    private bool InsideOutputRank(SyntaxNode node) =>
        OutputRanks.Values.Any(rank => rank.Start <= node.Span.Start && node.Span.End <= rank.End);

    internal bool Evaluates(ExpressionSyntax e, Func<string, bool>? isAlias = null, bool excludeRanks = false) =>
        e.DescendantNodes().Prepend(e).Any(n => n switch
    {
        _ when excludeRanks && InsideOutputRank(n) => false,
        BracketedNameSyntax b when b.Parent is not QualifiedNameSyntax =>
            (IsMeasure(b.ValueText) || Model.Schema is null && !locals.Contains(b.ValueText)) &&
            isAlias?.Invoke(b.ValueText) != true,
        QualifiedNameSyntax q => localMeasures.Contains(q.ObjectName) || Model.IsMeasure(q.ObjectName, q.QualifierName),
        Call c => c.Function() == "CALCULATE" || Aggregate(c.Function()),
        _ => false
    });

    internal string[] Tables(ExpressionSyntax e) => Tables(e, excludeRanks: false);

    private string[] Tables(ExpressionSyntax e, bool excludeRanks) => e.DescendantNodes().Prepend(e)
        .Select(n => n switch
        {
            _ when excludeRanks && InsideOutputRank(n) => null,
            QualifiedNameSyntax q => q.QualifierName,
            QuotedNameSyntax t => t.ValueText,
            IdentifierNameSyntax id when id.Parent is not (Call or QualifiedNameSyntax or PrefixUnaryExpressionSyntax { OperatorToken.Text: "@" })
                && !Variables.ContainsKey(id.ValueText) && LocalDeclaration(id) is null => id.ValueText,
            _ => null
        })
        .OfType<string>().Distinct(Names.Comparer).ToArray();

    private string Hint(SyntaxNode n)
    {
        if (!hasHints) return "";
        int start = n.FullSpan.Start;
        // A comment after a comma or assignment introduces the pending expression.
        // A trailing comment on a completed declaration must not reach the next line.
        if (start > 0 && n is VariableDeclarationSyntax or QueryVariableDefinitionSyntax)
        {
            var previous = Tree.Root.FindToken(start - 1);
            int prevEnd = previous.Span.End;
            if (previous.Text.ToUpperInvariant() is "," or "=" or "(" or "DEFINE" or "EVALUATE" or "RETURN" ||
                !Dax.AsSpan(prevEnd, start - prevEnd).ContainsAny('\r', '\n'))
                start = prevEnd;
        }
        var trivia = Dax[start..n.Span.Start];
        if (trivia.Contains("@dax-interact: ignore-filters", StringComparison.Ordinal)) return "ignore";
        return trivia.Contains("@dax-interact: filter-target", StringComparison.Ordinal) ? "target" : "";
    }

    internal static VariableDeclarationSyntax? LocalDeclaration(IdentifierNameSyntax id) =>
        id.Ancestors().OfType<VariableExpressionSyntax>().SelectMany(scope => scope.Declarations)
            .FirstOrDefault(d => Names.Equal(d.Identifier.ValueText, id.ValueText) && Visible(id, d));

    private bool IsVariable(IdentifierNameSyntax id) => ResolveVariable(id, includeLocals: true) is not null;

    private void VisitTopCount(Call top, ExpressionSyntax count, bool forced)
    {
        bool ignoreCount = Hint(count) == "ignore";
        var pending = new Stack<(ExpressionSyntax Expression, bool Ignore)>();
        HashSet<(int, bool)> seen = [];
        pending.Push((count, ignoreCount));
        countOnlyExpressions.Add(count.Span);
        while (pending.TryPop(out var current))
        {
            var expression = current.Expression;
            if (!current.Ignore) VisitTableDependencies(expression, registerLocals: false);
            MarkGrain(expression, top);
            foreach (var dependency in Dependencies(expression))
            {
                int start = dependency.Expression.Span.Start;
                topCountVariables[start] = forced || topCountVariables.GetValueOrDefault(start);
            }
            foreach (var id in expression.DescendantNodes().Prepend(expression).OfType<IdentifierNameSyntax>())
            {
                var local = LocalDeclaration(id);
                if (local is null || InQueryChain(local)) continue;
                bool ignore = current.Ignore || InsideIgnoredDeclaration(id, expression) ||
                    Hint(local) == "ignore" || Hint(local.Initializer) == "ignore";
                if (!seen.Add((local.Span.Start, ignore))) continue;
                if (!ignore)
                {
                    int start = local.Initializer.Span.Start;
                    topCountVariables[start] = forced || topCountVariables.GetValueOrDefault(start);
                }
                localCountVariables[local.Span.Start] = local;
                pending.Push((local.Initializer, ignore));
            }
            var tables = Tables(expression);
            bool evaluates = Evaluates(expression);
            if (!current.Ignore && Unwrap(expression) is VariableExpressionSyntax scope && scope.DescendantNodes()
                .OfType<VariableDeclarationSyntax>().Any(d => Hint(d) == "ignore" || Hint(d.Initializer) == "ignore"))
            {
                pending.Push((scope.Return.Expression, false));
                continue;
            }
            if (evaluates || tables.Length > 0) InlineTopCounts.Add((expression.Span, evaluates, tables));
            if (current.Ignore) continue;
            if (expression != count && IsTable(expression))
            {
                Visit(expression, false, trackTop: false);
                continue;
            }
            if (!evaluates && tables.Length == 0 || expression is TableConstructorExpressionSyntax) continue;
            Sites.Add(new(expression, "scalar", evaluates, tables, forced));
            GrainScalars.Add(expression.Span.Start);
        }
    }

    private void TrackTop(Call top, bool output)
    {
        if (!Tops.Any(t => t.Span == top.Span)) Tops.Add(top);
        TopAfterOutput |= output;
    }

    private void TrackInputCaps(ExpressionSyntax input)
    {
        while (ResolveInput(input) is Call call)
        {
            var args = call.Args();
            if (call.Function() == "TOPN" && args.Length >= 2)
            {
                // An input cap precedes the projection and must use its source expressions.
                TrackTop(call, output: false);
                input = args[1];
            }
            else if (args.Length > 0 && call.Function() is "FILTER" or "CALCULATETABLE" or "DISTINCT")
                input = args[0];
            else break;
        }
    }

    private void Visit(ExpressionSyntax e, bool output, string hint = "", bool trackTop = true)
    {
        if (e is ParenthesizedExpressionSyntax && Hint(e) is { Length: > 0 } outerHint) hint = outerHint;
        e = Unwrap(e);
        if (!visited.Add((e.Span.Start, output, trackTop))) return;
        if (e is VariableExpressionSyntax v)
        {
            Visit(v.Return.Expression, output, hint, trackTop);
            return;
        }
        if (Hint(e) is { Length: > 0 } h) hint = h;
        if (e is IdentifierNameSyntax localId && LocalDeclaration(localId) is { } local && !InQueryChain(local))
        {
            Visit(local.Initializer, output, Hint(local) is { Length: > 0 } localHint ? localHint : hint, trackTop);
            return;
        }
        if (e is IdentifierNameSyntax id && Variables.TryGetValue(id.ValueText, out var variable))
        {
            Visit(variable.Expression, output, Hint(variable.Declaration) is { Length: > 0 } vh ? vh : hint, trackTop);
            return;
        }
        if (hint == "ignore") return;
        if (e is not Call c)
        {
            if (e is QuotedNameSyntax or IdentifierNameSyntax)
                Sites.Add(new(e, "table", false, [e is QuotedNameSyntax t ? t.ValueText : e.ToString()], hint == "target"));
            else Ambiguous(e);
            return;
        }
        var args = c.Args();
        string kind = c.Function();
        if (args.Length != c.ArgumentList.Arguments.Count || args.Length == 0 && kind != "CALENDARAUTO")
        {
            Ambiguous(c);
            return;
        }
        switch (kind)
        {
            case "TOPN" when args.Length >= 2:
                VisitTopCount(c, args[0], hint == "target");
                if (trackTop) TrackTop(c, output);
                MarkGrain(args[1], c);
                Visit(args[1], output, hint, trackTop);
                foreach (var rank in args.Skip(2).Where((_, i) => i % 2 == 0))
                {
                    if (trackTop) OutputRanks[rank.Span.Start] = rank.Span;
                    VisitTableDependencies(rank, rowPredicate: true);
                    if (RankEvaluates(rank, c))
                        Sites.Add(new(rank, "ranking", true, [], hint == "target"));
                }
                return;
            case "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN" when args.Length == 2:
                Visit(args[0], false, trackTop: trackTop);
                Visit(args[1], output, trackTop: trackTop);
                if (output && (!HasKnownLineage(args[0], []) || ComputedColumns(args[0]).Count > 0 ||
                    Highlights.Any(p => HasAlias(args[0], "__hl_" + p.Alias, [])))) HighlightSite = null;
                return;
            case "ADDMISSINGITEMS":
                var source = args.FirstOrDefault(IsMissingItemsSource);
                if (source is null) Ambiguous(c);
                else Visit(source, output, trackTop: trackTop);
                foreach (var arg in args.Where(a => a != source)) VisitTableDependencies(arg);
                Sites.Add(new(c, kind, false, args.Where(a => a != source).SelectMany(Tables)
                    .Distinct(Names.Comparer).ToArray(), hint == "target"));
                return;
            case "FILTER" when output && ConsumerExpression(c).Parent is EvaluateStatementSyntax &&
                args is [Call calculation, var predicate] && IsFilteredAggregate(calculation, predicate):
                Visit(calculation, output, hint, trackTop);
                return;
            case "GROUPBY":
                if (hint == "target") break;
                // CURRENTGROUP consumes the materialized rows. Only the input summary can filter
                // keys lost in this aggregation, and its projections are not the query output.
                if (output && Unwrap(args[0]) is IdentifierNameSyntax && ResolveInput(args[0]) is Call summary &&
                    summary.Function() == "SUMMARIZECOLUMNS" && IsGroupedSummary(summary, args))
                {
                    Visit(args[0], false, hint, trackTop);
                    if (Sites.Any(s => s.Node.Span == summary.Span)) return;
                }
                Ambiguous(c);
                return;
            case "CALCULATETABLE":
                foreach (var filter in args.Skip(1)) VisitTableDependencies(filter);
                Sites.Add(new(c, kind, Evaluates(args[0]), Tables(args[0]), hint == "target"));
                var inner = Unwrap(args[0]);
                if (inner is Call or VariableExpressionSyntax || inner is IdentifierNameSyntax variableRef && IsVariable(variableRef))
                {
                    Visit(args[0], output, trackTop: trackTop);
                    // The enclosing CALCULATETABLE supplies the context for inline expressions,
                    // but a pre-evaluated VAR or SUMMARIZECOLUMNS needs its own site.
                    inner = ResolveInput(inner);
                    if (inner.Span.Start >= args[0].Span.Start && inner.Span.End <= args[0].Span.End)
                        Sites.RemoveAll(s => s.Node.Span == inner.Span && s.Kind is "ROW" or "ADDCOLUMNS" or "VALUES" or "DISTINCT" or "table");
                }
                else if (output) Output ??= c;
                return;
            case "SELECTCOLUMNS":
                MarkGrain(args[0], c);
                RegisterOutput(c, output);
                if (output && ConsumerExpression(c).Parent is EvaluateStatementSyntax &&
                    ProjectedEnumeration(args, hint == "target") is { } enumeration)
                {
                    Sites.Add(enumeration);
                    return;
                }
                Visit(args[0], false, trackTop: trackTop);
                if (Evaluates(c)) Sites.Add(new(c, "table", true, Tables(c), hint == "target"));
                return;
            case "ADDCOLUMNS":
            case "SUMMARIZE":
            case "DISTINCT":
                if (hint != "target") VisitInput(args[0], trackTop && kind != "SUMMARIZE");
                else
                {
                    if (trackTop && kind != "SUMMARIZE") TrackInputCaps(args[0]);
                    foreach (var nested in args[0].DescendantNodes().Prepend(args[0]).OfType<Call>())
                    {
                        if (nested.Function() == "TOPN" && nested.Args() is [var count, _, ..])
                            VisitTopCount(nested, count, false);
                        else if (nested.Function() == "FILTER")
                            foreach (var predicate in nested.Args().Skip(1)) VisitTableDependencies(predicate, rowPredicate: true);
                        else if (nested.Function() is "CALENDAR" or "GENERATESERIES")
                            foreach (var arg in nested.Args()) VisitTableDependencies(arg);
                    }
                }
                // An enclosing CALCULATETABLE may later remove this injection site.
                MarkGrain(args[0], c);
                break;
            case "SUMMARIZECOLUMNS":
                foreach (var arg in args.TakeWhile(a => !a.IsLabel())) VisitTableDependencies(arg);
                break;
            case "FIRSTDATE" or "LASTDATE" or "FIRSTNONBLANK" or "LASTNONBLANK" or "CALENDAR" or "GENERATESERIES":
                foreach (var arg in args) VisitTableDependencies(arg);
                break;
            case "ROW":
            case "VALUES":
            case "CALENDARAUTO":
            case "DATATABLE": break;
            default:
                if (hint != "target") { Ambiguous(c); return; }
                break;
        }
        RegisterOutput(c, output);
        var tables = kind == "SUMMARIZECOLUMNS"
            ? args.TakeWhile(a => !a.IsLabel()).Where(a => a is QualifiedNameSyntax ||
                a is Call grouping && grouping.Function().StartsWith("ROLLUP", StringComparison.Ordinal)).SelectMany(Tables)
                .Distinct(Names.Comparer).ToArray()
            : Tables(c);
        Sites.Add(new(c, kind, Evaluates(c), tables, hint == "target"));
    }

    private Site? ProjectedEnumeration(ExpressionSyntax[] args, bool forced)
    {
        if (args is not [Call filter, var label, QualifiedNameSyntax column] || !label.IsLabel() ||
            filter.Function() != "FILTER" || filter.ArgumentList.Arguments.Count != 2 || filter.Args() is not [Call all, var bound] ||
            all.Function() != "ALL" || all.ArgumentList.Arguments.Count != 1 || all.Args() is not [QualifiedNameSyntax key] ||
            Evaluates(key) || Hint(filter) != "" || Hint(all) != "") return null;
        var field = new Field(key.QualifierName, key.ObjectName);
        return field.Matches(new(column.QualifierName, column.ObjectName)) && IsColumnBound(bound, field.Table, field.Column)
            ? new(all, "ALL", false, [field.Table], forced, field) : null;
    }

    private bool IsGroupedSummary(Call summary, ExpressionSyntax[] args)
    {
        var keys = summary.Args().TakeWhile(a => !a.IsLabel()).OfType<QualifiedNameSyntax>().ToArray();
        bool HasKey(QualifiedNameSyntax key) => keys.Any(k =>
            Names.Equal(k.QualifierName, key.QualifierName) && Names.Equal(k.ObjectName, key.ObjectName));
        var aliases = new HashSet<string>(Names.Comparer);
        foreach (var projection in summary.Projections())
            if (!aliases.Add(projection.Alias) || keys.Any(k => Names.Equal(k.ObjectName, projection.Alias))) return false;

        int i = 1;
        for (; i < args.Length && !args[i].IsLabel(); i++)
            if (args[i] is not QualifiedNameSyntax key || !HasKey(key)) return false;

        for (; i < args.Length; i += 2)
        {
            if (!args[i].IsLabel() || i + 1 >= args.Length || Unwrap(args[i + 1]) is not Call iterator ||
                !Aggregate(iterator.Function()) || iterator.ArgumentList.Arguments.Count != 2 ||
                iterator.Args() is not [Call group, var row] ||
                group.Function() != "CURRENTGROUP" || group.ArgumentList.Arguments.Count != 0 ||
                Evaluates(row) || ReadsFilterContext(row)) return false;
            foreach (var node in row.DescendantNodes().Prepend(row))
            {
                if (node is IdentifierNameSyntax or QuotedNameSyntax && node.Parent is not (Call or QualifiedNameSyntax)) return false;
                if (node is QualifiedNameSyntax field && !HasKey(field)) return false;
                if (node is BracketedNameSyntax name && name.Parent is not QualifiedNameSyntax &&
                    !aliases.Contains(name.ValueText)) return false;
            }
        }
        return true;
    }

    private bool IsFilteredAggregate(Call calculation, ExpressionSyntax predicate)
    {
        if (calculation.Function() != "CALCULATETABLE" || calculation.Args() is not [Call summary, .. var filters] ||
            summary.Function() != "SUMMARIZECOLUMNS" ||
            summary.Args() is not [QualifiedNameSyntax key, LiteralExpressionSyntax label, Call aggregate] ||
            !label.IsLabel() || Names.Equal(label.Token.ValueText, key.ObjectName) ||
            !Aggregate(aggregate.Function()) || aggregate.Args() is not [QualifiedNameSyntax value] ||
            !Names.Equal(value.QualifierName, key.QualifierName) || Evaluates(key) || Evaluates(value) ||
            !filters.All(f => !Evaluates(f) && IsColumnBound(f, key.QualifierName))) return false;

        return Unwrap(predicate) is PrefixUnaryExpressionSyntax negation && Names.Equal(negation.OperatorToken.Text, "NOT") &&
            Unwrap(negation.Operand) is Call blank && blank.Function() == "ISBLANK" &&
            blank.Args() is [BracketedNameSyntax alias] && Names.Equal(label.Token.ValueText, alias.ValueText) &&
            !IsMeasure(alias.ValueText);
    }

    private static bool IsColumnBound(ExpressionSyntax expression, string table, string? column = null)
    {
        if (Unwrap(expression) is not BinaryExpressionSyntax comparison) return false;
        if (comparison.OperatorToken.Text == "&&")
            return IsColumnBound(comparison.Left, table, column) && IsColumnBound(comparison.Right, table, column);
        return comparison.OperatorToken.Text is "=" or "==" or "<>" or "<" or "<=" or ">" or ">=" &&
            comparison.Left is QualifiedNameSyntax field && Names.Equal(field.QualifierName, table) &&
            (column is null || Names.Equal(field.ObjectName, column)) &&
            (comparison.Right is LiteralExpressionSyntax || comparison.Right is Call call &&
                (call.Function() == "TODAY" && call.Args() is [] ||
                 call.Function() == "DATE" && call.Args() is [LiteralExpressionSyntax, LiteralExpressionSyntax, LiteralExpressionSyntax]));
    }

    private void VisitInput(ExpressionSyntax input, bool trackTop)
    {
        var value = Unwrap(input);
        if (value is Call treatas && treatas.Function() == "TREATAS")
        {
            if (Hint(input) == "ignore" || Hint(treatas) == "ignore") return;
            if (Hint(input) == "target" || Hint(treatas) == "target") Visit(input, false, "target", trackTop);
            else Ambiguous(treatas);
            return;
        }
        if (value is Call filter && filter.Function() == "FILTER" && filter.Args() is [var table, .. var predicates])
        {
            VisitInput(table, trackTop);
            foreach (var predicate in predicates) VisitTableDependencies(predicate, rowPredicate: true);
            return;
        }
        if (value is VariableExpressionSyntax ||
            value is IdentifierNameSyntax id && IsVariable(id) ||
            value is Call call && call.Function() is "TOPN" or "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN"
                or "ADDMISSINGITEMS" or "CALCULATETABLE" or "SELECTCOLUMNS" or "ADDCOLUMNS" or "SUMMARIZECOLUMNS"
                or "ROW" or "VALUES" or "SUMMARIZE" or "DISTINCT" or "CALENDAR" or "CALENDARAUTO" or "DATATABLE" or "GENERATESERIES")
        {
            Visit(input, false, trackTop: trackTop);
            return;
        }
        VisitTableDependencies(input);
    }

    internal static bool Encloses(VariableDeclarationSyntax local, SyntaxNode node) =>
        local.Parent is VariableExpressionSyntax scope &&
        scope.Span.Start <= node.Span.Start && node.Span.End <= scope.Span.End &&
        local.Span.End <= node.Span.Start;

    // Inline table operations inherit the enclosing context; pre-evaluated VARs do not.
    private void VisitTableDependencies(ExpressionSyntax input, bool registerLocals = true, bool rowPredicate = false)
    {
        var consumer = input;
        // Inline rank and filter arguments can return a local table. Row predicates inherit context instead.
        while (!rowPredicate && Unwrap(consumer) is VariableExpressionSyntax scope) consumer = scope.Return.Expression;
        foreach (var dep in Dependencies(input, includeLocals: true, skipIgnored: true))
        {
            bool outerLocal = false;
            if (dep.Declaration is VariableDeclarationSyntax local && !InQueryChain(local))
            {
                if (!Encloses(local, consumer))
                {
                    if (rowPredicate && Unwrap(dep.Expression) is Call modifier && IsFilterModifier(modifier) &&
                        !PureFilter(modifier) && OnlyFilterUses(dep)) Ambiguous(modifier);
                    continue;
                }
                outerLocal = Encloses(local, input);
            }
            if (!IsTable(dep.Expression))
            {
                if (registerLocals && outerLocal) requiredLocals[dep.Expression.Span.Start] = dep;
                else if (registerLocals && ReadsFilterContext(dep.Expression)) requiredScalars.Add(dep.Expression.Span.Start);
                continue;
            }
            var hint = Hint(dep.Declaration);
            if (hint.Length == 0) hint = Hint(dep.Expression);
            // A filter-only wrapper may depend on window VARs; Dependencies visits those separately.
            if (hint != "target" && Unwrap(dep.Expression) is Call filter &&
                (PureFilter(filter) || filter.Function() is "TREATAS" or "FILTER" &&
                    filter.Args() is [var first, ..] && SafeFilterSource(first) && !ReadsFilterContext(filter)) &&
                !Evaluates(filter) && OnlyFilterUses(dep))
            {
                var tops = filter.DescendantNodes().OfType<Call>().Where(c => c.Function() == "TOPN").ToArray();
                if (tops.Length == 0) continue;
                if (filter.Args().FirstOrDefault() is { } source &&
                    tops.All(t => source.Span.Start <= t.Span.Start && t.Span.End <= source.Span.End))
                {
                    VisitInput(source, trackTop: false);
                    if (!tops.All(t => visited.Contains((t.Span.Start, false, false)))) Ambiguous(filter);
                }
                else Ambiguous(filter);
                continue;
            }
            Visit(dep.Expression, false, hint, trackTop: false);
        }
    }

    private void RegisterOutput(Call c, bool output)
    {
        if (output) Output = c;
        var computed = output && c.Function() is "SELECTCOLUMNS" or "ADDCOLUMNS" or "SUMMARIZE"
            ? ComputedColumns(c.Args()[0]) : null;
        bool complete = c.Function() != "GROUPBY" &&
            (c.Function() != "ADDCOLUMNS" || computed is not { Count: > 0 });
        if (computed is not null && !HasKnownLineage(c.Args()[0], []))
            complete = false;
        if (c.Function() == "SUMMARIZE" && computed is not null && computed.Overlaps(GroupKeys(c))) complete = false;
        foreach (var p in c.Projections())
        {
            var expr = p.Expression.WithoutIgnore();
            if (computed is not null && References(expr, computed)) complete = false;
            foreach (var dependency in Dependencies(expr, includeLocals: true, skipIgnored: true))
            {
                bool outerLocal = false;
                if (dependency.Declaration is VariableDeclarationSyntax local && !InQueryChain(local))
                {
                    if (!Encloses(local, c)) continue;
                    outerLocal = true;
                }
                var value = Unwrap(dependency.Expression);
                if (IsTable(value))
                {
                    var hint = Hint(dependency.Declaration);
                    if (hint.Length == 0) hint = Hint(dependency.Expression);
                    if (hint == "ignore") continue;
                    if (hint != "target" && value is Call filter && PureFilter(filter) &&
                        OnlyFilterUses(dependency)) continue;
                    Visit(dependency.Expression, false, hint, trackTop: false);
                    complete = false;
                }
                else
                {
                    bool readsContext = ReadsFilterContext(value);
                    if (outerLocal) requiredLocals[dependency.Expression.Span.Start] = dependency;
                    else if (readsContext) requiredScalars.Add(dependency.Expression.Span.Start);
                    if (Evaluates(value) || readsContext) complete = false;
                }
            }
            if (!output) continue;
            if (!Aliases.TryAdd(p.Alias, p.Expression)) Ambiguous(c);
            if (Evaluates(expr)) Highlights.Add(p);
        }
        if (output && complete && Highlights.Count > 0 && !Highlights.Any(p => HasAlias(c, "__hl_" + p.Alias, [])))
            HighlightSite = c;
    }

    private IEnumerable<IdentifierNameSyntax> VisibleUses(Variable dependency)
    {
        var name = dependency.Declaration is VariableDeclarationSyntax local
            ? local.Identifier.ValueText : Variables.First(pair => pair.Value == dependency).Key;
        return Tree.Root.DescendantNodes().OfType<IdentifierNameSyntax>()
            .Where(id => Names.Equal(id.ValueText, name) && Visible(id, dependency.Declaration));
    }

    private bool OnlyFilterUses(Variable dependency) =>
        VisibleUses(dependency).All(id => Writer.IsFilterArgument(ConsumerExpression(id)));

    private static bool IsFilterModifier(Call call) => call.Function() is
        "ALL" or "ALLEXCEPT" or "ALLNOBLANKROW" or "ALLSELECTED" or "REMOVEFILTERS" or "KEEPFILTERS";

    private bool SafeFilterSource(ExpressionSyntax source) => Unwrap(source) switch
    {
        TableConstructorExpressionSyntax or PrefixUnaryExpressionSyntax { OperatorToken.Text: "@" } => true,
        IdentifierNameSyntax id => Variables.TryGetValue(id.ValueText, out var variable) && Visible(id, variable.Declaration),
        // TOPN windows must also pass the source traversal check in VisitTableDependencies.
        Call c when c.Function() is "ALL" or "ALLNOBLANKROW" or "GENERATESERIES" or "CALENDAR"
            or "CALENDARAUTO" or "DATATABLE" or "TOPN" => true,
        Call c when c.Function() is "FILTER" or "SELECTCOLUMNS" or "KEEPFILTERS" &&
            c.Args() is [var first, ..] => SafeFilterSource(first),
        _ => false
    };

    private readonly Dictionary<TextSpan, bool> contextFreeLists = [];
    private readonly Dictionary<TextSpan, bool> contextReads = [];

    private bool ReadsFilterContext(ExpressionSyntax expression)
    {
        bool ContextFreeList(ExpressionSyntax right)
        {
            var resolved = ResolveInput(right);
            if (contextFreeLists.TryGetValue(resolved.Span, out var cached)) return cached;
            contextFreeLists[resolved.Span] = false;
            return contextFreeLists[resolved.Span] = resolved is PrefixUnaryExpressionSyntax { OperatorToken.Text: "@" } ||
                resolved is TableConstructorExpressionSyntax && Tables(resolved).Length == 0 &&
                !DependsOnEvaluation(resolved) && !Reads(resolved) && !resolved.DescendantNodes().OfType<Call>().Any(IsTable);
        }

        bool Reads(ExpressionSyntax root)
        {
            if (contextReads.TryGetValue(root.Span, out var cached)) return cached;
            contextReads[root.Span] = true;
            return contextReads[root.Span] = root.DescendantNodes().Prepend(root).Any(ReadsNode);
        }

        bool ReadsNode(SyntaxNode node) =>
            node is MembershipExpressionSyntax membership && !ContextFreeList(membership.Right) ||
            node is Call c && (c.Function() is "SELECTEDVALUE" or "HASONEVALUE" or "HASONEFILTER" or "ISFILTERED"
                or "ISCROSSFILTERED" or "ISINSCOPE" or "FILTERS" or "ALLSELECTED" or "ALLEXCEPT"
                or "ISEMPTY" or "CONTAINS" or "CONTAINSROW" or "CALCULATETABLE" or "FIRSTDATE" or "LASTDATE"
                or "FIRSTNONBLANK" or "LASTNONBLANK" or "FIRSTNONBLANKVALUE" or "LASTNONBLANKVALUE" ||
            // A TOPN source is visited and filtered separately, not exempted with its wrapper.
            c.Function() is "VALUES" or "DISTINCT" && !c.Ancestors().OfType<Call>().Any(parent =>
                parent.Function() == "TOPN" && parent.Args() is [_, var table, ..] && Unwrap(table).Span == c.Span));
        return Reads(expression) || Dependencies(expression, includeLocals: true, skipIgnored: true).Any(v => Reads(v.Expression));
    }

    private bool PureFilter(Call call)
    {
        if (ReadsFilterContext(call) || call.DescendantNodes().OfType<Call>().Any(c => c.Function() == "TOPN")) return false;
        var args = call.Args();
        return call.Function() switch
        {
            "ALL" or "ALLNOBLANKROW" => !DependsOnEvaluation(call),
            "KEEPFILTERS" when args is [Call inner] => PureFilter(inner),
            "TREATAS" => args.FirstOrDefault() is TableConstructorExpressionSyntax or PrefixUnaryExpressionSyntax { OperatorToken.Text: "@" }
                && !DependsOnEvaluation(args[0]),
            "FILTER" => args is [Call all, var predicate] && all.Function() == "ALL" && !DependsOnEvaluation(predicate),
            _ => false
        };
    }

    private static bool References(ExpressionSyntax expr, HashSet<string> names) =>
        names.Count > 0 && expr.DescendantNodes().Prepend(expr).OfType<BracketedNameSyntax>()
            .Any(b => b.Parent is not QualifiedNameSyntax && names.Contains(b.ValueText));

    internal static bool IsMissingItemsSource(ExpressionSyntax arg) =>
        Unwrap(arg) is IdentifierNameSyntax or Call or VariableExpressionSyntax;

    private bool HasKnownLineage(ExpressionSyntax input, Dictionary<int, bool> cache)
    {
        input = ResolveInput(input);
        if (input is QuotedNameSyntax or QualifiedNameSyntax) return true;
        if (input is IdentifierNameSyntax id)
            return Model.Schema?.Tables.Any(t => Names.Equal(t.Name, id.ValueText)) == true;
        if (input is not Call call) return false;
        if (!cache.TryAdd(input.Span.Start, false)) return cache[input.Span.Start];
        var args = call.Args();
        return cache[input.Span.Start] = call.Function() switch
        {
            "VALUES" or "CALENDAR" or "CALENDARAUTO" or "DATATABLE" or "GENERATESERIES" or "ROW" or "SUMMARIZECOLUMNS" => true,
            "TOPN" when args.Length >= 2 => HasKnownLineage(args[1], cache),
            "CALCULATETABLE" or "FILTER" or "DISTINCT" or "ADDCOLUMNS" or "SELECTCOLUMNS" or "SUMMARIZE"
                when args.Length > 0 => HasKnownLineage(args[0], cache),
            "ADDMISSINGITEMS" when args.FirstOrDefault(IsMissingItemsSource) is { } source => HasKnownLineage(source, cache),
            "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN" when args.Length == 2 => args.All(side => HasKnownLineage(side, cache)),
            _ => false
        };
    }

    private IEnumerable<Call> ProjectionLineage(ExpressionSyntax input)
    {
        HashSet<int> seen = [];
        while (seen.Add(input.Span.Start))
        {
            input = ResolveInput(input);
            if (input is not Call call) yield break;
            var args = call.Args();
            switch (call.Function())
            {
                case "TOPN" when args.Length >= 2: input = args[1]; break;
                case "CALCULATETABLE" or "FILTER" or "DISTINCT" when args.Length > 0: input = args[0]; break;
                case "ADDMISSINGITEMS" when args.FirstOrDefault(IsMissingItemsSource) is { } source:
                    input = source;
                    break;
                case "ADDCOLUMNS" or "SELECTCOLUMNS" when args.Length > 0:
                    yield return call;
                    input = args[0];
                    break;
                case "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN" when args.Length == 2:
                case "SUMMARIZECOLUMNS" or "SUMMARIZE" or "GROUPBY" or "ROW": yield return call; yield break;
                default: yield break;
            }
        }
    }

    private HashSet<string> ComputedColumns(ExpressionSyntax input, Dictionary<int, HashSet<string>>? cache = null)
    {
        cache ??= [];
        if (cache.TryGetValue(input.Span.Start, out var cached)) return cached;
        HashSet<string> names = new(Names.Comparer);
        cache.Add(input.Span.Start, names);
        foreach (var call in ProjectionLineage(input).Reverse())
        {
            if (call.Function() is "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN")
            {
                foreach (var side in call.Args()) names.UnionWith(ComputedColumns(side, cache));
                continue;
            }
            if (call.Function() == "SUMMARIZE" && call.Args().FirstOrDefault() is { } table)
                names.UnionWith(ComputedColumns(table, cache));
            var computed = call.Projections().Where(p => DependsOnEvaluation(p.Expression) ||
                ReadsFilterContext(p.Expression) || References(p.Expression, names))
                .Select(p => p.Alias).ToArray();
            if (call.Function() == "SELECTCOLUMNS") names.Clear();
            if (call.Function() == "SUMMARIZE") names.IntersectWith(GroupKeys(call));
            names.UnionWith(computed);
        }
        return names;
    }

    internal bool RankAlias(string name, Call top) => HasAlias(top.Args()[1], name, []);

    private bool HasAlias(ExpressionSyntax input, string name, HashSet<int> seen)
    {
        if (!seen.Add(input.Span.Start)) return false;
        foreach (var call in ProjectionLineage(input))
        {
            if (call.Function() is "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN")
                return call.Args().Any(side => HasAlias(side, name, seen));
            if (call.Projections().Any(p => Names.Equal(p.Alias, name))) return true;
            if (call.Function() == "SUMMARIZE") return GroupKeys(call).Contains(name);
            if (call.Function() == "SELECTCOLUMNS") break;
        }

        return false;
    }

    private static HashSet<string> GroupKeys(Call call) => call.Args().Skip(1).TakeWhile(a => !a.IsLabel())
        .OfType<BracketedNameSyntax>().Select(b => b.ValueText).ToHashSet(Names.Comparer);

    internal bool RankEvaluates(ExpressionSyntax rank, Call top) => Evaluates(rank, name => RankAlias(name, top));

    internal bool OrderEvaluates(ExpressionSyntax key) => Evaluates(key, name =>
        Aliases.ContainsKey(name) || Evaluate is not null && HasAlias(Evaluate.Expression, name, []));

    internal bool IsMeasure(string name) => localMeasures.Contains(name) || Model.IsMeasure(name);

    private void Ambiguous(SyntaxNode node)
    {
        ambiguous = true;
        diagnostics.Add(Report("DAXR2004_AMBIGUOUS_FILTER_TARGET", "Cannot infer filter scope here.",
            "Use a filterSlot parameter or a filter-target hint.", node.Span, "warning"));
    }

    internal bool Aligned(Call top)
    {
        var args = top.Args();
        if (Evaluate?.OrderBy is not { } order || order.Items.Count * 2 != args.Length - 2) return false;
        int i = 2;
        foreach (var item in order.Items)
        {
            var key = !TopAfterOutput && item.Expression is BracketedNameSyntax alias && Aliases.TryGetValue(alias.ValueText, out var source)
                ? source.WithoutIgnore() : item.Expression;
            if (!Names.Equal(key.ToString(), args[i++].ToString())) return false;
            bool asc = args[i++].ToString().ToUpperInvariant() is "1" or "ASC" or "TRUE";
            if (asc == Names.Equal(item.DirectionToken.Text, "DESC")) return false;
        }
        return true;
    }

    internal bool ComputedAfterTop(string name, Call top)
    {
        ExpressionSyntax? current = Output;
        HashSet<int> seen = [];
        while (current is not null && seen.Add(current.Span.Start))
        {
            current = ResolveInput(current);
            if (current.Span == top.Span) return false;
            if (current is not Call call) break;
            if (call.Span != Output?.Span && call.Function() is "SELECTCOLUMNS" or "ADDCOLUMNS" &&
                call.Projections().Any(p => Names.Equal(p.Alias, name))) return true;
            current = call.Args().FirstOrDefault();
        }
        return true;
    }
}
