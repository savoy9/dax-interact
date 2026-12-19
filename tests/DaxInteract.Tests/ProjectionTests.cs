using DaxInteract.Core;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    [Theory]
    [InlineData("TREATAS({\"Key Account\"}, 'Account'[Account Type])")]
    [InlineData("FILTER(ALL('Account'), 'Account'[Key] > 0)")]
    [InlineData("TREATAS(@Types, 'Account'[Account Type])")]
    public void AuthoredFilterTablesRemainPairable(string filter)
    {
        var config = filter.Contains('@') ? new QueryConfig(new()
        {
            ["Types"] = new("filterValues", Type, J("[\"Key Account\"]"))
        }) : null;
        foreach (var projection in new[] { "ROW(", "SUMMARIZECOLUMNS('Trend Date'[Year Month], " })
        {
            var query = $"EVALUATE VAR Selected = {filter} RETURN {projection}\"Sales\", CALCULATE([Net sales EUR], Selected))";
            Assert.True(QueryLinter.Check(query, config, Schema).Capabilities.SingleQueryHighlight);
            var result = Success(query, new([DateFilter], Highlights: Account.Filters, Config: config));
            Assert.Equal("singleQuery", result.AppliedStrategy.HighlightMode);
            Assert.Contains("\"__hl_Sales\"", result.Dax);
            Assert.DoesNotContain("VAR Selected = CALCULATETABLE(", result.Dax);
        }
    }

    [Fact]
    public void DependencyHintsControlTableInjection()
    {
        const string query = """
            EVALUATE
            -- @dax-interact: ignore-filters
            VAR t = CALCULATETABLE(Invoices)
            RETURN ROW("N", COUNTROWS(t))
            """;
        var ignored = Success(query, Account);
        Assert.Contains("VAR t = CALCULATETABLE(Invoices)", ignored.Dax);
        var forced = Success(query.Replace("ignore-filters", "filter-target"), Account);
        Assert.Contains("VAR t = CALCULATETABLE(Invoices, KEEPFILTERS(", forced.Dax);
        Assert.Contains("RETURN ROW(", forced.Dax);
    }

    [Fact]
    public void ScalarDependencyDoesNotCapOrReorderOutput()
    {
        const string query = """
            EVALUATE VAR t = TOPN(1, Invoices, 'Invoices'[Billing Date], DESC)
            RETURN ROW("N", COUNTROWS(t), "X", 1)
            """;
        var sort = new InteractionRequest(OrderBy: [new("X")]);
        var result = Success(query, sort);
        Assert.Contains("TOPN(1, Invoices, 'Invoices'[Billing Date], DESC)", result.Dax);
        Assert.EndsWith("ORDER BY [X] ASC", result.Dax);
        var page = Success(query, sort with { StartAt = new([J("1")], result.StateHash!) });
        Assert.EndsWith("START AT 1", page.Dax);
        var ranked = Success(query.Replace("'Invoices'[Billing Date]", "[Invoiced EUR]"), sort with { Filters = Account.Filters });
        Assert.Contains("CALCULATE([Invoiced EUR], KEEPFILTERS(", ranked.Dax);
    }

    [Theory]
    [InlineData("-v")]
    [InlineData("+v")]
    [InlineData("NOT v")]
    public void UnaryScalarReferencesRemainVisible(string expression)
    {
        var query = $"EVALUATE VAR v = [Net sales EUR] VAR w = {expression} RETURN ROW(\"A\", w, \"B\", [Invoiced EUR])";
        var analysis = QueryLinter.Check(query, null, Schema);
        Assert.Contains(analysis.Variables, v => v.Name == "w" && v.Classification == "evaluation");
        Assert.False(analysis.Capabilities.SingleQueryHighlight);
        Assert.Equal("dualQuery", Success(query, new(Highlights: Account.Filters)).AppliedStrategy.HighlightMode);
    }

    [Fact]
    public void ParenthesizedTablesHaveSameFilterPlacement()
    {
        const string query = """EVALUATE VAR t = (CALCULATETABLE(Invoices)) RETURN ROW("N", COUNTROWS(t))""";
        Assert.Contains("VAR t = (CALCULATETABLE(Invoices, KEEPFILTERS(", Success(query, Account).Dax);
        Assert.Contains("EVALUATE (CALCULATETABLE(Invoices, KEEPFILTERS(", Success("EVALUATE (CALCULATETABLE(Invoices))", Account).Dax);
    }

    [Theory]
    [InlineData("ADDCOLUMNS(VALUES('Account'[Key]), \"Computed\", [Net sales EUR])")]
    [InlineData("SUMMARIZECOLUMNS('Account'[Key], \"Computed\", [Net sales EUR])")]
    [InlineData("SELECTCOLUMNS(Invoices, \"Computed\", [Net sales EUR])")]
    public void ComputedInputAliasPreventsPartialHighlight(string input)
    {
        var query = $"EVALUATE SELECTCOLUMNS({input}, \"Sales\", [Computed], \"Invoiced\", [Invoiced EUR])";
        Assert.False(QueryLinter.Check(query, null, Schema).Capabilities.SingleQueryHighlight);
        var result = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", result.AppliedStrategy.HighlightMode);
        Assert.DoesNotContain("__hl_", result.Dax);
    }

    [Fact]
    public void SpecificSlotPrecedesEmptyColumnsCatchAll()
    {
        const string query = "EVALUATE CALCULATETABLE(Invoices, @Rest, @Types)";
        var config = new QueryConfig(new()
        {
            ["Rest"] = new("filterSlot", Columns: []),
            ["Types"] = new("filterSlot", Type, OnEmpty: "error")
        });
        var result = Success(query, new([Account.Filters![0], DateFilter], Config: config));
        Assert.True(result.Dax!.IndexOf("'Trend Date'", StringComparison.Ordinal) <
            result.Dax.IndexOf("'Account'", StringComparison.Ordinal));
    }

    [Theory]
    [InlineData("", "SUMMARIZECOLUMNS('Account'[Key], \"S\", [Net sales EUR])", "S")]
    [InlineData("", "ADDCOLUMNS(Invoices, \"S\", [Net sales EUR])", "S")]
    [InlineData("", "SELECTCOLUMNS(Invoices, \"S\", [Net sales EUR])", "S")]
    [InlineData("", "Invoices", "Billing Date")]
    [InlineData("DEFINE MEASURE 'Invoices'[Local Sales] = [Net sales EUR] ", "Invoices", "Local Sales")]
    public void UpstreamRankResolvesInputNames(string define, string table, string name)
    {
        var query = $"{define}EVALUATE SELECTCOLUMNS(TOPN(5, {table}, [{name}], DESC), \"Sales\", [{name}])";
        var result = Success(query, new(OrderBy: [new("Sales")]));
        Assert.Contains($"TOPN(5, {table}, [{name}], ASC)", result.Dax);
        Assert.EndsWith("ORDER BY [Sales] ASC", result.Dax);
    }

    [Theory]
    [InlineData("[Invoiced EUR]", true)]
    [InlineData("[Net sales EUR] * 2", false)]
    public void RetainedRankOnlyWrapsRealMeasures(string rank, bool measure)
    {
        var query = $"EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, \"X\", 'Invoices'[Billing Date], \"Net sales EUR\", [Net sales EUR]), [X], ASC, {rank}, DESC) ORDER BY [X] ASC, {rank} DESC";
        foreach (var request in new[] { Account, Account with { OrderBy = [new("X", Direction: "desc")] } })
        {
            var result = Success(query, request);
            if (measure) Assert.Contains($"CALCULATE({rank}, KEEPFILTERS(", result.Dax);
            else Assert.Contains($", {rank}, DESC)", result.Dax);
        }
    }

    [Fact]
    public void DuplicateResolvedSortKeysUseFirstDirection()
    {
        const string query = "EVALUATE TOPN(5, SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start]), 'Trend Date'[Year Month], ASC)";
        var result = Success(query, new(OrderBy: [new(Column: Month), new(Column: new("Trend Date", "Month Start"), Direction: "desc")]));
        Assert.EndsWith("), 'Trend Date'[Month Start], ASC)\nORDER BY 'Trend Date'[Month Start] ASC", result.Dax);
    }

    [Theory]
    [InlineData("VAR v = @A RETURN v")]
    [InlineData("VAR v = @A RETURN ROW(\"N\", COUNTROWS(v))")]
    [InlineData("VAR v = @A RETURN ROW(\"N\", SUM(v))")]
    [InlineData("ROW(\"N\", SUM(@A))")]
    [InlineData("ROW(\"N\", STDEVX.P(@A, [Net sales EUR]))")]
    [InlineData("ROW(\"N\", PERCENTILEX.EXC(@A, [Net sales EUR], 0.5))")]
    [InlineData("ROW(\"N\", DISTINCTCOUNTNOBLANK(@A))")]
    public void ScalarBindingCannotFeedTableOrColumnConsumers(string expression)
    {
        var config = new QueryConfig(new() { ["A"] = new("scalar", Default: J("42")) });
        var result = DaxRewriter.Rewrite("EVALUATE " + expression, new(Config: config), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2021_BINDING");
    }

    [Fact]
    public void ScalarBindingCanSupplySummarizeExtension()
    {
        var config = new QueryConfig(new() { ["A"] = new("scalar", Default: J("42")) });
        const string query = """EVALUATE SUMMARIZE(Invoices, 'Invoices'[Customer Key], "Threshold", @A)""";
        Assert.Equal(query.Replace("@A", "42"), Success(query, new(Config: config)).Dax);
        const string viaVar = """EVALUATE VAR v = @A RETURN ROW("X", MAX(v, 0))""";
        Assert.Equal(viaVar.Replace("@A", "42"), Success(viaVar, new(Config: config)).Dax);
    }
}
