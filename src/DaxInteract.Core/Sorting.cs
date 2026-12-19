using Semanticus.Dax.Syntax;
using static Semanticus.Dax.Syntax.DaxSyntaxFacts;

namespace DaxInteract.Core;

internal sealed partial class Writer
{
    private int keyCount;
    private int cursorPosition;

    internal void Sort()
    {
        Define();
        var evaluate = plan.Evaluate!;
        var order = evaluate.OrderBy;
        cursorPosition = order?.Span.End ?? evaluate.Expression.Span.End;
        keyCount = order?.Items.Count ?? 0;
        if (evaluate.StartAt is { } original && (request.StartAt is not null || request.OrderBy?.Length > 0 ||
            request.Filters?.Length > 0 || request.Highlights?.Length > 0 || plan.Parameters.Count > 0))
            Replace(original, "");
        if (request.OrderBy is not { Length: > 0 } keys) return;
        if (!plan.Analysis.Capabilities.DynamicSort || plan.Output is not { } output)
            throw new Refusal("Cannot identify a unique sortable result.", "DAXR2030_SORT", evaluate);
        List<string> outer = [], inner = [];
        foreach (var key in keys)
        {
            if (key is null) throw new Refusal("Missing sort key.", "DAXR2030_SORT", output);
            string direction = Filters.Direction(key.Direction);
            string source, projected;
            Field? field = key.Column;
            if (key.Alias is { } alias && field is null && plan.Aliases.TryGetValue(alias, out var expr))
            {
                projected = QuoteBracketedName(alias);
                source = expr.ToString();
                if (expr is QualifiedNameSyntax q) field = new(q.QualifierName, q.ObjectName);
                if (plan.Tops.Count > 0 && plan.Tops[0].Span.Start < output.Span.Start) source = projected;
            }
            else if (field is not null && key.Alias is null)
            {
                if (string.IsNullOrWhiteSpace(field.Table) || string.IsNullOrWhiteSpace(field.Column) ||
                    plan.Model.Schema is not null && plan.Model.Column(field) is null)
                    throw new Refusal("Unknown sort column.", "DAXR2030_SORT", output);
                source = projected = field.Dax;
                var match = plan.Aliases.FirstOrDefault(pair => pair.Value is QualifiedNameSyntax q &&
                    field.Matches(new(q.QualifierName, q.ObjectName)));
                if (match.Key is not null) projected = QuoteBracketedName(match.Key);
                else if (!IsProjected(field)) throw new Refusal("Sort column is not projected.", "DAXR2030_SORT", output);
            }
            else throw new Refusal("Expected a projected alias or column.", "DAXR2030_SORT", output);

            if (field is not null && plan.Model.Column(field)?.SortByColumn is { Length: > 0 } backing)
            {
                var sort = new Field(field.Table, backing);
                if (plan.Model.Column(sort) is null) throw new Refusal("Missing SortByColumn metadata.", node: output);
                source = projected = sort.Dax;
                var aliasKey = plan.Aliases.FirstOrDefault(pair => pair.Value is QualifiedNameSyntax q &&
                    sort.Matches(new(q.QualifierName, q.ObjectName))).Key;
                if (aliasKey is not null) projected = QuoteBracketedName(aliasKey);
                else if (output.Function() == "SELECTCOLUMNS")
                {
                    string name = "__ix_sort" + outer.Count;
                    if (plan.Aliases.ContainsKey(name)) throw new Refusal("Sort projection collision.", node: output);
                    Insert(output.ArgumentList.CloseParenToken.Span.Start, $", {QuoteStringLiteral(name)}, {source}");
                    projected = QuoteBracketedName(name);
                }
                else if (!IsProjected(sort))
                {
                    if (output.Function() != "SUMMARIZECOLUMNS")
                        throw new Refusal("Project the backing sort column first.", node: output);
                    Insert(output.ArgumentList.OpenParenToken.Span.End, source + ", ");
                }
            }
            outer.Add($"{projected} {direction}");
            inner.Add($"{source}, {direction}");
        }
        if (plan.Tops.SingleOrDefault() is { } top)
        {
            var args = top.Args();
            edits.Add((args[1].Span.End, top.ArgumentList.CloseParenToken.Span.Start, ", " + string.Join(", ", inner)));
        }
        string clause = "ORDER BY " + string.Join(", ", outer);
        if (order is null) Insert(cursorPosition, "\n" + clause);
        else Replace(order, clause);
        keyCount = keys.Length;
    }

    private bool IsProjected(Field field) => plan.Output!.Function() switch
    {
        "SUMMARIZECOLUMNS" or "VALUES" or "SUMMARIZE" => plan.Output!.Args().OfType<QualifiedNameSyntax>()
            .Any(q => field.Matches(new(q.QualifierName, q.ObjectName))),
        "ADDCOLUMNS" => plan.Sites.Any(s => s.Node is CallExpressionSyntax c && c.Function() == "SUMMARIZECOLUMNS" &&
            c.Args().OfType<QualifiedNameSyntax>().Any(q => field.Matches(new(q.QualifierName, q.ObjectName)))),
        "CALCULATETABLE" => plan.Output!.Args()[0] is QuotedNameSyntax t && Names.Equal(t.ValueText, field.Table),
        _ => false
    };

    internal DaxSyntaxTree WithCursor(Cursor cursor)
    {
        if (keyCount == 0 || cursor.Values is null || cursor.Values.Length != keyCount)
            throw new Refusal("Cursor width must match ORDER BY.", "DAXR2031_CURSOR", plan.Evaluate);
        Insert(cursorPosition, "\nSTART AT " + string.Join(", ", cursor.Values.Select(v => Filters.Literal(v))));
        return Render();
    }
}
