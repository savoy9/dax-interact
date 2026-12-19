using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;
using DaxInteract.Core;

namespace DaxInteract.Cli;

internal static class Program
{
    private static readonly DaxJsonContext Json = DaxJsonContext.Default;

    private static T Read<T>(string path, JsonTypeInfo<T> type) =>
        JsonSerializer.Deserialize(File.ReadAllText(path), type) ?? throw new JsonException($"Empty document: {path}");

    public static int Main(string[] args)
    {
        try
        {
            if (args.Length < 2 || args[0] is not ("check" or "rewrite" or "bench"))
                throw new ArgumentException("Usage: dax-interact check|rewrite|bench PATH [--request FILE] [--config FILE] [--schema FILE] [--strict] [--json] [--iterations N]");
            var command = args[0];
            var path = args[1];
            Dictionary<string, string> options = [];
            for (int i = 2; i < args.Length; i++)
            {
                string option = args[i];
                if (option == "--json" || option == "--strict" && command == "check") options.Add(option, "");
                else if ((option is "--config" or "--schema" || option == "--request" && command != "check" ||
                    option == "--iterations" && command == "bench") && i + 1 < args.Length)
                    options.Add(option, args[++i]);
                else throw new ArgumentException($"Invalid or incomplete option: {option}");
            }
            bool json = options.ContainsKey("--json");
            var schema = options.TryGetValue("--schema", out var file) ? Read(file, Json.ModelSchema) : null;
            var config = options.TryGetValue("--config", out file) ? Read(file, Json.QueryConfig) : null;
            if (command == "check")
            {
                if (Directory.Exists(path) && config is not null)
                    throw new ArgumentException("--config applies to a single query file, not a directory.");
                string[] paths = Directory.Exists(path)
                    ? Directory.GetFiles(path, "*.dax", SearchOption.AllDirectories).Order(StringComparer.Ordinal).ToArray()
                    : [path];
                if (paths.Length == 0) throw new ArgumentException("No .dax files found.");
                var results = paths.Select(p => new CheckResult(p, QueryLinter.Check(File.ReadAllText(p), config, schema))).ToArray();
                if (json) Console.WriteLine(JsonSerializer.Serialize(results, Json.CheckResultArray));
                else foreach (var item in results)
                    {
                        Console.WriteLine($"{item.Path}: {item.Analysis.Tier} {item.Analysis.Capabilities}");
                        Print(item.Analysis.Diagnostics);
                    }
                return results.Any(r => r.Analysis.Tier == "Incompatible" || options.ContainsKey("--strict") &&
                    r.Analysis.Diagnostics.Any(d => d.Severity == "warning")) ? 1 : 0;
            }
            if (!options.TryGetValue("--request", out file)) throw new ArgumentException("--request is required.");
            var request = Read(file, Json.InteractionRequest);
            if (config is not null && request.Config is not null) throw new ArgumentException("Supply config only once.");
            request = request with { Config = config ?? request.Config };
            string dax = File.ReadAllText(path);
            if (command == "rewrite")
            {
                var result = DaxRewriter.Rewrite(dax, request, schema);
                if (json) Console.WriteLine(JsonSerializer.Serialize(result, Json.RewriteResult));
                else
                {
                    Print(result.Diagnostics);
                    if (result.Dax is not null) Console.WriteLine(result.Dax);
                    if (result.HighlightDax is not null) Console.WriteLine("-- Highlight query\n" + result.HighlightDax);
                }
                return result.Status == "refused" ? 1 : 0;
            }
            if (!int.TryParse(options.GetValueOrDefault("--iterations", "1000"), out int iterations) || iterations < 1)
                throw new ArgumentException("Expected a positive iteration count.");
            var registry = new PreparedQueryRegistry();
            var prepared = registry.PrepareQuery(dax, request.Config, schema);
            request = request with { Config = null };
            var times = new double[iterations];
            for (int i = -50; i < iterations; i++)
            {
                long start = Stopwatch.GetTimestamp();
                var result = registry.RewritePrepared(prepared.Handle, request);
                if (result.Status == "refused") { Print(result.Diagnostics); return 1; }
                if (i >= 0) times[i] = Stopwatch.GetElapsedTime(start).TotalMilliseconds;
            }
            Array.Sort(times);
            double Percentile(double p) => times[(int)Math.Ceiling(iterations * p) - 1];
            var stats = new Benchmark(prepared.Metrics.PrepareMs, iterations, Percentile(.50), Percentile(.95), times.Average());
            Console.WriteLine(JsonSerializer.Serialize(stats, Json.Benchmark));
            return 0;
        }
        catch (Exception e) when (e is ArgumentException or IOException or JsonException or UnauthorizedAccessException)
        {
            Console.Error.WriteLine(e.Message);
            return 2;
        }
    }

    private static void Print(IEnumerable<Diagnostic> diagnostics)
    {
        foreach (var d in diagnostics)
            Console.Error.WriteLine($"{d.Span.Line}:{d.Span.Col} {d.Severity} {d.Code}: {d.Message} {d.FixHint}");
    }
}
