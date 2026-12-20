using System.Text.Json;
using Semanticus.Dax.Syntax;
using Call = Semanticus.Dax.Syntax.CallExpressionSyntax;

namespace DaxInteract.Core;

internal sealed partial class Writer
{
    private readonly Dictionary<Call, HashSet<int>> removed = [];
    private readonly HashSet<int> declarations = [];

    internal static bool Empty(JsonElement? value) => value is null ||
        value.Value.ValueKind switch
        {
            JsonValueKind.Null or JsonValueKind.Undefined => true,
            JsonValueKind.Array => value.Value.GetArrayLength() == 0,
            JsonValueKind.Object => value.Value.TryReadProperty("kind", out var kind) &&
                kind.ValueKind == JsonValueKind.String && Filters.ReadString(kind) == "set" &&
                value.Value.TryReadProperty("values", out var values) && values.ValueKind == JsonValueKind.Array &&
                values.GetArrayLength() == 0,
            _ => false
        };

    private static ExpressionSyntax UnwrapSlot(ExpressionSyntax node) =>
        node.Parent is ArgumentSyntax { Parent.Parent: Call wrapper } &&
        wrapper.Function() is "KEEPFILTERS" or "NONVISUAL" && wrapper.Args().Length == 1 ? wrapper : node;

    internal static bool Compatible(PrefixUnaryExpressionSyntax node, Binding binding, Field[] fields)
    {
        var target = UnwrapSlot(node);
        var parent = FilterParent(target);
        var call = node.FirstAncestorOrSelf<Call>();
        var args = call?.Args() ?? [];
        bool constructor = call?.Function() == "TREATAS" && args.Length > 0 && args[0].Span == node.Span;
        return binding.Kind switch
        {
            "scalar" => parent is null && !constructor && target == node && ScalarCompatible(node),
            "filterValues" => constructor && fields.Length > 0 && args.Length == fields.Length + 1 &&
                args.Skip(1).Zip(fields).All(pair => pair.First is QualifiedNameSyntax q &&
                    pair.Second.Matches(new(q.QualifierName, q.ObjectName))),
            "filterTable" => parent is not null || node.Parent is VariableDeclarationSyntax or QueryVariableDefinitionSyntax,
            "filterSlot" => parent is not null && target == node,
            _ => false
        };
    }

    private static bool ScalarCompatible(ExpressionSyntax node)
    {
        var pending = new Stack<ExpressionSyntax>();
        HashSet<int> visited = [];
        pending.Push(node);
        while (pending.TryPop(out var use))
        {
            use = Plan.ConsumerExpression(use);
            if (RequiresTableOrColumn(use) || FilterParent(use) is not null) return false;
            var declaration = use.Parent;
            string? name = declaration switch
            {
                QueryVariableDefinitionSyntax v => v.Identifier.ValueText,
                VariableDeclarationSyntax v => v.Identifier.ValueText,
                _ => null
            };
            if (name is null || !visited.Add(use.Span.Start)) continue;
            foreach (var id in node.SyntaxTree.Root.DescendantNodes().OfType<IdentifierNameSyntax>())
                if (Names.Equal(id.ValueText, name) && Plan.Visible(id, declaration!)) pending.Push(id);
        }
        return true;
    }

