using System.Runtime.InteropServices.JavaScript;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;
using DaxInteract.Core;

namespace DaxInteract.Wasm;

public static partial class Bridge
{
    private static readonly PreparedQueryRegistry Registry = new();
    private static readonly DaxJsonContext Json = DaxJsonContext.Default;

    public static void Main() { }

    private static T Read<T>(string json, JsonTypeInfo<T> type)
    {
        try { return JsonSerializer.Deserialize(json, type) ?? throw new JsonException("Expected a non-null document."); }
        catch (InvalidOperationException e) { throw new JsonException("Invalid JSON encoding.", e); }
    }

    private static QueryConfig? Config(string? json) => json is null ? null : Read(json, Json.QueryConfig);
    private static ModelSchema? Schema(string? json) => json is null ? null : Read(json, Json.ModelSchema);

    private static string Export(Func<string> action)
    {
        try { return action(); }
        catch (Exception e) when (e is JsonException or ArgumentException or KeyNotFoundException or FormatException)
        {
            var diagnostic = new Diagnostic("DAXR1004_INVALID_REQUEST", "error", new(1, 1, 0),
                e.Message, "Check the input JSON against the DAX contract.");
            return JsonSerializer.Serialize(new RewriteResult("refused", null, null, new(null, false, [], 0),
                [diagnostic], new(0, 0, 0)), Json.RewriteResult);
        }
    }

    [JSExport]
    public static string PrepareQuery(string dax, string? configJson, string? schemaJson) =>
        Export(() => JsonSerializer.Serialize(Registry.PrepareQuery(dax, Config(configJson), Schema(schemaJson)), Json.PreparedQuery));

    [JSExport]
    public static string RewritePrepared(int handle, string requestJson) =>
        Export(() => JsonSerializer.Serialize(Registry.RewritePrepared(handle, Read(requestJson, Json.InteractionRequest)), Json.RewriteResult));

    [JSExport]
    public static bool ReleaseQuery(int handle) => Registry.Release(handle);

    [JSExport]
    public static string Rewrite(string dax, string requestJson, string? schemaJson) =>
        Export(() => JsonSerializer.Serialize(DaxRewriter.Rewrite(dax, Read(requestJson, Json.InteractionRequest), Schema(schemaJson)), Json.RewriteResult));

    [JSExport]
    public static string AnalyzeQuery(string dax, string? configJson, string? schemaJson) =>
        Export(() => JsonSerializer.Serialize(QueryLinter.Check(dax, Config(configJson), Schema(schemaJson)), Json.QueryAnalysis));

    [JSExport]
    public static string SuggestBindings(string dax, string? configJson, string? schemaJson) =>
        Export(() => JsonSerializer.Serialize(QueryAnalyzer.SuggestBindings(dax, Config(configJson), Schema(schemaJson)), Json.BindingSuggestions));

    [JSExport]
    public static string BuildSchemaFromInfoViews(string tablesJson, string columnsJson, string relationshipsJson,
        string measuresJson, bool caseSensitive, string? collation) => Export(() =>
    {
        var schema = ModelSchema.FromInfoViews(Read(tablesJson, Json.JsonElement), Read(columnsJson, Json.JsonElement),
            Read(relationshipsJson, Json.JsonElement), Read(measuresJson, Json.JsonElement), caseSensitive, collation);
        return JsonSerializer.Serialize(schema, Json.ModelSchema);
    });
}
