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
    internal static string? TypeOf(ModelIndex model, Field field)
    {
        var type = model.Column(field)?.DataType;
        return type?.ToLowerInvariant() switch
        {
            "date" or "datetime" or "date/time" or "string" or "int64" or "double" or "decimal" or
                "boolean" or "number" or "currency" or "binary" => type,
            _ => field.DataType
        };
    }

    private static IEnumerable<string> Canonical(IEnumerable<string> items) => items.Distinct().Order(StringComparer.Ordinal);
    private static bool CanUseEquality(string term) => term.Length > 0 && !char.IsWhiteSpace(term[^1]);

    internal static string ReadString(JsonElement value)
    {
        // JsonElement defers decoding escaped UTF-16 until the string is read.
        try { return value.GetString()!; }
        catch (InvalidOperationException e) { throw new JsonException("Invalid JSON string.", e); }
    }

    internal static string Literal(JsonElement value, string? type = null)
    {
        switch (value.ValueKind)
        {
            case JsonValueKind.Null: return "BLANK()";
            case JsonValueKind.True: return "TRUE()";
            case JsonValueKind.False: return "FALSE()";
            case JsonValueKind.Number: return value.GetRawText();
            case JsonValueKind.String:
                string s = ReadString(value);
                if (Names.Equal(type, "datetime") || Names.Equal(type, "date") || Names.Equal(type, "date/time"))
                {
                    if (!DateTime.TryParseExact(s, ["yyyy-MM-dd", "yyyy-MM-ddTHH:mm:ss", "yyyy-MM-ddTHH:mm:ss.FFF"],
                        CultureInfo.InvariantCulture, DateTimeStyles.None, out var date))
                        throw new Refusal("Use ISO dates or local timestamps with at most millisecond precision.");
                    return date.ToString("'dt\"'yyyy-MM-dd'T'HH:mm:ss.FFF'\"'", CultureInfo.InvariantCulture);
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

    internal Filter Compile(Predicate p, int[]? tupleOrder = null, string? bindingType = null)
    {
        if (p is null || p.Mode is not ("keepFilters" or "nonVisual" or "replace"))
            throw new Refusal("Missing predicate or invalid filter mode.");
        var fields = p.Fields;
        if (fields.Length == 0 || fields.Any(f => f is null || string.IsNullOrWhiteSpace(f.Table) ||
            string.IsNullOrWhiteSpace(f.Column) || model.Schema is not null && model.Column(f) is null))
            throw new Refusal("Expected valid filter columns.", "DAXR1002_UNKNOWN_REFERENCE");
        var names = fields.Select(f => f.Dax);
        string columns = string.Join(", ", p.Kind == "anyOf" ? Canonical(names) : names);
        string col = fields[0].Dax;
        string? type = TypeOf(model, fields[0]) ?? bindingType;
        string Scalar(JsonElement e) => Literal(e, type);
        string Row(JsonElement e)
        {
            if (fields.Length == 1 && e.ValueKind != JsonValueKind.Array) return Scalar(e);
            if (e.ValueKind != JsonValueKind.Array || e.GetArrayLength() != fields.Length)
                throw new Refusal("Tuple width must match the number of columns.");
            var values = fields.Select((f, i) => Literal(e[tupleOrder?[i] ?? i], TypeOf(model, f) ?? bindingType));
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
            string ties = p.BreakTies ? string.Concat(fields.Select(f => $", {f.Dax}, ASC")) : "";
            string ranking = $"TOPN({p.Count}, {candidates}, CALCULATE({p.OrderBy.Trim()}), {Direction(p.Direction)}{ties})";
            if (incoming.Length > 0)
                ranking = $"CALCULATETABLE({ranking}, {string.Join(", ", incoming.Select(f => f.Apply(f.Expression)))})";
            return new(p, $"CALCULATETABLE({ranking}, REMOVEFILTERS())");
        }
        if (p.Kind == "anyOf" && p.Alternatives is { Length: > 0 } alternatives)
        {
            if (fields.Any(f => !Names.Equal(f.Table, fields[0].Table)))
                throw new Refusal("Disjunctive filters require columns from one table.");
            string Branch(Predicate[] branch)
            {
                if (branch is not { Length: > 0 }) throw new Refusal("Empty selection.");
                return "(" + string.Join(" && ", Canonical(branch.Select(term =>
                {
                    if (term?.Column is not { } field || !fields.Any(f => f.Matches(field)) ||
                        term.Mode != "keepFilters" || term.Parameter is not null)
                        throw new Refusal("Invalid selection comparison.");
                    return $"({Condition(term, field.Dax, TypeOf(model, field) ?? bindingType)})";
                }))) + ")";
            }
            return new(p, $"FILTER(ALL({columns}), {string.Join(" || ", Canonical(alternatives.Select(Branch)))})");
        }
        if (fields.Length != 1) throw new Refusal("Expected exactly one filter column.");
        if (p.Kind == "text" && p.Terms is { Length: > 1 })
            p = p with { Terms = Canonical(p.Terms).ToArray() };
        if (p is { Kind: "text", Operator: "equals", CaseSensitive: false, Negated: false } &&
            model.Schema is { CaseSensitive: false })
        {
            string? term = p.Terms switch
            {
                [var single] when !string.IsNullOrEmpty(single) => single,
                null when p.Value is { ValueKind: JsonValueKind.String } value => ReadString(value),
                _ => null
            };
            if (term is not null && CanUseEquality(term)) return new(p, $"TREATAS({{ {QuoteStringLiteral(term)} }}, {col})");
        }
        return new(p, $"FILTER(ALL({col}), {Condition(p, col, type)})");
    }

    private string Condition(Predicate p, string col, string? type)
    {
        string Scalar(JsonElement e) => Literal(e, type);
        string present = $"NOT(ISBLANK({col}))";
        switch (p.Kind)
        {
            case "set" when p.Values is { } set && p.Operator is null or "in" or "notIn":
                string membership = set.Length == 0 ? "FALSE()" : $"{col} IN {{ {string.Join(", ", Canonical(set.Select(Scalar)))} }}";
                return p.Operator == "notIn" ? $"NOT({membership})" : membership;
            case "range" when p.Lower.HasValue || p.Upper.HasValue:
                List<string> terms = [present];
                if (p.Lower is { } lower) terms.Add($"{col} {(p.IncludeLower ? ">=" : ">")} {Scalar(lower)}");
                if (p.Upper is { } upper) terms.Add($"{col} {(p.IncludeUpper ? "<=" : "<")} {Scalar(upper)}");
                return string.Join(" && ", terms);
            case "blank" when p.Operator is "isBlank" or "isNotBlank":
                return (p.Operator == "isBlank" ? "" : "NOT ") + $"ISBLANK({col})";
            case "text" when p.Terms is { Length: > 0 } && p.Match is "any" or "all":
                var matches = Canonical(p.Terms).Select(s => Compare(s ?? throw new Refusal("Expected text.")));
                string positive = $"{present} && ({string.Join(p.Match == "any" ? " || " : " && ", matches)})";
                return p.Negated ? $"NOT({positive})" : positive;
            case "text" when p.Value is { ValueKind: JsonValueKind.String } text:
                return $"{present} && {Compare(ReadString(text))}";
            case "datePart" when p.Part is "year" or "semester" or "quarter" or "month" or "day" or "weekday" or "hour" or "minute" or "second":
                string part = p.Part == "semester" ? $"INT((MONTH({col}) - 1) / 6) + 1" : $"{p.Part.ToUpperInvariant()}({col})";
                if (p.Values is { } parts && parts.All(e => e.ValueKind == JsonValueKind.Number))
                    return parts.Length == 0 ? "FALSE()" : $"{present} && ({part}) IN {{ {string.Join(", ", Canonical(parts.Select(e => Literal(e))))} }}";
                if (p.Value is not { ValueKind: JsonValueKind.Number } number) throw new Refusal("Expected a date part.");
                return $"{present} && {part} = {Literal(number)}";
            default: throw new Refusal($"Unsupported or incomplete {p.Kind} predicate.");
        }

        string Compare(string s)
        {
            string quoted = QuoteStringLiteral(s);
            string escaped = QuoteStringLiteral(s.Replace("~", "~~").Replace("*", "~*").Replace("?", "~?"));
            string Equal(string left) => p.CaseSensitive ? $"EXACT({left}, {quoted})"
                : model.Schema is { CaseSensitive: false } && CanUseEquality(s) ? $"{left} = {quoted}"
                : $"EXACT(UPPER({left}), UPPER({quoted}))";
            return p.Operator switch
            {
                "equals" => Equal(col),
                "startsWith" when !p.CaseSensitive && !CanUseEquality(s) => $"SEARCH({escaped}, {col}, 1, 0) == 1",
                "startsWith" => Equal($"LEFT({col}, LEN({quoted}))"),
                "contains" when p.CaseSensitive => $"CONTAINSSTRINGEXACT({col}, {quoted})",
                "contains" => $"CONTAINSSTRING({col}, {escaped})",
                _ => throw new Refusal("Unsupported text comparison.")
            };
        }
    }
}
