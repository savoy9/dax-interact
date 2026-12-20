using System.Text.Json;
using System.Text.Json.Serialization;
using static Semanticus.Dax.Syntax.DaxSyntaxFacts;

namespace DaxInteract.Core;

public sealed record Field(string Table, string Column, string? DataType = null)
{
    internal string Dax => QuoteTableName(Table) + QuoteBracketedName(Column);
    internal bool Matches(Field other) => Names.Equal(Table, other.Table) && Names.Equal(Column, other.Column);
}

public sealed record Predicate(string Kind, Field? Column = null, string? Operator = null,
    JsonElement[]? Values = null, Field[]? Columns = null, JsonElement? Value = null,
    JsonElement? Lower = null, JsonElement? Upper = null, bool IncludeLower = true, bool IncludeUpper = true,
    bool CaseSensitive = false, string? Part = null, long Count = 0, string Direction = "desc",
    string? OrderBy = null, Field[]? RankingFields = null, Predicate[]? IncomingFilters = null,
    Field[]? GroupOnKeys = null, string Mode = "keepFilters", string? Parameter = null,
    Predicate[][]? Alternatives = null, string[]? Terms = null, string Match = "any",
    bool Negated = false, bool BreakTies = false)
{
    internal Field[] Fields => GroupOnKeys is { Length: > 0 } ? GroupOnKeys :
        RankingFields is { Length: > 0 } ? RankingFields :
        Columns is { Length: > 0 } ? Columns : Column is null ? [] : [Column];
}

public sealed record Binding(string Kind, Field? Column = null, JsonElement? Default = null,
    string? OnEmpty = null, Field[]? Columns = null)
{
    internal Field[] Fields => Columns is { Length: > 0 } ? Columns : Column is null ? [] : [Column];
}
public sealed record QueryConfig(Dictionary<string, Binding>? Parameters = null);
public sealed record BindingSuggestion(string Name, Binding Binding, string Evidence, SourceSpan[] Spans, string Reason);
public sealed record BindingSuggestions(BindingSuggestion[] Suggestions, Diagnostic[] Diagnostics);
public sealed record SortKey(string? Alias = null, Field? Column = null, string Direction = "asc");
public sealed record Cursor(JsonElement[] Values, string StateHash);
public sealed record InteractionRequest(Predicate[]? Filters = null, Predicate[]? Highlights = null,
    string HighlightMode = "auto", bool BaselineCached = false, SortKey[]? OrderBy = null,
    Cursor? StartAt = null, Dictionary<string, JsonElement>? Parameters = null, QueryConfig? Config = null)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
    public bool Explain { get; init; }
}

public sealed record SourceSpan(int Line, int Col, int Length);
public sealed record Diagnostic(string Code, string Severity, SourceSpan Span, string Message, string FixHint);
public sealed record Capabilities(bool CrossFilter, bool SingleQueryHighlight, bool DynamicSort, bool TopNPaging);
public sealed record VariableAnalysis(string Name, string Classification, string[] Tables);
public sealed record QueryAnalysis(string Tier, Capabilities Capabilities, VariableAnalysis[] Variables,
    Diagnostic[] Diagnostics);
public sealed record TimingMetrics(double PrepareMs, double RewriteMs, double TotalMs);
public sealed record PreparedQuery(int Handle, QueryAnalysis Analysis, TimingMetrics Metrics);
public sealed record AppliedStrategy(string? HighlightMode, bool UsedSchema, string[] BoundParameters, int InjectedSites);
public sealed record RewriteResult(string Status, string? Dax, string? HighlightDax, AppliedStrategy AppliedStrategy,
    Diagnostic[] Diagnostics, TimingMetrics Metrics, string? StateHash = null)
{
    public RewriteExplanation? Explanation { get; init; }
}
public sealed record CheckResult(string Path, QueryAnalysis Analysis);
public sealed record Benchmark(double PrepareMs, int Iterations, double P50Ms, double P95Ms, double MeanMs);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase,
    DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull, UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow)]
[JsonSerializable(typeof(ModelSchema))]
[JsonSerializable(typeof(InteractionRequest))]
[JsonSerializable(typeof(QueryConfig))]
[JsonSerializable(typeof(BindingSuggestions))]
[JsonSerializable(typeof(PreparedQuery))]
[JsonSerializable(typeof(RewriteResult))]
[JsonSerializable(typeof(CheckResult[]))]
[JsonSerializable(typeof(Benchmark))]
[JsonSerializable(typeof(JsonElement))]
public partial class DaxJsonContext : JsonSerializerContext;

internal static class JsonProperties
{
    internal static bool TryReadProperty(this JsonElement element, string name, out JsonElement value)
    {
        // TryGetProperty can skip decoding keys of a different length. Validate all
        // names regardless of lookup order, preserving last-property-wins semantics.
        value = default;
        try
        {
            foreach (var property in element.EnumerateObject())
                if (property.Name == name) value = property.Value;
            return value.ValueKind != JsonValueKind.Undefined;
        }
        catch (InvalidOperationException e) { throw new JsonException("Invalid JSON property name.", e); }
    }
}

internal static class Names
{
    internal static readonly StringComparer Comparer = StringComparer.OrdinalIgnoreCase;
    internal static bool Equal(string? a, string? b) => Comparer.Equals(a, b);
}
