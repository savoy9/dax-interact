using System.Text.Json;
using DaxInteract.Core;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    private static RewriteExplanation Explain(string dax, InteractionRequest request, string status, ModelSchema? schema = null)
    {
        var registry = new PreparedQueryRegistry();
        var plan = registry.PrepareQuery(dax, request.Config, schema ?? Schema);
        var input = request with { Config = null };
        var plain = registry.RewritePrepared(plan.Handle, input);
        var traced = registry.RewritePrepared(plan.Handle, input with { Explain = true });
        Assert.Null(plain.Explanation);
        Assert.Null(registry.RewritePrepared(plan.Handle, input).Explanation);
        Assert.Equal(status, traced.Status);
        Assert.Equal(plain.Status, traced.Status);
        Assert.Equal(plain.Dax, traced.Dax);
        Assert.Equal(plain.HighlightDax, traced.HighlightDax);
        Assert.Equal(plain.StateHash, traced.StateHash);
        Assert.Equivalent(plain.AppliedStrategy, traced.AppliedStrategy, strict: true);
        Assert.Equal(plain.Diagnostics, traced.Diagnostics);
        return Assert.IsType<RewriteExplanation>(traced.Explanation);
    }

    [Fact]
    public void ExplanationLocatesAnchorResetAndAggregationInOriginalTemplate()
    {
        const string dax = """
            DEFINE VAR AnchorDate = CALCULATE(MAX('Trend Date'[Month Start]), REMOVEFILTERS('Trend Date'))
            EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR], "At", AnchorDate)
            """;
        var date = new Predicate("set", new("Trend Date", "Month Start"), Values: [J("\"2025-01-01\"")]);
        var explanation = Explain(dax, new([date]), "ok");
        string Source(RewriteDecision d) => dax.Split('\n')[d.Span.Line - 1].Substring(d.Span.Col - 1, d.Span.Length);
        var reset = Assert.Single(explanation.Decisions, d => d.Code == "DAXR3010_FILTER_RESET");
        Assert.Equal("scalarVariable", reset.Role);
        Assert.Equal("REMOVEFILTERS('Trend Date')", Source(reset));
        var placements = explanation.Decisions.Where(d => d.Code == "filter.evaluation").ToArray();
        Assert.Equal(2, placements.Length);
        Assert.StartsWith("CALCULATE(MAX(", Source(Assert.Single(placements, d => d.Role == "scalarVariable")));
        Assert.StartsWith("SUMMARIZECOLUMNS(", Source(Assert.Single(placements, d => d.Role == "aggregation")));
        Assert.Contains("may clear", explanation.Summary);
    }

    [Fact]
    public void ExplicitBindingAndPairedHighlightsAreShareableWithoutIdentifiersOrValues()
    {
        const string dax = """
            EVALUATE SUMMARIZECOLUMNS('SentinelTable'[SentinelField], @SentinelSlot, "SentinelAlias", [SentinelMeasure])
            """;
        var model = new ModelSchema([new("SentinelTable")], [new("SentinelTable", "SentinelField")],
            [], [new("SentinelTable", "SentinelMeasure")]);
        var predicate = new Predicate("set", new("SentinelTable", "SentinelField"), Values: [J("\"SentinelLiteral\"")]);
        var config = new QueryConfig(new() { ["SentinelSlot"] = new("filterSlot") });
        var explanation = Explain(dax, new([predicate], [predicate], Config: config), "ok", model);
        var binding = Assert.Single(explanation.Decisions, d => d.Code == "binding.filter");
        Assert.Equal("filterSlot", binding.Role);
        Assert.Equal("@SentinelSlot", dax.Substring(binding.Span.Col - 1, binding.Span.Length));
        Assert.DoesNotContain(explanation.Decisions, d => d.Code.StartsWith("filter."));
        Assert.Contains(explanation.Decisions, d => d.Code == "highlight.paired" && d.HighlightMode == "singleQuery");
        Assert.Contains(explanation.Decisions, d => d.Code == "highlight.projection");
        string shared = JsonSerializer.Serialize(explanation, DaxJsonContext.Default.RewriteExplanation);
        Assert.DoesNotContain("Sentinel", shared, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("SUMMARIZECOLUMNS", shared);
    }

    [Fact]
    public void ExplanationIdentifiesFallbackAndSeparatesOutputs()
    {
        var explanation = Explain("EVALUATE CALCULATETABLE('Invoices')", new(Account.Filters, Account.Filters), "degraded");
        Assert.Contains(explanation.Decisions, d => d.Code == "DAXR3012_HIGHLIGHT_FALLBACK" && d.HighlightMode == "dualQuery");
        Assert.Equal(["dax", "highlightDax"], explanation.Decisions.Where(d => d.Code == "filter.reachable").Select(d => d.Output));
    }

    [Fact]
    public void ExplanationGivesActionableRemedyOnlyWhenAmbiguityRefusesPlacement()
    {
        const string union = "UNION('Invoices', 'Invoices')";
        var refused = Explain("EVALUATE " + union, Account, "refused");
        var decision = Assert.Single(refused.Decisions, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        Assert.Equal(new SourceSpan(1, 10, union.Length), decision.Span);
        Assert.Contains("filter-target", refused.Summary);
        var resolved = Explain("EVALUATE\n-- @dax-interact: filter-target\n" + union, Account, "ok");
        Assert.Equal("filter.hint", Assert.Single(resolved.Decisions).Code);
    }
}
