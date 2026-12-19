using DaxInteract.Core;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    [Theory]
    [InlineData("DATESINPERIOD('Trend Date'[Month Start], DATE(2026, 1, 1), -3, MONTH)", "CALCULATE([Net sales EUR], selection)")]
    [InlineData("DATESYTD('Trend Date'[Month Start])", "CALCULATE([Net sales EUR], selection)")]
    [InlineData("(DATESYTD('Trend Date'[Month Start]))", "CALCULATE([Net sales EUR], selection)")]
    [InlineData("LOOKUPVALUE('Account'[Account Type], 'Account'[Key], 1)", "selection")]
    public void NonEvaluatingVariableDoesNotMakeOutputAmbiguous(string initializer, string value)
    {
        var query = $"""EVALUATE VAR selection = {initializer} RETURN ROW("Value", {value}, "Sales", [Net sales EUR])""";
        Assert.Equal("Canonical", QueryLinter.Check(query, null, Schema).Tier);
        var dax = Success(query, Account).Dax;
        Assert.Contains($"VAR selection = {initializer} RETURN CALCULATETABLE(ROW(", dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Theory]
    [InlineData("ALLSELECTED('Account'[Account Type])")]
    [InlineData("ALLEXCEPT('Account', 'Account'[Key])")]
    [InlineData("KEEPFILTERS(ALLSELECTED('Account'[Account Type]))")]
    public void ContextDependentCalculateFilterIsNotExempt(string filter)
    {
        var query = $"""EVALUATE VAR f = {filter} RETURN SUMMARIZECOLUMNS('Trend Date'[Month Start], "Sales", CALCULATE([Net sales EUR], f))""";
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("ranked")]
    [InlineData("ADDCOLUMNS(ranked, \"Sales\", [Net sales EUR])")]
    [InlineData("DISTINCT(ranked)")]
    [InlineData("SUMMARIZE(ranked, 'Account'[Key])")]
    [InlineData("ADDCOLUMNS(FILTER(ranked, 'Account'[Key] > 0), \"Sales\", [Net sales EUR])")]
    [InlineData("CALCULATETABLE(ranked)")]
    public void ReturnedLocalRankedTableDoesNotHideItsContextSensitiveCount(string output)
    {
        var query = $"""
            EVALUATE CALCULATETABLE(VAR ranked = TOPN(IF(HASONEVALUE('Account'[Account Type]), 1, 10),
                VALUES('Account'[Key]), 'Account'[Key], ASC) RETURN {output})
            """;
        foreach (var mode in new[] { "dualQuery", "highlightOnly" })
        {
            var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: mode), Schema);
            Assert.Null(result.Dax);
            Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
                d.FixHint == "Extract the TOPN count into a query-level VAR.");
        }
    }

    [Fact]
    public void NestedFilterAppliesContextToPrecomputedCutoff()
    {
        const string query = """
            EVALUATE VAR result = VAR ranked = TOPN(5, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC)
                VAR cutoff = [Net sales EUR] * 0.1
                RETURN ADDCOLUMNS(FILTER(ranked, [Net sales EUR] > cutoff), "Sales", [Net sales EUR])
            RETURN result
            """;
        Assert.Contains("VAR cutoff = CALCULATE([Net sales EUR] * 0.1, KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
        var highlight = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR cutoff = [Net sales EUR] * 0.1", highlight);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", highlight);
        var unknown = query.Replace("[Net sales EUR] * 0.1", "LOOKUPVALUE('Account'[Key], 'Account'[Account Type], \"Key Account\")");
        var result = DaxRewriter.Rewrite(unknown, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void LocalDateCutoffIsFilteredButNotHighlighted()
    {
        const string query = """
            EVALUATE VAR result = VAR cutoff = [Trend start month]
                RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff), "Sales", [Net sales EUR])
            RETURN result
            """;
        Assert.Contains("VAR cutoff = CALCULATE([Trend start month], KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
        var highlight = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR cutoff = [Trend start month]", highlight);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", highlight);
    }

    [Fact]
    public void NestedFilterKeepsRowScopedCutoffInRowContext()
    {
        const string query = """
            EVALUATE ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]),
                VAR cutoff = [Net sales EUR] * 0.1 RETURN [Net sales EUR] > cutoff), "Sales", [Net sales EUR])
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("CALCULATETABLE(ADDCOLUMNS(", dax);
        Assert.Contains("VAR cutoff = [Net sales EUR] * 0.1 RETURN [Net sales EUR] > cutoff", dax);
    }

    [Theory]
    [InlineData("DEFINE -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] EVALUATE ROW(\"N\", n, \"S\", [Net sales EUR])")]
    [InlineData("evaluate -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] RETURN ROW(\"N\", n, \"S\", [Net sales EUR])")]
    [InlineData("EVALUATE VAR a = 1 RETURN -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] RETURN ROW(\"N\", n, \"S\", [Net sales EUR])")]
    [InlineData("EVALUATE CALCULATETABLE( -- @dax-interact: ignore-filters\n VAR n = [Net sales EUR] RETURN ROW(\"N\", n, \"S\", [Net sales EUR]))")]
    public void PendingDeclarationReceivesKeywordHint(string query)
    {
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR n = [Net sales EUR]", dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Fact]
    public void OuterLocalProjectionDependenciesReceiveFiltersBeforeEvaluation()
    {
        const string query = """
            EVALUATE VAR result = VAR types = VALUES('Account'[Account Type])
                RETURN ROW("N", COUNTROWS(types), "Sales", [Net sales EUR])
            RETURN result
            """;
        Assert.False(QueryLinter.Check(query, null, Schema).Capabilities.SingleQueryHighlight);
        Assert.Contains("VAR types = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
        var scalar = query.Replace("VALUES('Account'[Account Type])", "[Net sales EUR]").Replace("COUNTROWS(types)", "types");
        Assert.False(QueryLinter.Check(scalar, null, Schema).Capabilities.SingleQueryHighlight);
        Assert.Contains("VAR types = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))", Success(scalar, Account).Dax);
        const string inline = """EVALUATE ROW("N", VAR types = VALUES('Account'[Account Type]) RETURN COUNTROWS(types), "Sales", [Net sales EUR])""";
        Assert.True(QueryLinter.Check(inline, null, Schema).Capabilities.SingleQueryHighlight);
    }

    [Theory]
    [InlineData("m + n")]
    [InlineData("n + m")]
    public void LiveCountDependencySurvivesIgnoredSibling(string count)
    {
        var query = $"""
            EVALUATE VAR result = VAR s = [Net sales EUR] /* @dax-interact: ignore-filters */ VAR n = s * 0
                VAR m = s RETURN TOPN({count}, VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN result
            """;
        Assert.Contains("VAR s = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
    }

    [Fact]
    public void InlineCountDoesNotWrapIgnoredLocalOrItsInputs()
    {
        const string query = """
            EVALUATE VAR result = VAR types = VALUES('Account'[Account Type])
                RETURN TOPN(VAR n = 1 /* @dax-interact: ignore-filters */ VAR k = COUNTROWS(types) RETURN n + k,
                    VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN result
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR types = VALUES('Account'[Account Type])", dax);
        Assert.Contains("TOPN(VAR n = 1 /* @dax-interact: ignore-filters */ VAR k = COUNTROWS(types) RETURN n + k", dax);
        Assert.Contains("CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(", dax);
    }

    [Fact]
    public void HighlightProtectsCutoffTableUnlessSharedWithOutput()
    {
        const string query = """
            EVALUATE VAR result = VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)
                RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff), "Sales", [Net sales EUR])
            RETURN result
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR types = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))", dax);
        Assert.Contains("VAR cutoff = CALCULATE(COUNTROWS(types), KEEPFILTERS(__ix_f1))", dax);
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "dualQuery");
        var highlight = Success(query, request).HighlightDax;
        Assert.Contains("VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)", highlight);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", highlight);
        var shared = DaxRewriter.Rewrite(query.Replace("[Net sales EUR]", "[Net sales EUR] + COUNTROWS(types)"), request, Schema);
        Assert.Null(shared.Dax);
        Assert.Contains(shared.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("LASTDATE('Invoices'[Billing Date])", "ROW(\"Days\", COUNTROWS(d))")]
    [InlineData("FIRSTNONBLANK('Invoices'[Billing Date], [Net sales EUR])", "ROW(\"Days\", COUNTROWS(d))")]
    [InlineData("LASTNONBLANK('Trend Date'[Month Start], [Net sales EUR])", "ROW(\"Sales\", CALCULATE([Net sales EUR], d))")]
    public void SingleCellTablesRetainLineage(string expression, string output)
    {
        var dax = Success($"EVALUATE VAR d = {expression} RETURN {output}", Account).Dax;
        Assert.Contains($"VAR d = CALCULATETABLE({expression}, KEEPFILTERS(", dax);
    }

    [Fact]
    public void FirstDateFilterRemainsATable()
    {
        const string query = "DEFINE VAR fd = FIRSTDATE('Trend Date'[Month Start]) EVALUATE CALCULATETABLE(Invoices, fd)";
        var dax = Success(query, Account with { Filters = [DateFilter] }).Dax;
        Assert.Contains("VAR fd = CALCULATETABLE(FIRSTDATE('Trend Date'[Month Start]), KEEPFILTERS(", dax);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ProjectedCountInheritsForcedTopTarget(bool local)
    {
        const string query = """
            EVALUATE VAR n = IF(HASONEVALUE('Account'[Account Type]), 1, 5)
            -- @dax-interact: filter-target
            VAR top = TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN SELECTCOLUMNS(top, "K", 'Account'[Key], "N", n)
            """;
        var result = Success(local ? query.Replace("EVALUATE ", "EVALUATE VAR result = ") + " RETURN result" : query, Account);
        Assert.Equal(2, result.AppliedStrategy.InjectedSites);
        Assert.Contains("VAR n = CALCULATE(IF(HASONEVALUE('Account'[Account Type]), 1, 5), KEEPFILTERS(__ix_f1))", result.Dax);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ProjectedNestedCountIsRegisteredAfterTopTraversal(bool local)
    {
        const string query = """
            EVALUATE VAR n = (VAR k = 1 RETURN IF(HASONEVALUE('Account'[Account Type]), k, 5))
            RETURN SELECTCOLUMNS(TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key], "N", n)
            """;
        var result = Success(local ? query.Replace("EVALUATE ", "EVALUATE VAR result = ") + " RETURN result" : query, Account);
        Assert.Equal("ok", result.Status);
        Assert.Contains("VAR n = CALCULATE((VAR k = 1 RETURN IF(HASONEVALUE('Account'[Account Type]), k, 5)), KEEPFILTERS(__ix_f1))", result.Dax);
    }

    [Theory]
    [InlineData("CALCULATETABLE(Invoices, FILTER(t, [X] > 100))")]
    [InlineData("ROW(\"Rows\", COUNTROWS(t), \"Sales\", [Net sales EUR])")]
    public void EarlierRowScopedScalarDoesNotAcquireContextTransition(string output)
    {
        var query = $"""
            EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), "X", VAR total = SUM('Invoices'[Net Invoice Value]) RETURN total)
            RETURN {output}
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR total = SUM('Invoices'[Net Invoice Value]) RETURN total", dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Theory]
    [InlineData("TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC)")]
    [InlineData("FILTER(TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC), TRUE())")]
    [InlineData("VAR t = TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC) RETURN DISTINCT(CALCULATETABLE(t))")]
    public void ForcedProjectionSortRewritesTheInputCapUsingTheSourceMeasure(string input)
    {
        var query = $"""
            EVALUATE
            -- @dax-interact: filter-target
            ADDCOLUMNS({input}, "Sales", [Net sales EUR])
            """;
        var sort = new InteractionRequest(OrderBy: [new(Alias: "Sales", Direction: "asc")]);
        var first = Success(query, sort);
        Assert.Contains("TOPN(5, VALUES('Account'[Key]), [Net sales EUR], ASC)", first.Dax);
        Assert.EndsWith("ORDER BY [Sales] ASC", first.Dax);
        var page = sort with { StartAt = new([J("5")], first.StateHash!) };
        Assert.Contains(DaxRewriter.Rewrite(query, page, Schema).Diagnostics, d => d.Code == "DAXR2032_CAPPED_CURSOR");
    }

    [Fact]
    public void ForcedSortRejectsMultipleCapsButNotPredicateWindows()
    {
        const string prefix = "EVALUATE\n-- @dax-interact: filter-target\n";
        const string inner = "TOPN(10, VALUES('Account'[Key]), 'Account'[Key], DESC)";
        var sort = new InteractionRequest(OrderBy: [new(Alias: "Sales")]);
        var ambiguous = $"""{prefix}ADDCOLUMNS(TOPN(5, {inner}, [Net sales EUR], DESC), "Sales", [Net sales EUR])""";
        var result = DaxRewriter.Rewrite(ambiguous, sort, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2030_SORT");
        var predicate = $"""{prefix}ADDCOLUMNS(FILTER(VALUES('Account'[Key]), 'Account'[Key] IN {inner}), "Sales", [Net sales EUR])""";
        Assert.Contains(inner, Success(predicate, sort).Dax);
    }

    [Fact]
    public void MovedRankExpressionRequiresLexicallyVisibleLocal()
    {
        const string query = """
            EVALUATE VAR result = VAR ranked = TOPN(5, VALUES('Account'[Key]), 'Account'[Key], DESC)
                VAR factor = 2 RETURN ADDCOLUMNS(ranked, "Sales", [Net sales EUR] * factor)
            RETURN result
            """;
        var sort = new InteractionRequest(OrderBy: [new(Alias: "Sales", Direction: "asc")]);
        var result = DaxRewriter.Rewrite(query, sort, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2030_SORT" && d.Message.Contains("factor"));
        var valid = query.Replace("VAR factor = 2 RETURN", "RETURN").Replace("VAR ranked", "VAR factor = 2 VAR ranked");
        Assert.Contains("[Net sales EUR] * factor, ASC)", Success(valid, sort).Dax);
    }

    [Theory]
    [InlineData("VAR maxN = [Invoice line count] RETURN GENERATESERIES(1, maxN)")]
    [InlineData("VAR maxD = [Trend end month] RETURN CALENDAR(DATE(2020, 1, 1), maxD)")]
    public void ForcedProjectionProtectsLocalSeriesBounds(string input)
    {
        var query = $"EVALUATE\n-- @dax-interact: filter-target\nADDCOLUMNS({input}, \"Sales\", [Net sales EUR])";
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("UPPER(SELECTEDVALUE('Account'[Account Type]))")]
    [InlineData("YEAR(LASTDATE('Invoices'[Billing Date]))")]
    public void UnsupportedContextReadingFilterScalarIsRefused(string value)
    {
        var query = $"EVALUATE VAR cutoff = {value} RETURN DISTINCT(FILTER(VALUES('Account'[Key]), 'Account'[Key] > cutoff))";
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void RankLocalTableDoesNotAcquireContextTransition()
    {
        const string rank = "VAR t = VALUES('Invoices'[Billing Date]) RETURN IF(ISEMPTY(t), 1, 0)";
        var query = $"EVALUATE TOPN(5, VALUES('Account'[Key]), {rank}, DESC)";
        var dax = Success(query, Account).Dax;
        Assert.Contains(rank, dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Fact]
    public void ForcedProjectionCannotHighlightItsLocalCutoff()
    {
        const string query = """
            EVALUATE
            -- @dax-interact: filter-target
            ADDCOLUMNS(VAR cutoff = [Net sales EUR] * 0.1
                RETURN FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff), "Sales", [Net sales EUR])
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("VAR datesSeen = VALUES('Invoices'[Billing Date]) RETURN COUNTROWS(datesSeen)")]
    [InlineData("VAR rowTbl = ROW(\"V\", SUM('Invoices'[Net Invoice Value])) RETURN COUNTROWS(rowTbl)")]
    public void RowLocalTablesInEarlierProjectionDoNotAcquireContextTransition(string projection)
    {
        var query = $"""
            EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), "X", {projection})
            RETURN CALCULATETABLE(Invoices, FILTER(t, [X] > 100))
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains(projection, dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Fact]
    public void FilterPredicateKeepsLocalTableAndScalarInRowContext()
    {
        const string predicate = """
            VAR rowTotal = SUM('Invoices'[Net Invoice Value])
            VAR innerTbl = ADDCOLUMNS(VALUES('Invoices'[Billing Date]), "V", rowTotal)
            RETURN COUNTROWS(innerTbl) > 0
            """;
        var query = $"""EVALUATE ADDCOLUMNS(FILTER(VALUES('Account'[Key]), {predicate}), "Sales", [Net sales EUR])""";
        var dax = Success(query, Account).Dax;
        Assert.Contains(predicate, dax);
        Assert.Contains("KEEPFILTERS(", dax);
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "dualQuery");
        Assert.Contains(predicate, Success(query, request).HighlightDax);
        const string dates = "VAR staticDates = CALENDAR(DATE(2020, 1, 1), DATE(2020, 12, 31)) RETURN COUNTROWS(staticDates) > 0";
        Assert.Contains(dates, Success(query.Replace(predicate, dates), request).HighlightDax);
    }

    [Theory]
    [InlineData("[Trend end month]")]
    [InlineData("LASTDATE('Invoices'[Billing Date])")]
    public void SharedCalendarBoundCannotBeHighlighted(string value)
    {
        var query = $"""
            EVALUATE VAR cutoff = {value}
            RETURN SELECTCOLUMNS(CALENDAR(DATE(2020, 1, 1), cutoff), "End", cutoff, "Sales", [Net sales EUR])
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("[Trend end month]", "SELECTCOLUMNS(CALENDAR(DATE(2020, 1, 1), cutoff), \"Sales\", [Net sales EUR])")]
    [InlineData("[Invoice line count]", "SELECTCOLUMNS(GENERATESERIES(1, cutoff), \"Sales\", [Net sales EUR])")]
    [InlineData("[Trend end month]", "TOPN(5, CALENDAR(DATE(2020, 1, 1), cutoff), [Net sales EUR], DESC)")]
    public void ProjectionAndTopPreserveEvaluatingBounds(string value, string output)
    {
        var query = $"EVALUATE VAR cutoff = {value} RETURN {output}";
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains($"VAR cutoff = {value} RETURN", highlighted);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", highlighted);
    }

    [Theory]
    [InlineData("FIRSTNONBLANK('Trend Date'[Month Start], [Net sales EUR])", "FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff)")]
    [InlineData("LASTDATE('Invoices'[Billing Date])", "CALENDAR(DATE(2020, 1, 1), cutoff)")]
    [InlineData("LASTDATE('Invoices'[Billing Date])", "GENERATESERIES(1, COUNTROWS(cutoff))")]
    public void TableGrainBoundsAreFilteredButNotHighlighted(string bound, string input)
    {
        var query = $"""EVALUATE VAR cutoff = {bound} RETURN ADDCOLUMNS({input}, "Sales", [Net sales EUR])""";
        Assert.Contains($"VAR cutoff = CALCULATETABLE({bound}, KEEPFILTERS(", Success(query, Account).Dax);
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains($"VAR cutoff = {bound} RETURN", highlighted);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", highlighted);
    }

    [Fact]
    public void TableCutoffSharedWithProjectionRefusesHighlight()
    {
        const string query = """
            EVALUATE VAR cutoff = LASTDATE('Invoices'[Billing Date])
            RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start] >= cutoff),
                "Sales", [Net sales EUR] + COUNTROWS(cutoff))
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void SharedMembershipListsDoNotExpandExponentially()
    {
        var levels = Enumerable.Range(1, 16).Select(i =>
            $"VAR sel{i} = {{1 IN sel{i - 1}, 2 IN sel{i - 1}}}");
        var query = "DEFINE VAR sel0 = {1, 2}\n" + string.Join("\n", levels) +
            "\nVAR f = FILTER(ALL('Account'[Key]), 'Account'[Key] IN sel16) EVALUATE CALCULATETABLE(Invoices, f)";
        var registry = new PreparedQueryRegistry();
        var prepared = registry.PrepareQuery(query, null, Schema);
        Assert.Equal("Canonical", prepared.Analysis.Tier);
        // Allow for cold JIT and busy runners while catching the multi-second exponential path.
        Assert.True(prepared.Metrics.PrepareMs < 1000, $"Analysis took {prepared.Metrics.PrepareMs} ms");
        Assert.Contains("KEEPFILTERS(", registry.RewritePrepared(prepared.Handle, Account).Dax);
    }

    [Theory]
    [InlineData("CONTAINS('Account', 'Account'[Account Type], \"Other\")")]
    [InlineData("ISEMPTY('Account')")]
    public void ContextReadingQueryScalarReceivesHighlight(string expression)
    {
        var query = $"""EVALUATE VAR hasOther = {expression} RETURN ROW("Sales", IF(hasOther, [Net sales EUR], 0))""";
        var result = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", result.AppliedStrategy.HighlightMode);
        Assert.Contains($"VAR hasOther = CALCULATE({expression}, KEEPFILTERS(__ix_hl1))", result.HighlightDax);
    }

    [Theory]
    [InlineData("CALCULATETABLE(-- @dax-interact: ignore-filters\n VAR n = COUNTROWS(VALUES('Account'[Account Type])) RETURN ADDCOLUMNS(TOPN(n, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC), \"Sales\", [Net sales EUR]))")]
    [InlineData("ADDCOLUMNS(/* @dax-interact: ignore-filters */ VAR k = COUNTROWS(VALUES('Account'[Account Type])) RETURN TOPN(k, VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])")]
    [InlineData("\n-- @dax-interact: filter-target\nADDCOLUMNS(/* @dax-interact: ignore-filters */ VAR k = COUNTROWS(VALUES('Account'[Account Type])) RETURN TOPN(k, VALUES('Account'[Key]), 'Account'[Key], ASC), \"Sales\", [Net sales EUR])")]
    public void IgnoredLocalCountCannotInheritEnclosingHighlight(string output)
    {
        foreach (var mode in new[] { "dualQuery", "highlightOnly" })
        {
            var result = DaxRewriter.Rewrite($"EVALUATE {output}", new(Highlights: Account.Filters, HighlightMode: mode), Schema);
            Assert.Null(result.Dax);
            Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
                d.FixHint == "Extract the TOPN count into a query-level VAR.");
        }
    }

    [Theory]
    [InlineData("-- @dax-interact: filter-target\n", "ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff), \"Sales\", [Net sales EUR])")]
    [InlineData("", "DISTINCT(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff))")]
    public void EnclosingTargetCannotBypassCutoffProtection(string hint, string output)
    {
        var query = $"EVALUATE\n{hint}CALCULATETABLE(VAR cutoff = [Net sales EUR] * 0.1 RETURN {output})";
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void SummarizeProtectsLocalFilterCutoff()
    {
        const string query = """
            EVALUATE VAR result = VAR cutoff = [Net sales EUR] * 0.1
                RETURN SUMMARIZE(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff),
                    'Trend Date'[Month Start], "Sales", [Net sales EUR])
            RETURN result
            """;
        var dax = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR cutoff = [Net sales EUR] * 0.1", dax);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", dax);
    }

    [Theory]
    [InlineData("MAX('Account'[Account Type])", "CALCULATETABLE(Invoices, FILTER(ALL('Account'[Account Type]), 'Account'[Account Type] IN { x }))")]
    [InlineData("MAX('Account'[Account Type])", "CALCULATETABLE(Invoices, TREATAS({ x }, 'Account'[Account Type]))")]
    [InlineData("[Net sales EUR]", "TOPN(5, VALUES('Account'[Key]), IF([Net sales EUR] > x, 1, 0), DESC)")]
    public void AuxiliaryArgumentsFilterPrecomputedLocalScalar(string value, string output)
    {
        var query = $"EVALUATE VAR result = VAR x = {value} RETURN {output} RETURN result";
        Assert.Contains($"VAR x = CALCULATE({value}, KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("", "HASONEVALUE('Account'[Account Type])")]
    [InlineData("VAR amount = [Net sales EUR] RETURN", "amount")]
    public void ComputedInnerColumnDisablesOuterPairing(string declaration, string expression)
    {
        var query = $"""
            EVALUATE VAR result = {declaration} ADDCOLUMNS(
                ADDCOLUMNS(VALUES('Account'[Key]), "Flag", {expression}), "Sales", [Net sales EUR])
            RETURN result
            """;
        Assert.False(QueryLinter.Check(query, null, Schema).Capabilities.SingleQueryHighlight);
    }

    [Fact]
    public void ContextReadingOuterScalarRequiresSeparateHighlightQuery()
    {
        const string query = """
            EVALUATE VAR result = VAR oneType = HASONEVALUE('Account'[Account Type])
                RETURN ROW("Sales", IF(oneType, [Net sales EUR], 0))
            RETURN result
            """;
        Assert.False(QueryLinter.Check(query, null, Schema).Capabilities.SingleQueryHighlight);
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "singleQuery");
        Assert.Equal("refused", DaxRewriter.Rewrite(query, request, Schema).Status);
        var result = Success(query, request with { HighlightMode = "auto" });
        Assert.Equal("dualQuery", result.AppliedStrategy.HighlightMode);
        Assert.Contains("VAR oneType = CALCULATE(HASONEVALUE('Account'[Account Type]), KEEPFILTERS(__ix_hl1))", result.HighlightDax);
    }

    [Theory]
    [InlineData("dualQuery")]
    [InlineData("highlightOnly")]
    public void EnclosingHighlightCannotReapplyFiltersToIgnoredInlineCount(string mode)
    {
        const string query = """
            EVALUATE ADDCOLUMNS(TOPN(VAR n = 1 /* @dax-interact: ignore-filters */ VAR k = COUNTROWS(VALUES('Account'[Account Type])) RETURN n + k,
                VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])
            """;
        Assert.Contains("VAR k = COUNTROWS(VALUES('Account'[Account Type]))", Success(query, Account).Dax);
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: mode), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Extract the TOPN count into a query-level VAR.");
    }

    [Theory]
    [InlineData("VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)", "[Net sales EUR] + COUNTROWS(types)")]
    [InlineData("VAR types = VALUES('Account'[Account Type]) VAR cutoff = COUNTROWS(types)", "[Net sales EUR]")]
    [InlineData("VAR cutoff = [Net sales EUR] * 0.1", "[Net sales EUR]")]
    public void EnclosingCalculateTablePreservesInnerAddColumnsGrain(string variables, string sales)
    {
        var query = $"""
            EVALUATE CALCULATETABLE({variables}
                RETURN ADDCOLUMNS(FILTER(VALUES('Trend Date'[Month Start]), [Invoice line count] >= cutoff), "Sales", {sales}))
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        Assert.Contains("VAR cutoff = CALCULATE(", Success(query, Account).Dax);
    }

    [Fact]
    public void MembershipAcceptsBoundScalarLists()
    {
        const string query = """
            DEFINE VAR f = FILTER(ALL('Account'[Account Type]), 'Account'[Account Type] IN {@a, @b})
            EVALUATE CALCULATETABLE(Invoices, f)
            """;
        var config = new QueryConfig(new()
        {
            ["a"] = new("scalar", Default: J("\"Key Account\"")),
            ["b"] = new("scalar", Default: J("\"Other\""))
        });
        var dax = Success(query, Account with { Config = config }).Dax;
        Assert.Contains("IN {\"Key Account\", \"Other\"}", dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Theory]
    [InlineData("VAR sel = {\"Key Account\", \"Other\"}", "'Account'[Account Type]", "sel")]
    [InlineData("", "'Invoices'[Billing Date]", "{DATE(2024, 1, 1)}")]
    public void ContextFreeMembershipAcceptsVariablesAndDates(string declaration, string field, string list)
    {
        var query = $"DEFINE {declaration} VAR f = FILTER(ALL({field}), {field} IN {list}) EVALUATE CALCULATETABLE(Invoices, f)";
        Assert.Contains("KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Fact]
    public void LiteralMembershipRemainsPure()
    {
        const string query = """
            DEFINE VAR f = FILTER(ALL('Account'[Account Type]), 'Account'[Account Type] IN {"Key Account"})
            EVALUATE CALCULATETABLE(Invoices, f)
            """;
        Assert.Contains("KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("\n")]
    [InlineData("\r\n")]
    public void TrailingHintDoesNotIgnoreTheNextDeclaration(string newline)
    {
        var query = $"DEFINE VAR a = 1 -- @dax-interact: ignore-filters{newline}VAR b = [Net sales EUR]{newline}" +
            "EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], \"S\", [Net sales EUR], \"B\", b)";
        Assert.Contains("VAR b = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("EVALUATE CALCULATETABLE(Invoices, -- @dax-interact: ignore-filters\n VAR f = VAR types = VALUES('Account'[Account Type]) RETURN TREATAS(types, 'Account'[Account Type]) RETURN f)")]
    [InlineData("EVALUATE VAR result = -- @dax-interact: ignore-filters\n VAR n = VAR types = VALUES('Account'[Account Type]) RETURN COUNTROWS(types) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC) RETURN result")]
    [InlineData("DEFINE VAR types = VALUES('Account'[Account Type]) /* @dax-interact: ignore-filters */ VAR f = TREATAS(types, 'Account'[Account Type]) EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], \"Sales\", CALCULATE([Net sales EUR], f))")]
    [InlineData("DEFINE VAR types = VALUES('Account'[Account Type]) /* @dax-interact: ignore-filters */ VAR n = COUNTROWS(types) EVALUATE ROW(\"N\", n, \"S\", [Net sales EUR])")]
    [InlineData("EVALUATE /* @dax-interact: ignore-filters */ VAR n = VAR types = VALUES('Account'[Account Type]) RETURN COUNTROWS(types) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)")]
    [InlineData("DEFINE /* @dax-interact: ignore-filters */ VAR f = VAR types = VALUES('Account'[Account Type]) RETURN TREATAS(types, 'Account'[Account Type]) EVALUATE CALCULATETABLE(Invoices, f)")]
    public void IgnoredVariableProtectsNestedTables(string query)
    {
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR types = VALUES('Account'[Account Type])", dax);
        Assert.Contains("KEEPFILTERS(", dax);
    }

    [Theory]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), \"Other\" IN {SELECTEDVALUE('Account'[Account Type])}) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), \"Other\" IN VALUES('Account'[Account Type])) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("EVALUATE VAR result = VAR f = FILTER(ALL('Account'[Key]), CONTAINS('Account', 'Account'[Account Type], \"Other\")) RETURN ROW(\"Sales\", CALCULATE([Net sales EUR], f)) RETURN result")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), \"Other\" IN SELECTCOLUMNS('Account', \"T\", 'Account'[Account Type])) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), \"Other\" IN {'Account'[Account Type]}) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), 'Account'[Key] IN TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC)) EVALUATE ROW(\"Sales\", CALCULATE([Net sales EUR], f))")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), NOT ISEMPTY('Account')) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), CONTAINS('Account', 'Account'[Account Type], \"Key Account\")) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("EVALUATE VAR f = TREATAS({SELECTEDVALUE('Account'[Account Type])}, 'Account'[Account Type]) RETURN CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), ISFILTERED('Account'[Account Type])) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = FILTER(ALL('Account'[Key]), SELECTEDVALUE('Account'[Account Type]) = \"Key Account\") EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR f = TREATAS(GENERATESERIES(1, IF(ISFILTERED('Account'[Account Type]), 5, 0)), 'Account'[Key]) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("DEFINE VAR flag = HASONEVALUE('Account'[Key]) VAR f = FILTER(ALL('Account'[Key]), flag) EVALUATE CALCULATETABLE(Invoices, f)")]
    [InlineData("EVALUATE VAR f = FILTER(ALL('Account'[Key]), ISFILTERED('Account'[Account Type])) RETURN ROW(\"Sales\", CALCULATE([Net sales EUR], f))")]
    public void ContextReadingFilterWrappersAreNotPure(string query)
    {
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void ReturnedFilterWithPrecomputedLocalCutoffIsRefused()
    {
        const string query = """
            EVALUATE VAR result = VAR ranked = TOPN(5, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC)
                VAR cutoff = [Net sales EUR] * 0.1 RETURN FILTER(ranked, [Net sales EUR] > cutoff)
            RETURN result
            """;
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void LocalLiteralFilterRemainsEligible()
    {
        const string query = "EVALUATE CALCULATETABLE(Invoices, VAR f = TREATAS({1}, 'Account'[Key]) RETURN f)";
        Assert.Contains("KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("TOPN(1, VALUES('Account'[Key]), VAR f = ALLSELECTED('Account'[Account Type]) RETURN CALCULATE([Net sales EUR], f), DESC)")]
    [InlineData("VALUES('Account'[Key]) ORDER BY VAR f = ALLSELECTED('Account'[Account Type]) RETURN CALCULATE([Net sales EUR], f) DESC")]
    [InlineData("CALCULATETABLE(Invoices, VAR f = ALLSELECTED('Account'[Account Type]) RETURN f)")]
    [InlineData("SUMMARIZECOLUMNS('Account'[Key], VAR f = ALLSELECTED('Account'[Account Type]) RETURN f)")]
    public void LocalFilterCannotEscapeDependencyChecks(string output)
    {
        var result = DaxRewriter.Rewrite($"EVALUATE {output}", Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("ALLSELECTED('Account'[Account Type])")]
    [InlineData("ALLEXCEPT('Account', 'Account'[Key])")]
    [InlineData("KEEPFILTERS(ALLSELECTED('Account'[Account Type]))")]
    [InlineData("FILTER(ALLSELECTED('Account'[Account Type]), TRUE())")]
    [InlineData("FILTER(ALLEXCEPT('Account', 'Account'[Key]), TRUE())")]
    [InlineData("TREATAS(ALLSELECTED('Account'[Account Type]), 'Account'[Account Type])")]
    [InlineData("TREATAS(FILTER(VALUES('Account'[Key]), TRUE()), 'Account'[Key])")]
    [InlineData("FILTER(DISTINCT('Account'[Key]), TRUE())")]
    [InlineData("FILTER('Account', TRUE())")]
    public void ContextDependentFilterCannotEscapeDependencyChecks(string filter)
    {
        foreach (var output in new[]
        {
            "TOPN(1, VALUES('Account'[Key]), CALCULATE([Net sales EUR], f), DESC)",
            "VALUES('Account'[Key]) ORDER BY CALCULATE([Net sales EUR], f) DESC",
            "CALCULATETABLE(Invoices, f)",
            "SUMMARIZECOLUMNS('Account'[Key], f)"
        })
        {
            var query = $"DEFINE VAR f = {filter} EVALUATE {output}";
            var result = DaxRewriter.Rewrite(query, Account, Schema);
            Assert.Null(result.Dax);
            Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        }
    }

    [Fact]
    public void NestedCountTableIsClassifiedAfterItsConsumer()
    {
        const string query = """
            EVALUATE VAR result = VAR n = VAR typesSeen = VALUES('Account'[Account Type]) RETURN COUNTROWS(typesSeen)
                RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN result
            """;
        var dax = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR n = VAR typesSeen = VALUES('Account'[Account Type]) RETURN COUNTROWS(typesSeen)", dax);
        Assert.Contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", dax);
    }

    [Theory]
    [InlineData("VAR oneType = HASONEVALUE('Account'[Account Type]) RETURN IF(oneType, 1, 10)")]
    [InlineData("VAR base = 1 RETURN base + COUNTROWS(VALUES('Account'[Account Type]))")]
    public void QueryLevelNestedCountIsFilteredButNotHighlighted(string count)
    {
        var query = $"EVALUATE VAR n = {count} RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)";
        Assert.Contains($"VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains($"VAR n = {count} RETURN TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", highlighted);
    }

    [Fact]
    public void UnknownContextSensitiveCountDoesNotSilentlyDropFilters()
    {
        const string query = """
            EVALUATE VAR n = LOOKUPVALUE('Account'[Key], 'Account'[Account Type], "Key Account")
            RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            """;
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void LocalCountTableReceivesFiltersButNotHighlights()
    {
        const string query = """
            EVALUATE VAR result = VAR typesSeen = VALUES('Account'[Account Type])
                VAR n = COUNTROWS(typesSeen) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN result
            """;
        var filtered = Success(query, Account).Dax;
        Assert.Contains("VAR typesSeen = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))", filtered);
        Assert.Contains("VAR n = CALCULATE(COUNTROWS(typesSeen), KEEPFILTERS(__ix_f1))", filtered);
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR typesSeen = VALUES('Account'[Account Type])", highlighted);
        Assert.Contains("VAR n = COUNTROWS(typesSeen) RETURN TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", highlighted);
    }

    [Fact]
    public void LocalCountTableSharedWithOutputCannotBeHighlighted()
    {
        const string query = """
            EVALUATE VAR result = VAR rows = VALUES('Account'[Key])
                VAR n = COUNTROWS(rows) RETURN TOPN(n, rows, 'Account'[Key], ASC)
            RETURN result
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Use a separate table VAR for the TOPN count.");
    }

    [Fact]
    public void NestedLocalCountReceivesFiltersButNotHighlights()
    {
        const string query = """
            EVALUATE VAR result = VAR n = VAR base = 1 RETURN base + COUNTROWS(VALUES('Account'[Account Type]))
                RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN result
            """;
        const string count = "VAR base = 1 RETURN base + COUNTROWS(VALUES('Account'[Account Type]))";
        Assert.Contains($"VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains($"VAR n = {count}", highlighted);
        Assert.Contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", highlighted);
    }

    [Theory]
    [InlineData("TOPN(1, VALUES('Trend Date'[Month Start]), CALCULATE([Net sales EUR], winners), DESC)")]
    [InlineData("SUMMARIZE(FILTER(CALCULATETABLE(Invoices, winners), 'Invoices'[Net Invoice Value] > 0), 'Invoices'[Customer Key])")]
    [InlineData("SUMMARIZECOLUMNS('Account'[Key], winners, \"Sales\", [Net sales EUR])")]
    [InlineData("ADDMISSINGITEMS('Account'[Key], SUMMARIZECOLUMNS('Account'[Key]), 'Account'[Key], winners)")]
    [InlineData("TOPN(COUNTROWS(winners), VALUES('Account'[Key]), 'Account'[Key], ASC)")]
    public void AuxiliaryTableArgumentsFilterPrecomputedWinners(string output)
    {
        var query = $"EVALUATE VAR winners = TOPN(5, VALUES('Account'[Key]), [Net sales EUR], DESC) RETURN {output}";
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR winners = TOPN(5, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC)", dax);
    }

    [Fact]
    public void AuthoredOrderFiltersQueryScopedWinners()
    {
        const string query = """
            DEFINE VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)
            EVALUATE VALUES('Trend Date'[Month Start])
            ORDER BY CALCULATE([Invoiced EUR], KEEPFILTERS(winners)) DESC
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR winners = TOPN(1, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC)", dax);
        Assert.Contains("ORDER BY CALCULATE(CALCULATE([Invoiced EUR], KEEPFILTERS(winners)), KEEPFILTERS(__ix_f1)) DESC", dax);
    }

    [Theory]
    [InlineData("", "CALCULATE([Net sales EUR], winners)")]
    [InlineData("VAR score = CALCULATE([Net sales EUR], winners)", "score")]
    public void ReplacedRankCannotLeaveFilterOnDeadTable(string declaration, string rank)
    {
        var query = $"""
            EVALUATE VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)
            {declaration}
            RETURN TOPN(1, VALUES('Trend Date'[Month Start]), {rank}, DESC)
            """;
        var request = Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"))] };
        var result = DaxRewriter.Rewrite(query, request, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        var live = Success(query, request with { Filters = [DateFilter] });
        Assert.Contains("VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)", live.Dax);
        Assert.Contains("TOPN(1, CALCULATETABLE(VALUES('Trend Date'[Month Start]), KEEPFILTERS(", live.Dax);
    }

    [Fact]
    public void ReplacingLocalRankCannotDiscardTheOnlyFilterOrHighlight()
    {
        const string top = """
            EVALUATE TOPN(1, VALUES('Trend Date'[Month Start]), VAR winners = TOPN(1, VALUES('Account'[Key]), [Net sales EUR], DESC)
                RETURN CALCULATE([Net sales EUR], winners), DESC)
            """;
        const string order = "EVALUATE VALUES('Trend Date'[Month Start]) ORDER BY VAR t = VALUES('Account'[Account Type]) RETURN COUNTROWS(t) DESC";
        var request = Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"))] };
        var highlight = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "dualQuery", OrderBy: request.OrderBy);
        foreach (var (query, interaction) in new[] { (top, request), (order, request), (order, highlight) })
        {
            var result = DaxRewriter.Rewrite(query, interaction, Schema);
            Assert.Null(result.Dax);
            Assert.Null(result.HighlightDax);
            Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        }
    }

    [Fact]
    public void ReplacedRankCannotKeepFiltersOnLocalWinners()
    {
        const string query = """
            EVALUATE VAR result = VAR winners = VALUES('Account'[Key])
                RETURN TOPN(1, VALUES('Trend Date'[Month Start]), COUNTROWS(winners), DESC)
            RETURN result
            """;
        var request = Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"))] };
        var result = DaxRewriter.Rewrite(query, request, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("COUNTROWS(winners)")]
    [InlineData("VAR score = COUNTROWS(winners) RETURN score")]
    public void RetainedLocalTieBreakerFiltersOrderWithoutTransitioningRankLocals(string score)
    {
        var tie = $"VAR winners = VALUES('Account'[Key]) RETURN {score}";
        var query = $"""
            EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, {tie}, DESC)
            ORDER BY 'Trend Date'[Month Start] ASC, {tie} DESC
            """;
        var result = Success(query, Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"), Direction: "desc")] });
        var clauses = result.Dax!.Split("ORDER BY");
        Assert.Contains($"CALCULATE({tie}, KEEPFILTERS(__ix_f1))", clauses[0]);
        Assert.Contains($"VAR winners = CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)) RETURN {score}", clauses[1]);
    }

    [Fact]
    public void RetainedRankRestoresAllTableSitesAndFilterIntersections()
    {
        const string query = """
            DEFINE VAR winners = TOPN(1, SUMMARIZECOLUMNS('Account'[Key], ALL('Account')), [Net sales EUR], DESC)
            EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, CALCULATE([Invoiced EUR], winners), DESC)
            ORDER BY 'Trend Date'[Month Start] ASC, CALCULATE([Invoiced EUR], winners) DESC
            """;
        var result = Success(query, Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"), Direction: "desc")] });
        Assert.Contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(ALL('Account')), KEEPFILTERS(__ix_f1)), CALCULATE([Net sales EUR], KEEPFILTERS(__ix_f1)), DESC)", result.Dax);
        Assert.Equal(2, result.Dax!.Split("CALCULATE(CALCULATE([Invoiced EUR], winners), KEEPFILTERS(__ix_f1))").Length - 1);
    }

    [Theory]
    [InlineData("FILTER(TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC), TRUE())")]
    [InlineData("TREATAS(TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC), 'Account'[Key])")]
    public void FilterVariableRanksOnlySelectedKeys(string expression)
    {
        var query = $"EVALUATE VAR pick = {expression} RETURN SUMMARIZECOLUMNS('Account'[Key], pick)";
        var result = Success(query, Account);
        Assert.Contains("TOPN(1, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_f1)), 'Account'[Key], ASC)", result.Dax);
        Assert.Contains("KEEPFILTERS(pick), KEEPFILTERS(__ix_f1)", result.Dax);
    }

    [Fact]
    public void FilterVariableDoesNotHideTopInsidePredicate()
    {
        const string query = """
            EVALUATE VAR pick = FILTER(VALUES('Account'[Key]), 'Account'[Key] IN TOPN(1, VALUES('Account'[Key]), 'Account'[Key], ASC))
            RETURN SUMMARIZECOLUMNS('Account'[Key], pick)
            """;
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void NestedPredicateTopCannotBeMistakenForVisitedInput()
    {
        const string query = """
            EVALUATE VAR pick = TREATAS(FILTER(VALUES('Account'[Key]),
                'Account'[Key] IN TOPN(1, VALUES('Invoices'[Customer Key]), 'Invoices'[Customer Key], ASC)), 'Customers'[Key])
            RETURN SUMMARIZECOLUMNS('Customers'[Key], pick, "Sales", [Net sales EUR])
            """;
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("COUNTROWS(VALUES('Account'[Account Type]))", "n")]
    [InlineData("[Invoice line count]", "n + COUNTROWS(VALUES('Account'[Account Type]))")]
    public void BareTopHighlightPreservesCountVariables(string initializer, string count)
    {
        var query = $"EVALUATE VAR n = {initializer} RETURN TOPN({count}, VALUES('Account'[Key]), 'Account'[Key], ASC)";
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"));
        Assert.Contains($"VAR n = {initializer} RETURN TOPN({count}, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", result.HighlightDax);
    }

    [Theory]
    [InlineData("dualQuery")]
    [InlineData("highlightOnly")]
    public void LocalAliasProtectsQueryLevelCount(string mode)
    {
        const string query = """
            EVALUATE VAR sizeValue = COUNTROWS(VALUES('Account'[Account Type]))
            RETURN SELECTCOLUMNS(VAR n = sizeValue RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key])
            """;
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: mode));
        var dax = result.HighlightDax ?? result.Dax;
        Assert.Contains("VAR sizeValue = COUNTROWS(VALUES('Account'[Account Type]))", dax);
        Assert.Contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", dax);
    }

    [Fact]
    public void LocalCountFiltersItsPrecomputedTable()
    {
        const string query = """
            EVALUATE VAR typesSeen = VALUES('Account'[Account Type])
            RETURN SELECTCOLUMNS(VAR n = COUNTROWS(typesSeen) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key])
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR typesSeen = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(__ix_f1))", dax);
        Assert.Contains("VAR n = CALCULATE(COUNTROWS(typesSeen), KEEPFILTERS(__ix_f1))", dax);
    }

    [Fact]
    public void LocalCountCannotHighlightSharedQueryTable()
    {
        const string query = """
            EVALUATE VAR rows = VALUES('Account'[Key])
            VAR result = VAR n = COUNTROWS(rows) RETURN TOPN(n, rows, 'Account'[Key], ASC)
            RETURN result
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Use a separate table VAR for the TOPN count.");
    }

    [Fact]
    public void LocalCountInTableVariableGetsOrdinaryFilters()
    {
        const string query = """
            EVALUATE VAR result = VAR n = COUNTROWS(VALUES('Account'[Account Type]))
                RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            RETURN result
            """;
        Assert.Contains("VAR n = CALCULATE(COUNTROWS(VALUES('Account'[Account Type])), KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("IF(HASONEVALUE('Account'[Account Type]), 1, 10)")]
    [InlineData("SELECTEDVALUE('Account'[Key], 10)")]
    [InlineData("SWITCH(TRUE(), ISFILTERED('Account'[Key]), 1, 10)")]
    public void ExtractedCountGetsOrdinaryFiltersButNotHighlights(string count)
    {
        var query = $"EVALUATE VAR n = {count} RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)";
        Assert.Contains($"VAR n = CALCULATE({count}, KEEPFILTERS(__ix_f1))", Success(query, Account).Dax);
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"));
        Assert.Contains($"VAR n = {count} RETURN TOPN(n, CALCULATETABLE(", highlighted.HighlightDax);
    }

    [Fact]
    public void AuthoredFilterTableIsNotWrappedAsAContextSensitiveScalar()
    {
        const string query = "EVALUATE VAR f = ALL('Account'[Account Type]) RETURN SUMMARIZECOLUMNS('Account'[Key], f)";
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR f = ALL('Account'[Account Type]) RETURN SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS(f), KEEPFILTERS(", dax);
    }

    [Fact]
    public void CalculateTableInspectsLocalCountAndPrunesRedundantReturnSite()
    {
        const string query = "EVALUATE CALCULATETABLE(VAR n = COUNTROWS(VALUES('Account'[Account Type])) RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC))";
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Extract the TOPN count into a query-level VAR.");
        const string simple = "EVALUATE CALCULATETABLE((VAR n = 1 RETURN (VALUES('Account'[Key]))))";
        var filtered = Success(simple, Account);
        Assert.Equal(1, filtered.AppliedStrategy.InjectedSites);
        Assert.Contains("RETURN (VALUES('Account'[Key]))), KEEPFILTERS(", filtered.Dax);
    }

    [Theory]
    [InlineData("dualQuery")]
    [InlineData("highlightOnly")]
    public void DisconnectedCountDoesNotBlockHighlight(string mode)
    {
        const string query = """
            EVALUATE ADDCOLUMNS(TOPN(IF(HASONEVALUE('Product Type'[Type]), 1, 10), VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])
            """;
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: mode);
        var result = Success(query, request);
        var dax = result.HighlightDax ?? result.Dax;
        Assert.Contains("CALCULATETABLE(ADDCOLUMNS(TOPN(IF(HASONEVALUE('Product Type'[Type]), 1, 10), CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", dax);
        var reachable = request with { Highlights = [new("set", new("Product Type", "Type"), Values: [J("\"Parts\"")])] };
        Assert.Contains(DaxRewriter.Rewrite(query, reachable, Schema).Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("dualQuery")]
    [InlineData("highlightOnly")]
    public void TopCountOnlyTableKeepsBaselineRows(string mode)
    {
        const string query = """
            EVALUATE VAR typesSeen = VALUES('Account'[Account Type])
            VAR n = COUNTROWS(typesSeen)
            RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC)
            """;
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: mode));
        var dax = result.HighlightDax ?? result.Dax;
        Assert.Contains("VAR typesSeen = VALUES('Account'[Account Type])", dax);
        Assert.Contains("VAR n = COUNTROWS(typesSeen)", dax);
        Assert.Contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", dax);
        var filtered = Success(query, Account).Dax;
        Assert.Contains("VAR typesSeen = CALCULATETABLE(VALUES('Account'[Account Type]), KEEPFILTERS(", filtered);
        Assert.Contains("VAR n = CALCULATE(COUNTROWS(typesSeen), KEEPFILTERS(", filtered);
    }

    [Theory]
    [InlineData("dualQuery")]
    [InlineData("highlightOnly")]
    public void SharedTopCountTableCannotBeHighlighted(string mode)
    {
        const string query = """
            EVALUATE VAR rows = VALUES('Account'[Key])
            VAR n = COUNTROWS(rows)
            RETURN TOPN(n, rows, 'Account'[Key], ASC)
            """;
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: mode), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Use a separate table VAR for the TOPN count.");
        Assert.Contains("VAR rows = CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("IF(HASONEVALUE('Account'[Account Type]), 1, 10)")]
    [InlineData("IF(ISFILTERED('Account'[Account Type]), 1, 10)")]
    [InlineData("IF(ISCROSSFILTERED('Account'[Account Type]), 1, 10)")]
    [InlineData("SELECTEDVALUE('Account'[Key], 10)")]
    public void ContextSensitiveCountRejectsEnclosingHighlightButAllowsPairs(string count)
    {
        var query = $"""EVALUATE ADDCOLUMNS(TOPN({count}, VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])""";
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "dualQuery");
        var result = DaxRewriter.Rewrite(query, request, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        var paired = Success(query, request with { HighlightMode = "singleQuery" });
        Assert.Contains($"TOPN({count}, VALUES(", paired.Dax);
        Assert.Contains("\"__hl_Sales\", CALCULATE([Net sales EUR], KEEPFILTERS(", paired.Dax);
        Assert.Contains($"TOPN(CALCULATE({count}, KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("VAR n = COUNTROWS(VALUES('Account'[Account Type]))")]
    [InlineData("VAR sizeValue = COUNTROWS(VALUES('Account'[Account Type])) VAR n = sizeValue")]
    public void LocalCountInsideProjectionIsNotIsolatedFromHighlights(string declaration)
    {
        var query = $"""EVALUATE SELECTCOLUMNS({declaration} RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key])""";
        var result = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Extract the TOPN count into a query-level VAR.");
    }

    [Fact]
    public void LocalConstantCountIsNotAContextSensitiveTableReference()
    {
        const string query = """EVALUATE ADDCOLUMNS(VAR n = 2 + 3 RETURN TOPN(n, VALUES('Account'[Key]), 'Account'[Key], ASC), "Sales", [Net sales EUR])""";
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"));
        Assert.Contains("VAR n = 2 + 3 RETURN TOPN(n, CALCULATETABLE(", result.HighlightDax);
    }

    [Theory]
    [InlineData("dualQuery")]
    [InlineData("highlightOnly")]
    public void EnclosingHighlightRequiresExtractedTopCount(string mode)
    {
        const string count = "COUNTROWS(VALUES('Account'[Account Type]))";
        const string query = """EVALUATE SELECTCOLUMNS(TOPN(COUNTROWS(VALUES('Account'[Account Type])), VALUES('Account'[Key]), 'Account'[Key], ASC), "K", 'Account'[Key])""";
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: mode);
        var refused = DaxRewriter.Rewrite(query, request, Schema);
        Assert.Null(refused.Dax);
        Assert.Contains(refused.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
            d.FixHint == "Extract the TOPN count into a query-level VAR.");
        var extracted = query.Replace(count, "n").Replace("EVALUATE", $"EVALUATE VAR n = {count} RETURN");
        var result = Success(extracted, request);
        Assert.Contains($"VAR n = {count} RETURN", result.HighlightDax ?? result.Dax);
        Assert.Contains("TOPN(n, CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", result.HighlightDax ?? result.Dax);
        Assert.Contains($"TOPN(CALCULATE({count}, KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Fact]
    public void InlineTopCountIsFilteredButNotHighlighted()
    {
        const string query = "EVALUATE TOPN(COUNTROWS(VALUES('Account'[Account Type])), VALUES('Account'[Key]), 'Account'[Key], ASC)";
        var filtered = Success(query, Account);
        Assert.Contains("TOPN(CALCULATE(COUNTROWS(VALUES('Account'[Account Type])), KEEPFILTERS(__ix_f1)), CALCULATETABLE(", filtered.Dax);
        var highlighted = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"));
        Assert.Contains("TOPN(COUNTROWS(VALUES('Account'[Account Type])), CALCULATETABLE(VALUES('Account'[Key]), KEEPFILTERS(__ix_hl1))", highlighted.HighlightDax);
    }

    [Fact]
    public void ParenthesizedFilterKeepsOriginalSpanAndNestedOverrideGuard()
    {
        const string prefix = "EVALUATE VAR f = (TREATAS({1, 2}, 'Account'[Key])) RETURN ";
        const string grouped = "SUMMARIZECOLUMNS('Account'[Key], (f))";
        var dax = Success(prefix + grouped, Account).Dax;
        Assert.Contains("SUMMARIZECOLUMNS('Account'[Key], KEEPFILTERS((f)), KEEPFILTERS(", dax);
        foreach (var filter in new[] { "f", "(f)" })
        {
            var nested = prefix + $"CALCULATETABLE(SUMMARIZECOLUMNS('Account'[Key], {filter}), TREATAS({{2}}, 'Account'[Key]))";
            var result = DaxRewriter.Rewrite(nested, Account, Schema);
            Assert.Null(result.Dax);
            Assert.Contains(result.Diagnostics, d => d.Message == "Cannot safely change nested overriding filter.");
        }
    }

    [Fact]
    public void ParenthesizedFilterReferenceIsNotARowSource()
    {
        const string query = "EVALUATE VAR f = TREATAS({1, 2}, 'Account'[Key]) RETURN CALCULATETABLE(Invoices, (f))";
        Assert.Contains("CALCULATETABLE(Invoices, (f), KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Fact]
    public void InlineTreatAsIgnoreHintLeavesOnlyOuterInjection()
    {
        const string query = """
            EVALUATE ADDCOLUMNS(
                -- @dax-interact: ignore-filters
                TREATAS({1, 2}, 'Account'[Key]), "A", [Net sales EUR])
            """;
        var result = Success(query, Account);
        Assert.Equal(1, result.AppliedStrategy.InjectedSites);
        Assert.Contains("CALCULATETABLE(ADDCOLUMNS(", result.Dax);
        Assert.Contains("TREATAS({1, 2}, 'Account'[Key]), \"A\", [Net sales EUR]), KEEPFILTERS(", result.Dax);
    }

    [Fact]
    public void ReplacedRankCannotMakeAnUnrelatedDateTableFilterable()
    {
        const string query = """
            EVALUATE DISTINCT(FILTER(TOPN(5, VALUES('Trend Date'[Month Start]), [Net sales EUR], DESC), NOT ISBLANK('Trend Date'[Month Start])))
            ORDER BY [Net sales EUR] DESC
            """;
        var request = Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"))] };
        var result = DaxRewriter.Rewrite(query, request, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        var qualified = DaxRewriter.Rewrite(query.Replace("[Net sales EUR]", "'Invoices'[Net sales EUR]"), request, Schema);
        Assert.Contains(qualified.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        Assert.Contains("CALCULATE([Net sales EUR], KEEPFILTERS(", Success(query, Account).Dax);
        var live = Success(query.Replace("NOT ISBLANK('Trend Date'[Month Start])", "[Invoiced EUR] > 0"), request);
        Assert.Contains("CALCULATETABLE(DISTINCT(FILTER(", live.Dax);
        Assert.Contains("[Invoiced EUR] > 0)), KEEPFILTERS(", live.Dax);
        Assert.DoesNotContain("[Net sales EUR]", live.Dax);
    }

    [Theory]
    [InlineData("DISTINCT(FILTER(TREATAS({1, 2}, 'Account'[Key]), 'Account'[Key] > 0))")]
    [InlineData("ADDCOLUMNS(TREATAS({1, 2}, 'Account'[Key]), \"A\", [Net sales EUR])")]
    public void InlineTreatAsRowSourceRequiresAnExplicitTarget(string output)
    {
        var result = DaxRewriter.Rewrite("EVALUATE " + output, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("SUMMARIZE(UNION(ROW(\"A\", [Net sales EUR]), ROW(\"A\", [Invoiced EUR])), [A], \"B\", [Net quantity])")]
    [InlineData("NATURALLEFTOUTERJOIN(DISTINCT(UNION(ROW(\"A\", [Net sales EUR]), ROW(\"A\", [Invoiced EUR]))), ROW(\"A\", 1, \"B\", [Net quantity]))")]
    public void UnknownGroupingOrJoinInputCannotBePartiallyHighlighted(string output)
    {
        var query = "EVALUATE " + output;
        var result = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", result.AppliedStrategy.HighlightMode);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", result.HighlightDax);
        Assert.DoesNotContain("__hl_B", result.Dax);
    }

    [Theory]
    [InlineData("SUMMARIZE(FILTER(Invoices, 'Invoices'[Net Invoice Value] > 0), 'Invoices'[Customer Key], \"Revenue\", [Net sales EUR])")]
    [InlineData("DISTINCT(FILTER(VALUES('Account'[Key]), 'Account'[Key] > 0))")]
    [InlineData("ADDCOLUMNS(DISTINCT(ALL('Account'[Account Type])), \"S\", [Net sales EUR])")]
    [InlineData("ADDCOLUMNS(FILTER(Invoices, 'Invoices'[Net Invoice Value] > 0), \"S\", [Net sales EUR])")]
    public void InlineTableInputsInheritFilterContext(string expression)
    {
        var query = "EVALUATE " + expression;
        Assert.Equal("Canonical", QueryLinter.Check(query, null, Schema).Tier);
        var dax = Success(query, Account).Dax;
        Assert.Contains("EVALUATE CALCULATETABLE(", dax);
        Assert.Contains("KEEPFILTERS(", dax);
        Assert.DoesNotContain("CALCULATETABLE(FILTER(", dax);
    }

    [Fact]
    public void TreatAsRowSourceCannotSilentlyBypassFiltering()
    {
        const string query = "EVALUATE VAR t = TREATAS({1, 2}, 'Account'[Key]) RETURN DISTINCT(FILTER(t, 'Account'[Key] > 0))";
        var result = DaxRewriter.Rewrite(query, Account, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Theory]
    [InlineData("ADDCOLUMNS(FILTER(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Net Invoice Value] > 0), \"B\", [Invoiced EUR])", true)]
    [InlineData("DISTINCT(FILTER(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Net Invoice Value] > 0))", true)]
    [InlineData("SUMMARIZE(FILTER(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Net Invoice Value] > 0), 'Invoices'[Customer Key])", false)]
    public void FilterPreservesOutputCapButNotAcrossAggregation(string expression, bool outputCap)
    {
        var query = $"EVALUATE {expression} ORDER BY 'Invoices'[Net Invoice Value] DESC";
        var result = Success(query, new(OrderBy: [new(Column: new("Invoices", "Customer Key"))]));
        var expected = outputCap ? expression.Replace("'Invoices'[Net Invoice Value], DESC", "'Invoices'[Customer Key], ASC") : expression;
        Assert.Equal($"EVALUATE {expected} ORDER BY 'Invoices'[Customer Key] ASC", result.Dax);
    }

    [Fact]
    public void FilterPredicateTableDoesNotCapOutput()
    {
        const string query = """
            EVALUATE VAR t = TOPN(2, Invoices, 'Invoices'[Net Invoice Value], DESC)
            RETURN ADDCOLUMNS(FILTER(Invoices, COUNTROWS(t) > 0), "B", [Invoiced EUR])
            """;
        var result = Success(query, Account with { OrderBy = [new(Column: new("Invoices", "Customer Key"))] });
        Assert.Contains("TOPN(2, CALCULATETABLE(Invoices, KEEPFILTERS(", result.Dax);
        Assert.Contains("'Invoices'[Net Invoice Value], DESC)", result.Dax);
        Assert.EndsWith("ORDER BY 'Invoices'[Customer Key] ASC", result.Dax);
    }

    [Fact]
    public void InlineFilterStillVisitsPrecomputedInput()
    {
        const string query = """
            EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR])
            RETURN SUMMARIZE(FILTER(t, [A] > 0), 'Account'[Key], "B", [Invoiced EUR])
            """;
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR t = CALCULATETABLE(ADDCOLUMNS(", dax);
        Assert.Contains("RETURN CALCULATETABLE(SUMMARIZE(FILTER(t, [A] > 0)", dax);
    }

    [Fact]
    public void OutputSortDoesNotRerankPreAggregationTop()
    {
        const string query = "EVALUATE SUMMARIZE(TOPN(5, Invoices, 'Invoices'[Net Invoice Value], DESC), 'Invoices'[Customer Key])";
        var result = Success(query, new(OrderBy: [new(Column: new("Invoices", "Customer Key"))]));
        Assert.Equal(query + "\nORDER BY 'Invoices'[Customer Key] ASC", result.Dax);
    }

    [Theory]
    [InlineData("VAR v = [Net sales EUR]", "DIVIDE([Invoiced EUR], v)")]
    [InlineData("VAR v = [Net sales EUR] VAR w = v", "w")]
    public void ReplacedRankCannotLeaveFilterOnUnusedVariable(string declarations, string rank)
    {
        var query = $"EVALUATE {declarations} RETURN TOPN(5, VALUES('Trend Date'[Month Start]), {rank}, DESC)";
        var request = Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"))] };
        var result = DaxRewriter.Rewrite(query, request, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        var filtered = Success(query, request with { Filters = [DateFilter] });
        Assert.Contains("VAR v = [Net sales EUR]", filtered.Dax);
        Assert.Contains("CALCULATETABLE(VALUES('Trend Date'[Month Start]), KEEPFILTERS(", filtered.Dax);
    }

    [Fact]
    public void RetainedRankStillFiltersItsScalar()
    {
        const string query = """
            DEFINE VAR v = [Net sales EUR]
            EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, v, DESC)
            ORDER BY 'Trend Date'[Month Start] ASC, v DESC
            """;
        var result = Success(query, Account with { OrderBy = [new(Column: new("Trend Date", "Month Start"))] });
        Assert.Contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(", result.Dax);
        Assert.EndsWith("ORDER BY 'Trend Date'[Month Start] ASC, v DESC", result.Dax);
    }

    [Theory]
    [InlineData("[Invoiced EUR]", false)]
    [InlineData("[Sales] + [Invoiced EUR]", true)]
    public void ProjectedMeasureOnlyDefinesGrainWhenConsumed(string consumer, bool protectedGrain)
    {
        var query = $"""
            EVALUATE VAR v = [Net sales EUR]
            VAR t = SELECTCOLUMNS(VALUES('Trend Date'[Month Start]), "Month", 'Trend Date'[Month Start], "Sales", v)
            RETURN ADDCOLUMNS(t, "B", {consumer})
            """;
        var dax = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains(protectedGrain ? "VAR v = [Net sales EUR]" : "VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))", dax);
        Assert.Contains("RETURN CALCULATETABLE(ADDCOLUMNS(t,", dax);
    }

    [Fact]
    public void LocalTableReturnIsInScope()
    {
        const string query = "EVALUATE CALCULATETABLE((VAR t = VALUES('Account'[Key]) RETURN t))";
        Assert.DoesNotContain(QueryLinter.Check(query, null, Schema).Diagnostics, d => d.Code == "DAXR1002_UNKNOWN_REFERENCE");
        var result = Success(query, Account);
        Assert.Equal(1, result.AppliedStrategy.InjectedSites);
        Assert.Contains("VAR t = VALUES('Account'[Key]) RETURN t), KEEPFILTERS(", result.Dax);
    }

    [Fact]
    public void SlotFollowsParenthesizedMissingItemsSource()
    {
        const string query = "EVALUATE ADDMISSINGITEMS('Account'[Key], (SUMMARIZECOLUMNS('Account'[Key])), 'Account'[Key], @Slot)";
        var config = new QueryConfig(new() { ["Slot"] = new("filterSlot") });
        var result = Success(query, Account with { Config = config });
        Assert.Contains("'Account'[Key], KEEPFILTERS(TREATAS({ \"Key Account\" }, 'Account'[Account Type]))", result.Dax);
        Assert.DoesNotContain("@Slot", result.Dax);
    }

    [Fact]
    public void PairedMeasureDoesNotReferToElidedFilter()
    {
        const string query = """
            EVALUATE VAR Selected = TREATAS(@Types, 'Account'[Account Type])
            RETURN ROW("Sales", CALCULATE([Net sales EUR], Selected))
            """;
        var config = new QueryConfig(new() { ["Types"] = new("filterValues", Type, OnEmpty: "elide") });
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery", Config: config));
        Assert.DoesNotContain("Selected", result.Dax);
        Assert.DoesNotContain("@Types", result.Dax);
        Assert.Contains("\"__hl_Sales\", CALCULATE(CALCULATE([Net sales EUR] ), KEEPFILTERS(__ix_hl1))", result.Dax);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void PairedMeasureUsesEditedInlineSlotAndScale(bool bindSlot)
    {
        const string query = """
            EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month],
                "Sales", IGNORE(CALCULATE([Net sales EUR], @Slot) * @Scale))
            """;
        var config = new QueryConfig(new()
        {
            ["Slot"] = new("filterSlot"),
            ["Scale"] = new("scalar", Default: J("2"))
        });
        var result = Success(query, new(bindSlot ? Account.Filters : [], Highlights: [DateFilter],
            HighlightMode: "singleQuery", Config: config));
        var expression = bindSlot
            ? "CALCULATE([Net sales EUR], KEEPFILTERS(TREATAS({ \"Key Account\" }, 'Account'[Account Type]))) * 2"
            : "CALCULATE([Net sales EUR] ) * 2";
        Assert.Contains($"\"Sales\", IGNORE({expression})", result.Dax);
        Assert.Contains($"\"__hl_Sales\", IGNORE(CALCULATE({expression}, KEEPFILTERS(__ix_hl1)))", result.Dax);
    }

    [Fact]
    public void ProjectionBoundaryEditsPrecedePairedInsertion()
    {
        const string query = """EVALUATE ROW("Sales", @Scale * [Net sales EUR] + @Offset)""";
        var config = new QueryConfig(new()
        {
            ["Scale"] = new("scalar", Default: J("3")),
            ["Offset"] = new("scalar", Default: J("7"))
        });
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery", Config: config));
        Assert.Contains("\"Sales\", 3 * [Net sales EUR] + 7, \"__hl_Sales\", CALCULATE(3 * [Net sales EUR] + 7, KEEPFILTERS(", result.Dax);
    }

    [Fact]
    public void PairedMeasureReplaysNestedFilterClusterEdits()
    {
        const string query = """
            EVALUATE ROW("N", COUNTROWS(SUMMARIZECOLUMNS('Account'[Key], ALL('Account'), @Slot)))
            """;
        var config = new QueryConfig(new() { ["Slot"] = new("filterSlot") });
        var result = Success(query, Account with { Config = config, Highlights = [DateFilter], HighlightMode = "singleQuery" });
        const string cluster = "KEEPFILTERS(ALL('Account')), KEEPFILTERS(TREATAS(";
        Assert.Equal(2, result.Dax!.Split(cluster).Length - 1);
    }

    [Theory]
    [InlineData("UNION(ROW(\"A\", [Net sales EUR]), ROW(\"A\", [Invoiced EUR]))")]
    [InlineData("CROSSJOIN(VALUES('Account'[Key]), ROW(\"__hl_B\", 1))")]
    [InlineData("DISTINCT(UNION(ROW(\"A\", [Net sales EUR]), ROW(\"A\", [Invoiced EUR])))")]
    [InlineData("DISTINCT(ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]))")]
    [InlineData("ADDMISSINGITEMS('Account'[Key], SUMMARIZECOLUMNS('Account'[Key], \"A\", [Net sales EUR]), 'Account'[Key])")]
    [InlineData("(VAR x = 1 RETURN ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]))")]
    [InlineData("SUMMARIZE(ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]), 'Account'[Key], [A])")]
    [InlineData("ADDCOLUMNS(VALUES('Account'[Key]), \"__hl_B\", 1)")]
    [InlineData("ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR])")]
    [InlineData("SELECTCOLUMNS(Invoices, \"A\", [Net sales EUR])")]
    [InlineData("SUMMARIZECOLUMNS('Account'[Key], \"A\", [Net sales EUR])")]
    [InlineData("TOPN(5, ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]), [A], DESC)")]
    [InlineData("NATURALLEFTOUTERJOIN(ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]), VALUES('Account'[Key]))")]
    [InlineData("NATURALINNERJOIN(VALUES('Account'[Key]), ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]))")]
    public void AddColumnsMustNotDropInheritedMeasurePairs(string input)
    {
        var query = $"EVALUATE ADDCOLUMNS({input}, \"B\", [Invoiced EUR])";
        Assert.False(QueryLinter.Check(query, null, Schema).Capabilities.SingleQueryHighlight);
        Assert.Equal("dualQuery", Success(query, new(Highlights: Account.Filters)).AppliedStrategy.HighlightMode);
        Assert.Null(DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery"), Schema).Dax);
    }

    [Fact]
    public void JoinPreservesLeftMeasuresButSelectColumnsCanDiscardThem()
    {
        const string left = """ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR])""";
        const string right = """ADDCOLUMNS(VALUES('Account'[Key]), "B", [Invoiced EUR])""";
        var query = $"EVALUATE NATURALLEFTOUTERJOIN({left}, {right})";
        Assert.Equal("dualQuery", Success(query, new(Highlights: Account.Filters)).AppliedStrategy.HighlightMode);
        var selected = $"EVALUATE SELECTCOLUMNS({left}, \"B\", [Invoiced EUR])";
        Assert.Equal("singleQuery", Success(selected, new(Highlights: Account.Filters)).AppliedStrategy.HighlightMode);
        foreach (var file in new[] { "03-round-1.dax", "04-round-2.dax" })
        {
            var analysis = QueryLinter.Check(FileText(file), null, Schema);
            Assert.Equal("Canonical", analysis.Tier);
            Assert.True(analysis.Capabilities.SingleQueryHighlight);
        }
    }

    [Fact]
    public void MixedRankFiltersTheMeasureEvenWhenAnAliasIsPresent()
    {
        const string query = """
            EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, "X", 1), [X], ASC, [X] + [Invoiced EUR], DESC)
            ORDER BY [X] ASC, [X] + [Invoiced EUR] DESC
            """;
        foreach (var request in new[] { Account, Account with { OrderBy = [new("X", Direction: "desc")] } })
        {
            var result = Success(query, request);
            Assert.Equal(2, result.Dax!.Split("CALCULATE([X] + [Invoiced EUR], KEEPFILTERS(").Length - 1);
            Assert.DoesNotContain("CALCULATE([X],", result.Dax);
        }
    }

    [Theory]
    [InlineData("EVALUATE (VAR v = [Net sales EUR] RETURN ROW(\"X\", v, \"Y\", [Invoiced EUR]))")]
    [InlineData("EVALUATE VAR a = 1 RETURN (VAR v = [Net sales EUR] RETURN ROW(\"X\", v, \"Y\", [Invoiced EUR]))")]
    public void ParenthesesDoNotHideQueryVariables(string query)
    {
        var analysis = QueryLinter.Check(query, null, Schema);
        Assert.Contains(analysis.Variables, v => v.Name == "v" && v.Classification == "evaluation");
        Assert.False(analysis.Capabilities.SingleQueryHighlight);
        Assert.Contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(", Success(query, Account).Dax);
    }

    [Theory]
    [InlineData("ROW(\"X\", CONTAINS(Invoices, @A, 1))")]
    [InlineData("ROW(\"X\", CONTAINS(Invoices, 'Invoices'[Customer Key], 1, @A, 2))")]
    [InlineData("ROW(\"X\", 1 IN @A)")]
    [InlineData("VAR v = @A RETURN ROW(\"X\", 1 IN (v))")]
    [InlineData("VAR v = (VAR x = @A RETURN x) RETURN ROW(\"N\", COUNTROWS(v))")]
    [InlineData("ROW(\"N\", CALCULATE([Net sales EUR], (VAR w = 1 RETURN @A)))")]
    [InlineData("SUMMARIZE(Invoices, @A, \"N\", [Net sales EUR])")]
    [InlineData("GROUPBY(Invoices, @A, \"N\", COUNTX(CURRENTGROUP(), 1))")]
    [InlineData("SUMMARIZE(Invoices, 'Invoices'[Customer Key], \"N\", 1, @A, 2)")]
    [InlineData("VAR v = @A VAR w = v RETURN ROW(\"N\", COUNTROWS(w))")]
    [InlineData("VAR v = @A VAR w = (v) VAR x = w RETURN ROW(\"N\", RELATED(x))")]
    [InlineData("ROW(\"N\", SELECTEDVALUE(@A))")]
    [InlineData("ROW(\"N\", HASONEVALUE(@A))")]
    [InlineData("ROW(\"N\", HASONEFILTER(@A))")]
    [InlineData("ROW(\"N\", ISFILTERED(@A))")]
    [InlineData("ROW(\"N\", ISCROSSFILTERED(@A))")]
    [InlineData("ROW(\"N\", COUNTROWS(FILTERS(@A)))")]
    [InlineData("ROW(\"N\", COUNTROWS(RELATEDTABLE(@A)))")]
    public void InvalidScalarConsumersAreRejectedTransitively(string expression)
    {
        var config = new QueryConfig(new() { ["A"] = new("scalar", Default: J("42")) });
        var result = DaxRewriter.Rewrite("EVALUATE " + expression, new(Config: config), Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2021_BINDING");
    }

    [Fact]
    public void InitializerIgnoreHintKeepsProjectionPairable()
    {
        const string query = """
            EVALUATE VAR t =
                -- @dax-interact: ignore-filters
                CALCULATETABLE(Invoices)
            RETURN ROW("N", CALCULATE([Net sales EUR], t))
            """;
        var result = Success(query, Account with { Highlights = [DateFilter], HighlightMode = "singleQuery" });
        Assert.Contains("CALCULATETABLE(Invoices)", result.Dax);
        Assert.Contains("\"__hl_N\", CALCULATE(CALCULATE([Net sales EUR], t), KEEPFILTERS(", result.Dax);
    }

    [Fact]
    public void RankingReplaysBindingsAndDiscardsOldRankAndOrderEdits()
    {
        const string query = """
            EVALUATE VAR Selected = TREATAS(@Types, 'Account'[Account Type])
            RETURN SELECTCOLUMNS(TOPN(5, Invoices, @Scale, DESC),
                "Sales", CALCULATE([Net sales EUR], Selected) * @Scale)
            ORDER BY @Scale DESC
            """;
        var config = new QueryConfig(new()
        {
            ["Types"] = new("filterValues", Type, OnEmpty: "elide"),
            ["Scale"] = new("scalar", Default: J("3"))
        });
        var result = Success(query, new([DateFilter], Config: config, OrderBy: [new("Sales")]));
        Assert.DoesNotContain("Selected", result.Dax);
        Assert.DoesNotContain("@Scale", result.Dax);
        Assert.Equal(2, result.Dax!.Split("CALCULATE([Net sales EUR] ) * 3").Length - 1);
        Assert.Contains("TOPN(5, CALCULATETABLE(Invoices, KEEPFILTERS(", result.Dax);
        Assert.EndsWith("ORDER BY [Sales] ASC", result.Dax);
    }

    [Fact]
    public void RetainedRankAndOrderReplayScalarBinding()
    {
        const string query = """
            EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, "X", 1), [X], ASC, [Invoiced EUR] * @Scale, DESC)
            ORDER BY [X] ASC, [Invoiced EUR] * @Scale DESC
            """;
        var config = new QueryConfig(new() { ["Scale"] = new("scalar", Default: J("2")) });
        var result = Success(query, Account with { Config = config, OrderBy = [new("X")] });
        Assert.Equal(2, result.Dax!.Split("CALCULATE([Invoiced EUR] * 2, KEEPFILTERS(").Length - 1);
    }

    [Fact]
    public void SummarizeRetainsComputedGroupingColumn()
    {
        const string query = """EVALUATE SUMMARIZE(ADDCOLUMNS(VALUES('Account'[Key]), "A", [Net sales EUR]), 'Account'[Key], [A], "B", [Invoiced EUR])""";
        Assert.Equal("dualQuery", Success(query, new(Highlights: Account.Filters)).AppliedStrategy.HighlightMode);
    }

    [Fact]
    public void InnerProjectionScalarIsNotAGrainDependency()
    {
        const string query = """
            EVALUATE VAR v = [Net sales EUR]
            RETURN ADDCOLUMNS(ADDCOLUMNS(VALUES('Trend Date'[Month Start]), "A", v), "B", [Invoiced EUR])
            """;
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery"));
        Assert.Contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(", result.HighlightDax);
    }

    [Theory]
    [InlineData("(VAR x = 1 RETURN (UnknownTable))")]
    [InlineData("CALCULATETABLE((UnknownTable))")]
    [InlineData("CALCULATETABLE((VAR x = 1 RETURN (UnknownTable)))")]
    public void ParenthesizedReturnValidatesUnknownTable(string expression)
    {
        var analysis = QueryLinter.Check("EVALUATE " + expression, null, Schema);
        Assert.Contains(analysis.Diagnostics, d => d.Code == "DAXR1002_UNKNOWN_REFERENCE");
    }

    [Fact]
    public void MembershipAndContainsAcceptScalarValues()
    {
        var config = new QueryConfig(new() { ["A"] = new("scalar", Default: J("2")) });
        const string query = """EVALUATE ROW("X", @A IN { 1, 2 }, "Y", CONTAINS(Invoices, 'Invoices'[Customer Key], @A))""";
        Assert.Equal(query.Replace("@A", "2"), Success(query, new(Config: config)).Dax);
    }

    [Theory]
    [InlineData("", "GENERATESERIES(0, 23)")]
    [InlineData("VAR offsets = GENERATESERIES(0, 23)", "offsets")]
    [InlineData("VAR offsets = GENERATESERIES(0, 23) VAR seriesAlias = (offsets)", "seriesAlias")]
    [InlineData("VAR offsets = GENERATESERIES(0, 23)", "(VAR x = 1 RETURN offsets)")]
    public void ProjectedWindowKeyKeepsBaselineStart(string declarations, string source)
    {
        var query = $"""
            EVALUATE VAR WindowStart = [Trend start month]
            {declarations}
            VAR Months = SELECTCOLUMNS({source}, "Key", EDATE(WindowStart, [Value]))
            RETURN ADDCOLUMNS(Months, "Sales", [Net sales EUR])
            """;
        var dax = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR WindowStart = [Trend start month]", dax);
        Assert.Contains("RETURN CALCULATETABLE(ADDCOLUMNS(Months, \"Sales\", [Net sales EUR]), KEEPFILTERS(__ix_hl1))", dax);
    }

    [Fact]
    public void WindowCountAndRankKeepBaselineMeasures()
    {
        const string query = """
            EVALUATE VAR MaxDate = [Trend end month]
            VAR LimitRows = [Invoice line count]
            VAR WindowDates = TOPN(LimitRows, VALUES('Trend Date'[Month Start]), ABS('Trend Date'[Month Start] - MaxDate), ASC)
            RETURN SUMMARIZECOLUMNS('Trend Date'[Month Start], WindowDates, "Sales", [Net sales EUR])
            """;
        var dax = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR MaxDate = [Trend end month]", dax);
        Assert.Contains("VAR LimitRows = [Invoice line count]", dax);
        Assert.Contains("WindowDates, KEEPFILTERS(__ix_hl1), \"Sales\"", dax);
    }

    [Fact]
    public void TableAliasDoesNotTurnProjectionMeasureIntoGrain()
    {
        const string query = """
            EVALUATE VAR v = [Net sales EUR]
            VAR t = ADDCOLUMNS(VALUES('Trend Date'[Month Start]), "A", v)
            VAR u = t
            RETURN ADDCOLUMNS(u, "B", [Invoiced EUR])
            """;
        var dax = Success(query, new(Highlights: Account.Filters, HighlightMode: "dualQuery")).HighlightDax;
        Assert.Contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))", dax);
        Assert.Contains("RETURN CALCULATETABLE(ADDCOLUMNS(u, \"B\", [Invoiced EUR]), KEEPFILTERS(__ix_hl1))", dax);
    }

    [Theory]
    [InlineData("SUMMARIZE(t, 'Account'[Key], [A], \"B\", [Invoiced EUR])")]
    [InlineData("ADDCOLUMNS(DISTINCT(t), \"B\", [Invoiced EUR])")]
    [InlineData("DISTINCT(t)")]
    public void PrecomputedTableReceivesFilterBeforeGrouping(string output)
    {
        var query = $"EVALUATE VAR t = ADDCOLUMNS(VALUES('Account'[Key]), \"A\", [Net sales EUR]) RETURN {output}";
        var dax = Success(query, Account).Dax;
        Assert.Contains("VAR t = CALCULATETABLE(ADDCOLUMNS(", dax);
        Assert.Contains("\"A\", [Net sales EUR]), KEEPFILTERS(__ix_f1))", dax);
        if (output != "DISTINCT(t)") Assert.Contains($"RETURN CALCULATETABLE({output}, KEEPFILTERS(__ix_f1))", dax);
    }

    [Theory]
    [InlineData("NATURALLEFTOUTERJOIN")]
    [InlineData("NATURALINNERJOIN")]
    public void LeftJoinColumnCannotBecomeHighlightKey(string join)
    {
        var query = $"""EVALUATE {join}(ADDCOLUMNS(VALUES('Account'[Key]), "__hl_B", 1), ADDCOLUMNS(VALUES('Account'[Key]), "B", [Invoiced EUR]))""";
        var result = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", result.AppliedStrategy.HighlightMode);
        Assert.Contains("\"B\", [Invoiced EUR]), KEEPFILTERS(__ix_hl1)", result.HighlightDax);
        Assert.Null(DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery"), Schema).Dax);
    }

    [Fact]
    public void ReplacedOrderCannotDiscardOnlyFilterSite()
    {
        const string query = "EVALUATE VALUES('Trend Date'[Month Start]) ORDER BY [Net sales EUR] DESC";
        var sort = new SortKey(Column: new("Trend Date", "Month Start"));
        var result = DaxRewriter.Rewrite(query, Account with { OrderBy = [sort] }, Schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
        const string retained = """
            EVALUATE TOPN(5, VALUES('Trend Date'[Month Start]), 'Trend Date'[Month Start], ASC, [Net sales EUR], DESC)
            ORDER BY 'Trend Date'[Month Start] ASC, [Net sales EUR] DESC
            """;
        var ranked = Success(retained, Account with { OrderBy = [sort] });
        Assert.Equal(2, ranked.AppliedStrategy.InjectedSites);
        Assert.Equal(2, ranked.Dax!.Split("CALCULATE([Net sales EUR], KEEPFILTERS(").Length - 1);
    }

    [Fact]
    public void ParenthesizedMissingItemsSourceIsFilteredAndTracked()
    {
        const string query = """
            EVALUATE ADDCOLUMNS(ADDMISSINGITEMS('Trend Date'[Month Start],
                (SUMMARIZECOLUMNS('Trend Date'[Month Start], "A", [Net sales EUR])), 'Trend Date'[Month Start]), "B", [Invoiced EUR])
            """;
        var result = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", result.AppliedStrategy.HighlightMode);
        Assert.Contains("(SUMMARIZECOLUMNS('Trend Date'[Month Start], KEEPFILTERS(__ix_hl1), \"A\"", result.HighlightDax);
    }

    [Theory]
    [InlineData("KEEPFILTERS(ALL('Account'[Account Type]))")]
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
    [InlineData("DISTINCT(UNION(ROW(\"Computed\", [Net sales EUR]), ROW(\"Computed\", [Invoiced EUR])))")]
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
    [InlineData("", "NATURALLEFTOUTERJOIN(ADDCOLUMNS(VALUES('Account'[Key]), \"S\", 1), VALUES('Account'[Key]))", "S")]
    [InlineData("", "NATURALINNERJOIN(VALUES('Account'[Key]), ADDCOLUMNS(VALUES('Account'[Key]), \"S\", 1))", "S")]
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