    private static bool RequiresTableOrColumn(ExpressionSyntax node)
    {
        if (node.Parent is EvaluateStatementSyntax) return true;
        if (node.Parent is MembershipExpressionSyntax membership) return membership.Right.Span == node.Span;
        if (node.Parent is not ArgumentSyntax { Parent.Parent: Call call }) return false;
        var args = call.Args();
        int index = Array.FindIndex(args, arg => arg.Span == node.Span);
        return call.Function() switch
        {
            "TOPN" or "SAMPLE" => index == 1,
            "TOPNSKIP" => index == 2,
            "CONTAINS" => index == 0 || index % 2 == 1,
            "UNION" or "INTERSECT" or "EXCEPT" or "CROSSJOIN" or "GENERATE" or "GENERATEALL"
                or "NATURALLEFTOUTERJOIN" or "NATURALINNERJOIN" or "ADDMISSINGITEMS"
                or "CALCULATETABLE" or "VALUES" or "DISTINCT" or "ALL" or "ALLSELECTED" or "REMOVEFILTERS"
                or "KEEPFILTERS" or "NONVISUAL" or "TREATAS" => true,
            "MIN" or "MAX" when args.Length == 2 => false,
            "SUMMARIZE" or "GROUPBY" => index < 1 || !args[index - 1].IsLabel() ||
                (index - Array.FindIndex(args, a => a.IsLabel())) % 2 == 0,
            "COUNTROWS" or "FILTER" or "SELECTCOLUMNS" or "ADDCOLUMNS" or "ISEMPTY"
                or "SELECTEDVALUE" or "HASONEVALUE" or "HASONEFILTER" or "ISFILTERED" or "ISCROSSFILTERED"
                or "FILTERS" or "RELATED" or "RELATEDTABLE"
                or "STDEVX.P" or "STDEVX.S" or "VARX.P" or "VARX.S" or "PERCENTILEX.INC" or "PERCENTILEX.EXC"
                or "SUM" or "AVERAGE" or "AVERAGEA" or "MIN" or "MINA" or "MAX" or "MAXA" or "COUNT"
                or "COUNTA" or "COUNTBLANK" or "DISTINCTCOUNT" or "DISTINCTCOUNTNOBLANK" or "STDEV.S" or "STDEV.P"
                or "VAR.S" or "VAR.P" or "MEDIAN" or "PRODUCT" or "PERCENTILE.INC" or "PERCENTILE.EXC"
                or "SUMX" or "COUNTX" or "COUNTAX" or "MINX" or "MAXX" or "AVERAGEX" or "MEDIANX" or "PRODUCTX"
                or "CONCATENATEX" or "CONTAINSROW" or "RANKX" => index == 0,
            _ => false
        };
    }

