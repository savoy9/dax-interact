using Semanticus.Dax.Syntax;
using static Semanticus.Dax.Syntax.DaxSyntaxFacts;

namespace DaxInteract.Core;

internal sealed partial class Writer
{
    private readonly List<string?> keyTypes = [];
    private int cursorPosition;

    internal void Sort()
    {
        Define();
        var evaluate = plan.Evaluate!;
        var order = evaluate.OrderBy;
        cursorPosition = order?.Span.End ?? evaluate.Expression.Span.End;
        if (evaluate.StartAt is { } original) Replace(original, "");
        if (request.OrderBy is not { Length: > 0 } keys)
        {
            if (order is not null && request.StartAt is not null)
                foreach (var item in order.Items) keyTypes.Add(TypeOf(FieldOf(item.Expression)));
            return;
        }
        if (!plan.Analysis.Capabilities.DynamicSort || plan.Output is not { } output)
            throw new Refusal("Cannot identify a unique sortable result.", "DAXR2030_SORT", evaluate);
        List<string> outer = [], inner = [];
        void FlushRankOwner(int start)
        {
            if (!deferredRankVars.Remove(start, out var filters)) return;
            var applications = new Dictionary<Site, List<string>>();
            foreach (var (site, predicate, text) in filters)
            {
                AddApplication(applications, site, predicate, text);
                pendingRankingFilters.Remove(text);
            }
            ApplyFilters(applications);
        }

        void KeepRankVariables(ExpressionSyntax key)
        {
            if (deferredRankVars.Count == 0) return;
            FlushRankOwner(key.Span.Start);
            foreach (var variable in plan.Dependencies(key, includeLocals: true)) FlushRankOwner(variable.Expression.Span.Start);
        }

        string FilterRank(string expression, SyntaxNode target)
        {
            pendingRankingFilters.Clear();
            Injected++;
            trace?.Add("filter.rank", "ranking", target, "Apply filter context to the dynamic ranking expression.");
            return $"CALCULATE({expression}, {string.Join(", ", rankingFilters)})";
        }

        HashSet<string> resolvedKeys = new(Names.Comparer);
        foreach (var key in keys)
        {
            if (key is null) throw new Refusal("Missing sort key.", "DAXR2030_SORT", output);
            string direction = Filters.Direction(key.Direction);
            string source, projected;
            bool filterSource = false;
            Field? field = key.Column;
            if (key.Alias is { } alias && field is null && plan.Aliases.TryGetValue(alias, out var expr))
            {
                projected = QuoteBracketedName(alias);
                expr = expr.WithoutIgnore();
                ValidateRankSource(expr);
                source = RenderExpression(expr);
                field = FieldOf(expr);
                filterSource = !plan.TopAfterOutput && rankingFilters.Count != 0 &&
                    plan.Tops.SingleOrDefault() is { } cap && plan.RankEvaluates(expr, cap);
            }
            else if (field is not null && key.Alias is null)
            {
                if (string.IsNullOrWhiteSpace(field.Table) || string.IsNullOrWhiteSpace(field.Column) ||
                    plan.Model.Schema is not null && plan.Model.Column(field) is null)
                    throw new Refusal("Unknown sort column.", "DAXR2030_SORT", output);
                source = projected = field.Dax;
                var match = plan.Aliases.FirstOrDefault(pair => FieldOf(pair.Value) is { } f && field.Matches(f));
                if (match.Key is not null)
                {
                    ValidateRankSource(match.Value);
                    projected = QuoteBracketedName(match.Key);
                    source = RenderExpression(match.Value.WithoutIgnore());
                }
                else if (!resolvedKeys.Contains(field.Dax) && !IsProjected(output, field))
                    throw new Refusal("Sort column is not projected.", "DAXR2030_SORT", output);
            }
            else throw new Refusal("Expected a projected alias or column.", "DAXR2030_SORT", output);

            if (field is not null && plan.Model.Column(field)?.SortByColumn is { Length: > 0 } backing)
            {
                var sort = new Field(field.Table, backing);
                if (resolvedKeys.Contains(sort.Dax)) continue;
                if (plan.Model.Column(sort) is null) throw new Refusal("Missing SortByColumn metadata.", node: output);
                source = projected = sort.Dax;
                field = sort;
                var match = plan.Aliases.FirstOrDefault(pair => FieldOf(pair.Value) is { } f && sort.Matches(f));
                if (match.Key is not null)
                {
                    ValidateRankSource(match.Value);
                    projected = QuoteBracketedName(match.Key);
                    source = RenderExpression(match.Value.WithoutIgnore());
                }
                else if (output.Function() == "SELECTCOLUMNS")
                {
                    if (!IsProjected(output.Args()[0], sort))
                    {
                        var from = BaseTable(output.Args()[0]);
                        if (from is null || !plan.Model.CanRelate(from, sort.Table))
                            throw new Refusal("No many-to-one path for backing column.", "DAXR2030_SORT", output);
                        source = $"RELATED({sort.Dax})";
                    }
                    string name = "__ix_sort" + outer.Count;
                    if (plan.Aliases.ContainsKey(name)) throw new Refusal("Sort projection collision.", node: output);
                    Insert(output.ArgumentList.CloseParenToken.Span.Start, $", {QuoteStringLiteral(name)}, {source}");
                    projected = QuoteBracketedName(name);
                }
                else if (!IsProjected(output, sort))
                {
                    if (output.Function() != "SUMMARIZECOLUMNS" || plan.Sites.Any(s => s.Kind == "ADDMISSINGITEMS"))
                        throw new Refusal("Project the backing sort column in every grouping stage first.", "DAXR2030_SORT", output);
                    Insert(output.ArgumentList.OpenParenToken.Span.End, source + ", ");
                }
            }
            if (!resolvedKeys.Add(field?.Dax ?? projected)) continue;
            if (plan.TopAfterOutput) source = projected;
            else if (filterSource) source = FilterRank(source, plan.Tops[0]);
            keyTypes.Add(TypeOf(field));
            outer.Add($"{projected} {direction}");
            inner.Add($"{source}, {direction}");
        }
        if (plan.Tops.SingleOrDefault() is { } top)
        {
            var args = top.Args();
            if (order is not null && plan.Aligned(top))
            {
                for (int i = 1; i < order.Items.Count; i++)
                {
                    var key = order.Items[i];
                    var field = FieldOf(key.Expression);
                    if (!resolvedKeys.Add(field?.Dax ?? RenderExpression(key.Expression))) continue;
                    string dir = Names.Equal(key.DirectionToken.Text, "DESC") ? "DESC" : "ASC";
                    var rawRank = args[2 + i * 2];
                    var rank = rawRank.WithoutIgnore();
                    KeepRankVariables(rawRank);
                    if (rank.Span != rawRank.Span) KeepRankVariables(rank);
                    KeepRankVariables(key.Expression);
                    string projected = RenderExpression(key.Expression);
                    string source = RenderExpression(rank);
                    if (rankingFilters.Count > 0 && plan.RankEvaluates(rank, top))
                        source = FilterRank(source, rank);
                    if (rankingFilters.Count > 0 && plan.OrderEvaluates(key.Expression))
                        projected = FilterRank(projected, key.Expression);
                    outer.Add($"{projected} {dir}");
                    inner.Add($"{source}, {dir}");
                    keyTypes.Add(TypeOf(field));
                }
            }
            int start = args[1].Span.End, end = top.ArgumentList.CloseParenToken.Span.Start;
            // A wrapper closing at start belongs to the input table, not the old ranks.
            edits.RemoveAll(e => e.Start > start && e.End <= end);
            edits.Add((start, end, ", " + string.Join(", ", inner)));
        }
        if (pendingRankingFilters.Count > 0) throw MissingTarget();
        string clause = "ORDER BY " + string.Join(", ", outer);
        if (order is null) Insert(cursorPosition, "\n" + clause);
        else
        {
            edits.RemoveAll(e => e.Start >= order.Span.Start && e.End <= order.Span.End);
            Replace(order, clause);
        }
    }

