using System.Text.Json;

namespace DaxInteract.Core;

public sealed record ModelTable(string Name, bool IsHidden = false, bool IsCalculationGroup = false);
public sealed record ModelColumn(string Table, string Name, string? DataType = null,
    string? SortByColumn = null, bool IsKey = false, bool IsHidden = false);
public sealed record ModelMeasure(string Table, string Name);
public sealed record Relationship(string FromTable, string FromColumn, string ToTable, string ToColumn,
    string FromCardinality = "many", string ToCardinality = "one",
    string CrossFilterBehavior = "oneDirection", bool IsActive = true);

public sealed record ModelSchema(ModelTable[] Tables, ModelColumn[] Columns, Relationship[] Relationships,
    ModelMeasure[] Measures, bool CaseSensitive = false, string? Collation = null)
{
    internal static string? KnownDataType(string? type) => type?.ToLowerInvariant() switch
    {
        "text" => "string",
        "integer" => "int64",
        "true/false" => "boolean",
        "date" or "datetime" or "date/time" or "string" or "int64" or "double" or "decimal" or
            "boolean" or "number" or "currency" or "binary" => type,
        _ => null
    };

    public static ModelSchema FromInfoViews(JsonElement tables, JsonElement columns, JsonElement relationships,
        JsonElement measures, bool caseSensitive = false, string? collation = null)
    {
        static IEnumerable<Dictionary<string, string>> Rows(JsonElement payload)
        {
            if (payload.ValueKind == JsonValueKind.Object)
            {
                if (payload.TryReadProperty("table", out var table)) payload = table;
                if (payload.ValueKind == JsonValueKind.Object && payload.TryReadProperty("rows", out var rows)) payload = rows;
            }
            if (payload.ValueKind != JsonValueKind.Array) throw new JsonException("Expected INFO.VIEW rows.");
            foreach (var row in payload.EnumerateArray())
            {
                if (row.ValueKind != JsonValueKind.Object) throw new JsonException("Expected an INFO.VIEW row object.");
                Dictionary<string, string> values;
                try
                {
                    values = row.EnumerateObject().Where(p => p.Value.ValueKind != JsonValueKind.Null)
                        .ToDictionary(p => p.Name[(p.Name.LastIndexOf('[') + 1)..].TrimEnd(']'),
                            p => p.Value.ToString(), Names.Comparer);
                }
                catch (InvalidOperationException e) { throw new JsonException("Invalid INFO.VIEW row encoding.", e); }
                yield return values;
            }
        }

        static bool Flag(Dictionary<string, string> row, string name, bool fallback = false) =>
            row.TryGetValue(name, out var value) ? value switch
            {
                "1" => true,
                "0" => false,
                _ => bool.Parse(value)
            } : fallback;

        var schema = new ModelSchema(
            Rows(tables).Select(r => new ModelTable(r["Name"], Flag(r, "IsHidden"),
                Flag(r, "IsCalculationGroup", r.ContainsKey("CalculationGroupPrecedence")))).ToArray(),
            Rows(columns).Select(r =>
            {
                var type = r.GetValueOrDefault("DataType");
                return new ModelColumn(r["Table"], r["Name"], KnownDataType(type) ?? type,
                    r.GetValueOrDefault("SortByColumn"), Flag(r, "IsKey"), Flag(r, "IsHidden"));
            }).ToArray(),
            Rows(relationships).Select(r => new Relationship(r["FromTable"], r["FromColumn"], r["ToTable"],
                r["ToColumn"], r.GetValueOrDefault("FromCardinality", "many"), r.GetValueOrDefault("ToCardinality", "one"),
                r.GetValueOrDefault("CrossFilteringBehavior") ?? r.GetValueOrDefault("CrossFilterBehavior", "oneDirection"),
                Flag(r, "IsActive", true))).ToArray(),
            Rows(measures).Select(r => new ModelMeasure(r["Table"], r["Name"])).ToArray(), caseSensitive, collation);
        // Reject inconsistent view snapshots before a client caches them.
        _ = new ModelIndex(schema);
        return schema;
    }
}

internal sealed class ModelIndex
{
    private readonly Dictionary<string, HashSet<string>> reachable = new(Names.Comparer);
    internal ModelSchema? Schema { get; }
    internal ModelColumn? Column(Field field) => Schema?.Columns.FirstOrDefault(c =>
        Names.Equal(c.Table, field.Table) && Names.Equal(c.Name, field.Column));
    internal bool IsMeasure(string name, string? table = null) => Schema?.Measures.Any(m =>
        Names.Equal(m.Name, name) && (table is null || Names.Equal(table, m.Table))) == true;
    internal bool Reaches(string source, string target) => Names.Equal(source, target)
        || reachable.TryGetValue(source, out var targets) && targets.Contains(target);

    internal bool CanRelate(string source, string target)
    {
        if (Schema is null) return false;
        HashSet<string> seen = new(Names.Comparer);
        Queue<string> pending = new();
        pending.Enqueue(source);
        while (pending.TryDequeue(out var table))
        {
            if (!seen.Add(table)) continue;
            foreach (var r in Schema.Relationships.Where(r => r.IsActive &&
                (Names.Equal(r.ToCardinality, "one") || r.ToCardinality == "1")))
            {
                string? next = Names.Equal(r.FromTable, table) ? r.ToTable :
                    Names.Equal(r.ToTable, table) && (Names.Equal(r.FromCardinality, "one") || r.FromCardinality == "1")
                        ? r.FromTable : null;
                if (next is null) continue;
                if (Names.Equal(next, target)) return true;
                pending.Enqueue(next);
            }
        }
        return false;
    }

    internal ModelIndex(ModelSchema? schema)
    {
        Schema = schema;
        if (schema is null) return;
        if (schema.Tables is null || schema.Columns is null || schema.Measures is null || schema.Relationships is null)
            throw new ArgumentException("Model schema requires tables, columns, measures and relationships arrays.", nameof(schema));
        foreach (var t in schema.Tables)
            if (t is null || string.IsNullOrWhiteSpace(t.Name) || !reachable.TryAdd(t.Name, new(Names.Comparer)))
                throw new ArgumentException("Expected unique nonempty table names.", nameof(schema));
        if (schema.Columns.Any(c => c is null || string.IsNullOrWhiteSpace(c.Name) || c.Table is null || !reachable.ContainsKey(c.Table)) ||
            schema.Measures.Any(m => m is null || string.IsNullOrWhiteSpace(m.Name) || m.Table is null || !reachable.ContainsKey(m.Table)) ||
            schema.Relationships.Any(r => r?.FromTable is null || r.ToTable is null ||
                !reachable.ContainsKey(r.FromTable) || !reachable.ContainsKey(r.ToTable)))
            throw new ArgumentException("Model metadata references a missing table or member name.", nameof(schema));
        foreach (var r in schema.Relationships.Where(r => r.IsActive))
        {
            bool both = r.CrossFilterBehavior is not null &&
                (Names.Equal(r.CrossFilterBehavior, "bothDirections") || Names.Equal(r.CrossFilterBehavior, "both"));
            bool fromOne = Names.Equal(r.FromCardinality, "one") || r.FromCardinality == "1";
            if (both || !fromOne || Names.Equal(r.ToCardinality, "one") || r.ToCardinality == "1")
                reachable[r.ToTable].Add(r.FromTable);
            if (both || fromOne)
                reachable[r.FromTable].Add(r.ToTable);
        }
        foreach (var via in reachable.Keys)
            foreach (var targets in reachable.Values)
                if (targets.Contains(via)) targets.UnionWith(reachable[via]);
    }
}
