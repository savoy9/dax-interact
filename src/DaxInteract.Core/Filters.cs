using System.Globalization;
using System.Text.Json;
using Semanticus.Dax.Syntax;
using static Semanticus.Dax.Syntax.DaxSyntaxFacts;

namespace DaxInteract.Core;

internal sealed class Refusal(string message, string code = "DAXR2001_INVALID_REQUEST",
    SyntaxNode? node = null, string hint = "Correct the interaction or bind an explicit parameter.") : Exception(message)
{
    internal Diagnostic Diagnostic(Plan plan) => plan.Report(code, Message, hint,
        (node ?? (SyntaxNode?)plan.Evaluate?.Expression ?? plan.Tree.Root).Span);
}

internal sealed record Filter(Predicate Predicate, string Expression, string? Constructor = null)
{
    internal string Apply(string expression) => Predicate.Mode switch
    {
        "keepFilters" => $"KEEPFILTERS({expression})",
        "nonVisual" => $"NONVISUAL({expression})",
        "replace" => expression,
        _ => throw new Refusal("Invalid application mode.")
    };
}

internal sealed class Filters(ModelIndex model)
{
    internal static string Literal(JsonElement value, string? type = null)
    {
        switch (value.ValueKind)
        {
            case JsonValueKind.Null: return "BLANK()";
            case JsonValueKind.True: return "TRUE()";
            case JsonValueKind.False: return "FALSE()";
            case JsonValueKind.Number: return value.GetRawText();
            case JsonValueKind.String:
                string s = value.GetString()!;
                if (Names.Equal(type, "datetime") || Names.Equal(type, "date"))
                {
                    if (!DateTime.TryParseExact(s, ["yyyy-MM-dd", "yyyy-MM-ddTHH:mm:ss"],
                        CultureInfo.InvariantCulture, DateTimeStyles.None, out var date))
                        throw new Refusal("Use ISO dates or second-precision local timestamps.");
                    return date.ToString("'dt\"'yyyy-MM-dd'T'HH:mm:ss'\"'", CultureInfo.InvariantCulture);
                }
                return QuoteStringLiteral(s);
            default: throw new Refusal("Expected a scalar value.");
        }
    }

    internal static string Direction(string direction) => direction?.ToUpperInvariant() switch
    {
        "ASC" => "ASC",
        "DESC" => "DESC",
        _ => throw new Refusal("Expected asc or desc.")
    };

    internal Filter[] CompileAll(Predicate[]? predicates) => (predicates ?? [])
        .Where(p => p is not { Kind: "set", Values.Length: 0 })
        .Select(p => Compile(p)).OrderBy(f => f.Expression, StringComparer.Ordinal)
        .ThenBy(f => f.Predicate.Mode, StringComparer.Ordinal).ToArray();