    private void ValidateRankSource(ExpressionSyntax expression)
    {
        if (plan.TopAfterOutput || plan.Tops.SingleOrDefault() is not { } top) return;
        foreach (var node in expression.DescendantNodes().Prepend(expression))
        {
            if (node is IdentifierNameSyntax id && id.Parent is not (QualifiedNameSyntax or CallExpressionSyntax))
            {
                bool outOfScope = Plan.LocalDeclaration(id) is { } local
                    ? local.Span.Start < expression.Span.Start && !Plan.Encloses(local, top)
                    : plan.Variables.TryGetValue(id.ValueText, out var variable) && variable.Declaration.Span.End > top.Span.Start;
                if (outOfScope) throw new Refusal($"VAR {id} is not in scope at TOPN.", "DAXR2030_SORT", id);
            }
            if (node is BracketedNameSyntax b && b.Parent is not QualifiedNameSyntax)
            {
                var input = top.Args()[1];
                if (plan.ComputedAfterTop(b.ValueText, top) ||
                    !(plan.IsMeasure(b.ValueText) || plan.RankAlias(b.ValueText, top) ||
                    plan.Model.Schema?.Columns.Any(c => Names.Equal(c.Name, b.ValueText) &&
                        IsProjected(input, new(c.Table, c.Name))) == true))
                    throw new Refusal($"Cannot resolve {b} at TOPN.", "DAXR2030_SORT", b);
            }
        }
    }