    internal Filter[] Bind(Filter[] filters)
    {
        var remaining = filters.ToList();
        var values = new Dictionary<string, JsonElement>(Names.Comparer);
        foreach (var pair in request.Parameters ?? [])
            if (!values.TryAdd(pair.Key, pair.Value)) throw new Refusal($"Duplicate parameter @{pair.Key}.");
        foreach (var key in values.Keys)
            if (!plan.Parameters.Any(p => Names.Equal(p.Operand.ToString(), key))) throw new Refusal($"Unknown parameter @{key}.");
        var groups = plan.Parameters.GroupBy(p => p.Operand.ToString(), Names.Comparer)
            .OrderBy(g => plan.Bindings[g.Key] switch
            {
                { Kind: "filterSlot", Fields.Length: 0 } => 2,
                { Kind: "filterSlot" } => 1,
                _ => 0
            });
        foreach (var group in groups)
        {
            var name = group.Key;
            var binding = plan.Bindings[name];
            var fields = binding.Fields;
            int[]? TupleOrder(Predicate p)
            {
                if (binding.Kind == "scalar" || p.Kind != "set" || fields.Length < 2 ||
                    fields.Length != p.Fields.Length) return null;
                var order = fields.Select(field => Array.FindIndex(p.Fields, field.Matches)).ToArray();
                return !order.Contains(-1) && order.Distinct().Count() == fields.Length ? order : null;
            }
            bool Matches(Filter filter)
            {
                var p = filter.Predicate;
                if (p.Parameter is not null) return Names.Equal(p.Parameter, name);
                if (binding.Kind == "scalar") return false;
                if (fields.Length == 0) return binding.Kind == "filterSlot";
                return fields.Length == p.Fields.Length && (fields.Zip(p.Fields).All(pair => pair.First.Matches(pair.Second))
                    || TupleOrder(p) is not null);
            }
            var matches = remaining.Where(Matches).ToList();
            remaining.RemoveAll(Matches);
            JsonElement? supplied = values.TryGetValue(name, out var direct) ? direct : null;
            if (Empty(supplied)) supplied = null;
            if (matches.Count > 0 && supplied.HasValue) throw new Refusal($"Multiple inputs for @{name}.");
            if (matches.Count == 0 && !supplied.HasValue)
            {
                if (binding.OnEmpty == "error")
                    throw new Refusal($"Required @{name} is empty.", "DAXR2020_UNBOUND_REQUIRED_PARAMETER", group.First());
                if (binding.OnEmpty != "elide") supplied = binding.Default;
                if (Empty(supplied)) supplied = null;
                if (!supplied.HasValue && binding.OnEmpty == "useDefault")
                    throw new Refusal($"Missing default for @{name}.", node: group.First());
            }
            if (binding.Kind != "scalar" && supplied is { } value)
            {
                var compiler = new Filters(plan.Model);
                if (value.ValueKind == JsonValueKind.Array && fields.Length > 0)
                    matches.Add(compiler.Compile(new("set", Columns: fields, Values: value.EnumerateArray().ToArray())));
                else if (value.ValueKind == JsonValueKind.Object)
                {
                    Predicate predicate;
                    try { predicate = value.Deserialize(DaxJsonContext.Default.Predicate)!; }
                    catch (JsonException) { throw new Refusal($"Invalid predicate for @{name}.", node: group.First()); }
                    matches.Add(compiler.Compile(predicate));
                }
                else throw new Refusal($"Expected a predicate or a list of values for @{name}.", node: group.First());
            }
            if (matches.Any(f => f.Predicate.Mode == "replace") && Empty(binding.Default))
                throw new Refusal("Replacement requires a configured default.", node: group.First());
            for (int i = 0; i < matches.Count; i++)
            {
                var p = matches[i].Predicate;
                if (fields is [{ DataType: { } hint }] && p.Fields is [{ DataType: null } target] && target.Matches(fields[0]))
                {
                    matches[i] = new Filters(plan.Model).Compile(p, bindingType: hint);
                    continue;
                }
                if (TupleOrder(p) is not { } order) continue;
                var aligned = fields.Select((field, index) => field with
                {
                    DataType = field.DataType ?? p.Fields[order[index]].DataType
                }).ToArray();
                matches[i] = new Filters(plan.Model).Compile(p with { Columns = aligned, GroupOnKeys = null }, order);
            }
            if (matches.Any(f => fields.Length > 0 && (fields.Length != f.Predicate.Fields.Length ||
                fields.Zip(f.Predicate.Fields).Any(pair => !pair.First.Matches(pair.Second)))))
                throw new Refusal("Parameter columns do not match predicate.", node: group.First());
            foreach (var node in group)
            {
                if (binding.Kind == "scalar")
                {
                    if (matches.Count != 0 || supplied is null)
                        throw new Refusal($"Expected a scalar for @{name}.", "DAXR2020_UNBOUND_REQUIRED_PARAMETER", node);
                    Replace(node, Filters.Literal(supplied.Value, fields.Length == 1 ? Filters.TypeOf(plan.Model, fields[0]) : null));
                    trace?.Add("binding.scalar", "scalar", node, "Fill the explicit scalar parameter.");
                    continue;
                }
                ExpressionSyntax target = node;
                if (binding.Kind == "filterValues")
                {
                    target = node.FirstAncestorOrSelf<Call>()!;
                }
                if (matches.Count == 0)
                {
                    Elide(target);
                    trace?.Add("binding.elided", binding.Kind, node, "Omit the empty filter binding.");
                    continue;
                }
                if (binding.Kind != "filterSlot" && matches.Count > 1)
                    throw new Refusal("Use filterSlot for multiple predicates.", node: node);
                if (binding.Kind == "filterValues")
                {
                    if (matches[0].Constructor is not { } list || matches[0].Predicate.Mode == "nonVisual")
                        throw new Refusal("filterValues requires an included set.", node: node);
                    Replace(node, list);
                }
                else
                {
                    var slot = UnwrapSlot(target);
                    var parent = FilterParent(slot);
                    if (slot is Call wrapper)
                    {
                        if (wrapper.Function() == "KEEPFILTERS" && matches[0].Predicate.Mode != "keepFilters" ||
                            wrapper.Function() == "NONVISUAL" && parent?.Function() != "SUMMARIZECOLUMNS")
                            throw new Refusal("Conflicting filter wrapper.", node: node);
                        var match = matches[0];
                        if (parent?.Function() is "SUMMARIZECOLUMNS" or "ADDMISSINGITEMS" && match.Predicate.Mode == "keepFilters")
                            IntersectCluster(parent, match.Predicate.Fields);
                        Replace(node, wrapper.Function() == "NONVISUAL" && match.Predicate.Mode == "keepFilters"
                            ? match.Apply(match.Expression) : match.Expression);
                        trace?.Add("binding.filter", binding.Kind, node, "Fill the wrapped filter parameter.");
                        continue;
                    }
                    if (binding.Kind == "filterSlot" && parent is null ||
                        matches.Any(f => f.Predicate.Mode == "nonVisual") && parent?.Function() != "SUMMARIZECOLUMNS")
                        throw new Refusal("Expected a compatible filter argument slot.", node: node);
                    if (parent is null && target.Parent is not (VariableDeclarationSyntax or QueryVariableDefinitionSyntax))
                        throw new Refusal("Unsafe filter table location.", node: node);
                    if (parent is null && matches[0].Predicate.Mode == "keepFilters")
                    {
                        foreach (var use in Uses(target.Parent!))
                        {
                            var wrapped = UnwrapSlot(use);
                            var useParent = FilterParent(wrapped);
                            if (useParent is null || wrapped is Call w && w.Function() != "KEEPFILTERS")
                                throw new Refusal("Filter variable has a non-filter consumer.", node: use);
                            if (useParent.Function() is "SUMMARIZECOLUMNS" or "ADDMISSINGITEMS")
                                IntersectCluster(useParent, matches[0].Predicate.Fields);
                            if (wrapped == use)
                            {
                                Insert(use.Span.Start, "KEEPFILTERS(");
                                Insert(use.Span.End, ")");
                                intersected.Add(use.Span.Start);
                            }
                        }
                    }
                    if (parent?.Function() is "SUMMARIZECOLUMNS" or "ADDMISSINGITEMS")
                        foreach (var f in matches.Where(f => f.Predicate.Mode == "keepFilters"))
                            IntersectCluster(parent, f.Predicate.Fields);
                    Replace(node, string.Join(", ", matches.Select(f =>
                        parent is null ? f.Expression : f.Apply(f.Expression))));
                }
                trace?.Add("binding.filter", binding.Kind, node, "Consume filters at the explicit parameter.");
            }
        }
        foreach (var (call, indexes) in removed)
        {
            var list = call.ArgumentList.Arguments;
            if (indexes.Count == list.Count) throw new Refusal("Cannot remove every argument.", node: call);
            bool retained = false;
            for (int i = 0; i < list.Count; i++)
            {
                if (i > 0 && (!retained || indexes.Contains(i)))
                {
                    var comma = list.GetSeparator(i - 1).Span;
                    edits.Add((comma.Start, comma.End, ""));
                }
                if (indexes.Contains(i)) Replace(list[i], "");
                else retained = true;
            }
        }
        if (declarations.Count == 0) return remaining.ToArray();
        foreach (var v in plan.Tree.Root.DescendantNodes().OfType<VariableExpressionSyntax>().Where(v => !Plan.InDefinition(v)))
            if (v.Declarations.All(d => declarations.Contains(d.Span.Start)))
                edits.Add((v.Return.ReturnKeyword.Span.Start, v.Return.ReturnKeyword.Span.End, ""));
        return remaining.ToArray();
    }