    internal Filter Compile(Predicate p)
    {
        if (p is null || p.Mode is not ("keepFilters" or "nonVisual" or "replace"))
            throw new Refusal("Missing predicate or invalid filter mode.");
        var fields = p.Fields;
        if (fields.Length == 0 || fields.Any(f => f is null || string.IsNullOrWhiteSpace(f.Table) ||
            string.IsNullOrWhiteSpace(f.Column) || model.Schema is not null && model.Column(f) is null))
            throw new Refusal("Expected valid filter columns.", "DAXR1002_UNKNOWN_REFERENCE");
        string columns = string.Join(", ", fields.Select(f => f.Dax));
        string col = fields[0].Dax;
        string? type = model.Column(fields[0])?.DataType;
        string Scalar(JsonElement e) => Literal(e, type);
        string Row(JsonElement e)
        {
            if (fields.Length == 1 && e.ValueKind != JsonValueKind.Array) return Scalar(e);
            if (e.ValueKind != JsonValueKind.Array || e.GetArrayLength() != fields.Length)
                throw new Refusal("Tuple width must match the number of columns.");
            var values = fields.Select((f, i) => Literal(e[i], model.Column(f)?.DataType));
            return fields.Length == 1 ? values.First() : $"({string.Join(", ", values)})";
        }

        if (p.Kind == "set" && p.Values is { Length: > 0 } values &&
            p.Operator is null or "in" or "notIn" or "tupleSet")
        {
            string list = "{ " + string.Join(", ", values.Select(Row).Distinct().Order(StringComparer.Ordinal)) + " }";
            string table = $"TREATAS({list}, {columns})";
            if (p.Operator != "notIn") return new(p, table, list);
            if (fields.Any(f => !Names.Equal(f.Table, fields[0].Table)))
                throw new Refusal("Excluded tuples must belong to one table.");
            return new(p, $"EXCEPT(ALL({columns}), {table})");
        }
        if (p.Kind == "topN")
        {
            if (p.Count <= 0 || string.IsNullOrWhiteSpace(p.OrderBy) || p.RankingFields is not { Length: > 0 })
                throw new Refusal("Ranking needs a positive count, rankingFields and orderBy.");
            var order = DaxSyntaxTree.ParseExpression(p.OrderBy);
            if (order.GetDiagnostics().Count != 0 || order.Root.DescendantTrivia().Any(t => !string.IsNullOrWhiteSpace(t.ToString()))
                || order.Root.DescendantNodes().OfType<PrefixUnaryExpressionSyntax>().Any(e => e.OperatorToken.Text == "@"))
                throw new Refusal("Expected a single ranking expression without comments or parameters.");
            foreach (var b in order.Root.DescendantNodes().OfType<BracketedNameSyntax>())
                if (model.Schema is not null && b.Parent is not QualifiedNameSyntax && !model.IsMeasure(b.ValueText))
                    throw new Refusal("Unknown ranking measure.");
            if (fields.Any(f => !Names.Equal(f.Table, fields[0].Table)))
                throw new Refusal("Ranking columns must belong to one table.");
            foreach (var q in order.Root.DescendantNodes().OfType<QualifiedNameSyntax>())
                if (model.Schema is not null && model.Column(new(q.QualifierName, q.ObjectName)) is null &&
                    !model.IsMeasure(q.ObjectName, q.QualifierName)) throw new Refusal("Unknown ranking reference.");
            var incoming = CompileAll(p.IncomingFilters);
            if (incoming.Any(f => f.Predicate.Mode != "keepFilters" || f.Predicate.Parameter is not null))
                throw new Refusal("Ranking scope accepts only intersecting filters.");
            string candidates = fields.Length == 1 ? $"VALUES({columns})"
                : $"SUMMARIZE({QuoteTableName(fields[0].Table)}, {columns})";
            string ranking = $"TOPN({p.Count}, {candidates}, CALCULATE({p.OrderBy.Trim()}), {Direction(p.Direction)})";
            if (incoming.Length > 0)
                ranking = $"CALCULATETABLE({ranking}, {string.Join(", ", incoming.Select(f => f.Apply(f.Expression)))})";
            return new(p, $"CALCULATETABLE({ranking}, REMOVEFILTERS())");
        }
        if (fields.Length != 1) throw new Refusal("Expected exactly one filter column.");
        string condition;
        switch (p.Kind)
        {
            case "range" when p.Lower.HasValue || p.Upper.HasValue:
                List<string> terms = [];
                if (p.Lower is { } lower) terms.Add($"{col} {(p.IncludeLower ? ">=" : ">")} {Scalar(lower)}");
                if (p.Upper is { } upper) terms.Add($"{col} {(p.IncludeUpper ? "<=" : "<")} {Scalar(upper)}");
                condition = string.Join(" && ", terms);
                break;
            case "blank" when p.Operator is "isBlank" or "isNotBlank":
                condition = (p.Operator == "isBlank" ? "" : "NOT ") + $"ISBLANK({col})";
                break;
            case "text" when p.Value is { ValueKind: JsonValueKind.String } text:
                string s = text.GetString()!;
                string quoted = QuoteStringLiteral(s);
                if (p.Operator == "equals" && !p.CaseSensitive && model.Schema is { CaseSensitive: false })
                    return new(p, $"TREATAS({{ {quoted} }}, {col})");
                string escaped = QuoteStringLiteral(s.Replace("~", "~~").Replace("*", "~*").Replace("?", "~?"));
                string Equal(string left) => p.CaseSensitive ? $"EXACT({left}, {quoted})"
                    : model.Schema is { CaseSensitive: false } ? $"{left} = {quoted}"
                    : $"EXACT(UPPER({left}), UPPER({quoted}))";
                condition = p.Operator switch
                {
                    "equals" => Equal(col),
                    "startsWith" => Equal($"LEFT({col}, LEN({quoted}))"),
                    "contains" when p.CaseSensitive => $"CONTAINSSTRINGEXACT({col}, {quoted})",
                    "contains" => $"CONTAINSSTRING({col}, {escaped})",
                    _ => throw new Refusal("Unsupported text comparison.")
                };
                break;
            case "datePart" when p.Part is "year" or "quarter" or "month" or "day" or "weekday" or "hour" or "minute" or "second"
                && p.Value is { ValueKind: JsonValueKind.Number } part:
                condition = $"{p.Part.ToUpperInvariant()}({col}) = {Literal(part)}";
                break;
            default: throw new Refusal($"Unsupported or incomplete {p.Kind} predicate.");
        }
        return new(p, $"FILTER(ALL({col}), {condition})");
    }
}