    private string? TypeOf(Field? field) => field is null ? null : Filters.TypeOf(plan.Model, field);

    private Field? FieldOf(ExpressionSyntax expression)
    {
        if (expression is BracketedNameSyntax b && plan.Aliases.TryGetValue(b.ValueText, out var alias)) expression = alias;
        expression = expression.WithoutIgnore();
        if (expression is CallExpressionSyntax c && c.Function() == "RELATED" && c.Args() is [var related])
            expression = related;
        return expression is QualifiedNameSyntax q ? new(q.QualifierName, q.ObjectName) : null;
    }

    private string? BaseTable(ExpressionSyntax input, Field? field = null)
    {
        HashSet<int> seen = [];
        while (seen.Add(input.Span.Start))
        {
            input = Plan.Unwrap(input);
            if (input is QuotedNameSyntax t) return t.ValueText;
            if (input is IdentifierNameSyntax id)
            {
                if (!plan.Variables.TryGetValue(id.ValueText, out var v)) return id.ValueText;
                input = v.Expression;
                continue;
            }
            if (input is not CallExpressionSyntax c) return null;
            var args = c.Args();
            switch (c.Function())
            {
                case "TOPN" when args.Length >= 2: input = args[1]; break;
                case "ADDCOLUMNS" or "CALCULATETABLE" or "FILTER" when args.Length > 0: input = args[0]; break;
                case "DISTINCT" or "VALUES" when args.Length == 1 && args[0] is not QualifiedNameSyntax:
                    input = args[0]; break;
                case "SUMMARIZECOLUMNS" or "SUMMARIZE" or "VALUES" or "DISTINCT":
                    return field is not null && args.TakeWhile(a => !a.IsLabel()).OfType<QualifiedNameSyntax>()
                        .Any(q => field.Matches(new(q.QualifierName, q.ObjectName))) ? field.Table : null;
                default: return null;
            }
        }
        return null;
    }

    private bool IsProjected(ExpressionSyntax input, Field field) => Names.Equal(BaseTable(input, field), field.Table);

    internal DaxSyntaxTree WithCursor(Cursor cursor)
    {
        if (plan.Tops.Count > 0)
            throw new Refusal("START AT cannot advance a capped TOPN window.", "DAXR2032_CAPPED_CURSOR",
                plan.Tops[0], "Remove the cap or author the keyset predicate inside TOPN.");
        if (keyTypes.Count == 0 || cursor.Values is null || cursor.Values.Length != keyTypes.Count)
            throw new Refusal("Cursor width must match ORDER BY.", "DAXR2031_CURSOR", plan.Evaluate);
        Insert(cursorPosition, "\nSTART AT " + string.Join(", ", cursor.Values.Select((v, i) => Filters.Literal(v, keyTypes[i]))));
        return Render();
    }
}
