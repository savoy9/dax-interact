using DaxInteract.Core;
using Semanticus.Dax.Syntax;
using Call = Semanticus.Dax.Syntax.CallExpressionSyntax;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    private const string GroupedSummary = """
        DEFINE
          VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], "V", SUM('T'[X]))
        EVALUATE
          GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))
        """;

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void GroupByFiltersTheSummaryBeforeCountingPositiveKeys(bool withSchema)
    {
        var schema = withSchema ? DateModel : null;
        var analysis = QueryAnalyzer.AnalyzeQuery(GroupedSummary, null, schema);
        Assert.Equal("Canonical", analysis.Tier);
        Assert.True(analysis.Capabilities.CrossFilter);
        Assert.False(analysis.Capabilities.SingleQueryHighlight);

        var date = DaxRewriter.Rewrite(GroupedSummary, new([SinceJanuary]), schema);
        var key = DaxRewriter.Rewrite(GroupedSummary, new([new("set", new("T", "K"), Values: [J("\"x\"")])]), schema);
        foreach (var result in new[] { date, key })
        {
            Assert.Equal(withSchema ? "ok" : "degraded", result.Status);
            Assert.Equal(1, result.AppliedStrategy.InjectedSites);
        }

        const string dateReference = """
            DEFINE VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], FILTER(ALL('T'[D]), 'T'[D] >= dt"2024-01-01"), "V", SUM('T'[X]))
            EVALUATE GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))
            """;
        const string keyReference = """
            DEFINE VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], TREATAS({ "x" }, 'T'[K]), "V", SUM('T'[X]))
            EVALUATE GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))
            """;
        Assert.Equal([("2023-12-31", 1), ("2024-01-01", 2)], PositiveKeyCounts(GroupedSummary));
        Assert.Equal([("2024-01-01", 2)], PositiveKeyCounts(dateReference));
        Assert.Equal([("2023-12-31", 1), ("2024-01-01", 1)], PositiveKeyCounts(keyReference));
        Assert.Equal(PositiveKeyCounts(dateReference), PositiveKeyCounts(date.Dax!));
        Assert.Equal(PositiveKeyCounts(keyReference), PositiveKeyCounts(key.Dax!));
    }

    [Fact]
    public void GroupByFollowsVariableAliasesButKeepsTheOutputAliasInScope()
    {
        var query = GroupedSummary.Replace("EVALUATE", "VAR H = (G)\nEVALUATE")
            .Replace("GROUPBY(G,", "GROUPBY(H,") + "\nORDER BY [N]";
        var result = Success(query, new([SinceJanuary]), DateModel);
        Assert.Equal(1, result.AppliedStrategy.InjectedSites);
        Assert.Contains("""VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], KEEPFILTERS(__ix_f1), "V", SUM('T'[X]))""", result.Dax);
        Assert.EndsWith("ORDER BY [N]", result.Dax);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ExplicitGroupByTargetUsesTheSelectedExpression(bool variable)
    {
        const string group = """GROUPBY('T', 'T'[D], "N", SUMX(CURRENTGROUP(), 'T'[X]))""";
        var query = variable
            ? $"DEFINE\n-- @dax-interact: filter-target\nVAR G = {group}\nEVALUATE G"
            : $"EVALUATE\n-- @dax-interact: filter-target\n{group}";
        var result = Success(query, new([SinceJanuary]), DateModel);
        Assert.Equal(1, result.AppliedStrategy.InjectedSites);
        Assert.Contains($"CALCULATETABLE({group}, KEEPFILTERS(__ix_f1))", result.Dax);
    }

    [Fact]
    public void ExplicitGroupByTargetDoesNotRetargetTheSummaryVariable()
    {
        var query = GroupedSummary.Replace("  GROUPBY(", "  -- @dax-interact: filter-target\n  GROUPBY(");
        var result = Success(query, new([SinceJanuary]), DateModel);
        Assert.Contains("""VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], "V", SUM('T'[X]))""", result.Dax);
        Assert.Contains("""CALCULATETABLE(GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0))), KEEPFILTERS(__ix_f1))""", result.Dax);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ExplicitGroupByTargetFallsBackFromPairedHighlights(bool variable)
    {
        const string group = """GROUPBY('T', 'T'[D], "N", SUMX(CURRENTGROUP(), 'T'[X]))""";
        var query = variable
            ? $"DEFINE\n-- @dax-interact: filter-target\nVAR G = {group}\nEVALUATE G"
            : $"EVALUATE\n-- @dax-interact: filter-target\n{group}";
        Assert.False(QueryAnalyzer.AnalyzeQuery(query, null, DateModel).Capabilities.SingleQueryHighlight);

        var request = new InteractionRequest(Highlights: [SinceJanuary]);
        var automatic = Success(query, request, DateModel);
        Assert.Equal("dualQuery", automatic.AppliedStrategy.HighlightMode);
        Assert.Contains(automatic.Diagnostics, d => d.Code == "DAXR3012_HIGHLIGHT_FALLBACK");
        Assert.Equal(query, automatic.Dax);
        Assert.Contains($"CALCULATETABLE({group}, KEEPFILTERS(__ix_hl1))", automatic.HighlightDax);
        Assert.DoesNotContain("__hl_N", automatic.HighlightDax);

        var cached = Success(query, request with { BaselineCached = true }, DateModel);
        Assert.Equal("highlightOnly", cached.AppliedStrategy.HighlightMode);
        Assert.Contains($"CALCULATETABLE({group}, KEEPFILTERS(__ix_hl1))", cached.Dax);

        var paired = DaxRewriter.Rewrite(query, request with { HighlightMode = "singleQuery" }, DateModel);
        Assert.Equal("refused", paired.Status);
        Assert.Null(paired.Dax);
        Assert.Contains(paired.Diagnostics, d => d.Code == "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT");
    }

    [Theory]
    [InlineData("VAR G =", "VAR G = UNION(SUMMARIZECOLUMNS('T'[D]), SUMMARIZECOLUMNS('T'[K])) VAR unused =")]
    [InlineData("VAR G", "VAR unused = SUM('T'[X])\n-- @dax-interact: ignore-filters\nVAR G")]
    [InlineData("GROUPBY(G,", "GROUPBY(Missing,")]
    [InlineData("GROUPBY(G,", "GROUPBY('T',")]
    [InlineData("GROUPBY(G, 'T'[D]", "GROUPBY(G, 'T'[X]")]
    [InlineData("CURRENTGROUP()", "G")]
    [InlineData("[V] >", "[Missing] >")]
    [InlineData("[V] >", "'T'[X] >")]
    [InlineData("[V] >", "IF(ISEMPTY('T'), 0, [V]) >")]
    public void GroupByRefusesAmbiguousInputs(string before, string after)
    {
        var query = GroupedSummary.Replace(before, after);
        Assert.Equal("Incompatible", QueryLinter.Check(query).Tier);
        var result = DaxRewriter.Rewrite(query, new([SinceJanuary]));
        Assert.Equal("refused", result.Status);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    // Interpret only the two-stage aggregation and inner filters in these fixtures.
    private static (string Date, int N)[] PositiveKeyCounts(string query)
    {
        var tree = DaxSyntaxTree.ParseQuery(query);
        Assert.Empty(tree.GetDiagnostics());
        var vars = tree.Root.DescendantNodes().OfType<QueryVariableDefinitionSyntax>()
            .ToDictionary(v => v.Identifier.ValueText, v => v.Initializer);
        var output = tree.Root.DescendantNodes().OfType<EvaluateStatementSyntax>().Single().Expression;
        Assert.Equal("""GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))""", output.ToString());
        var summary = Assert.IsType<Call>(vars["G"]);
        Assert.Equal("SUMMARIZECOLUMNS", summary.FunctionName);
        var args = summary.ArgumentList.Arguments.Cast<ArgumentSyntax>().Select(a => a.Expression).ToArray();
        Assert.Equal(["'T'[D]", "'T'[K]", "\"V\"", "SUM('T'[X])"],
            new[] { args[0], args[1], args[^2], args[^1] }.Select(a => a.ToString()));

        IEnumerable<(string D, string K, int X)> rows =
            [("2023-12-31", "x", 3), ("2024-01-01", "x", 2), ("2024-01-01", "x", -1), ("2024-01-01", "y", 4)];
        foreach (var arg in args[2..^2])
        {
            var filter = arg is Call { FunctionName: "KEEPFILTERS" } keep
                ? ((ArgumentSyntax)keep.ArgumentList.Arguments.Single()).Expression : arg;
            if (filter is IdentifierNameSyntax id) filter = vars[id.ValueText];
            rows = filter.ToString() switch
            {
                """TREATAS({ "x" }, 'T'[K])""" => rows.Where(r => r.K == "x"),
                """FILTER(ALL('T'[D]), 'T'[D] >= dt"2024-01-01")""" or
                """FILTER(ALL('T'[D]), NOT(ISBLANK('T'[D])) && 'T'[D] >= dt"2024-01-01T00:00:00")""" =>
                    rows.Where(r => string.CompareOrdinal(r.D, "2024-01-01") >= 0),
                _ => throw new NotSupportedException(filter.ToString())
            };
        }
        return rows.GroupBy(r => (r.D, r.K)).Select(g => (g.Key.D, V: g.Sum(r => r.X)))
            .GroupBy(r => r.D).Select(g => (g.Key, g.Count(r => r.V > 0))).ToArray();
    }
}