    internal static bool IsFilterArgument(ExpressionSyntax e) => FilterParent(UnwrapSlot(e)) is not null;

    private static Call? FilterParent(ExpressionSyntax e)
    {
        if (e.Parent is not ArgumentSyntax { Parent.Parent: Call call }) return null;
        var args = call.Args();
        int index = Array.FindIndex(args, a => a.Span.Start == e.Span.Start);
        return call.Function() switch
        {
            "CALCULATETABLE" or "CALCULATE" when index > 0 => call,
            "SUMMARIZECOLUMNS" when index >= 0 && !args.Take(index).Any(a => a.IsLabel()) => call,
            "ADDMISSINGITEMS" when args.Take(index).Any(Plan.IsMissingItemsSource) => call,
            _ => null
        };
    }

    private IEnumerable<IdentifierNameSyntax> Uses(SyntaxNode declaration)
    {
        var name = plan.Variables.SingleOrDefault(pair => pair.Value.Declaration.Span.Start == declaration.Span.Start).Key;
        if (name is null) throw new Refusal("Unsupported local filter scope.", node: declaration);
        return plan.Tree.Root.DescendantNodes().OfType<IdentifierNameSyntax>()
            .Where(i => Names.Equal(i.ValueText, name) && Plan.Visible(i, declaration));
    }

    private void Elide(ExpressionSyntax target)
    {
        while (target.Parent is ArgumentSyntax { Parent.Parent: Call wrapper } &&
            wrapper.Function() is "KEEPFILTERS" or "NONVISUAL") target = wrapper;
        if (FilterParent(target) is { } call)
        {
            if (!removed.TryGetValue(call, out var indexes)) removed[call] = indexes = [];
            indexes.Add(Array.FindIndex(call.Args(), a => a.Span.Start == target.Span.Start));
            return;
        }
        if (target.Parent is VariableDeclarationSyntax or QueryVariableDefinitionSyntax)
        {
            var declaration = target.Parent;
            if (!declarations.Add(declaration.Span.Start)) throw new Refusal("Circular parameter binding.", node: target);
            foreach (var use in Uses(declaration)) Elide(use);
            Replace(declaration, "");
            return;
        }
        throw new Refusal("Cannot elide a non-filter argument.", "DAXR2020_UNBOUND_REQUIRED_PARAMETER", target,
            "Supply a default or use the parameter only in filter arguments.");
    }
}
