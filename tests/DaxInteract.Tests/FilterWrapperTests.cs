using System.Globalization;
using DaxInteract.Core;
using Semanticus.Dax.Syntax;
using Call = Semanticus.Dax.Syntax.CallExpressionSyntax;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    private const string ResultFilter = """
        EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([V]))
        """;
    private const string ProjectedFilter = """
        EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[D])
        """;
    private static readonly ModelSchema DateModel = new([new("T")],
        [new("T", "D", "Date"), new("T", "K", "String"), new("T", "X", "Double")], [], []);
    private static readonly Predicate SinceJanuary = new("range", new("T", "D", "Date"), Lower: J("\"2024-01-01\""));

    [Theory]
    [InlineData(ResultFilter, false)]
    [InlineData(ResultFilter, true)]
    [InlineData(ProjectedFilter, false)]
    [InlineData(ProjectedFilter, true)]
    public void FilterWrapperIntersectsDatesBeforeAggregationOrProjection(string query, bool withSchema)
    {
        var schema = withSchema ? DateModel : null;
        var analysis = QueryAnalyzer.AnalyzeQuery(query, null, schema);
        Assert.Equal("Canonical", analysis.Tier);
        Assert.True(analysis.Capabilities.CrossFilter);
        var result = DaxRewriter.Rewrite(query, new([SinceJanuary]), schema);
        Assert.Equal(withSchema ? "ok" : "degraded", result.Status);
        Assert.NotNull(result.Dax);
        var reference = query == ResultFilter
            ? """EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x", 'T'[D] >= dt"2024-01-01"), NOT ISBLANK([V]))"""
            : """EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY() && 'T'[D] >= dt"2024-01-01"), "Day", 'T'[D])""";
        var keys = DateKeys(result.Dax);
        Assert.Equal(DateKeys(reference), keys);
        Assert.True(keys.Length < DateKeys(query).Length);
        Assert.Contains(new DateOnly(2024, 1, 1), keys);
        Assert.DoesNotContain(new DateOnly(2023, 12, 31), keys);
    }

    [Theory]
    [InlineData(ResultFilter)]
    [InlineData(ProjectedFilter)]
    public void FilterWrapperKeepsAuthoredUpperBoundAndExclusiveInteraction(string query)
    {
        query = query.Replace("'T'[K]=\"x\"", """'T'[K]="x", 'T'[D] <= TODAY()""");
        var result = Success(query, new([SinceJanuary with { IncludeLower = false }]), DateModel);
        Assert.Equal(query == ProjectedFilter ? [new DateOnly(2024, 1, 2), new DateOnly(2024, 1, 3)]
            : new[] { new DateOnly(2024, 1, 3) }, DateKeys(result.Dax!));
    }

    [Fact]
    public void ProjectedFilterIntersectsBothBoundsAtOneSite()
    {
        var until = SinceJanuary with { Lower = null, Upper = J("\"2024-01-02\"") };
        var result = Success(ProjectedFilter, new([SinceJanuary, until]), DateModel);
        Assert.Equal(1, result.AppliedStrategy.InjectedSites);
        Assert.Equal([new DateOnly(2024, 1, 1), new DateOnly(2024, 1, 2)], DateKeys(result.Dax!));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ResultFilterAggregatesFilteredRowsBeforeRemovingBlanks(bool withSchema)
    {
        const string query = """EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[D] >= dt"2024-01-01"), NOT ISBLANK([V]))""";
        const string reference = """EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[D] >= dt"2024-01-01", 'T'[K]="x"), NOT ISBLANK([V]))""";
        var interaction = new Predicate("set", new("T", "K"), Values: [J("\"x\"")]);
        var result = DaxRewriter.Rewrite(query, new([interaction]), withSchema ? DateModel : null);
        Assert.Equal(withSchema ? "ok" : "degraded", result.Status);
        Assert.NotNull(result.Dax);

        var baseline = AggregateRows(query);
        var expected = new[] { (new DateOnly(2024, 1, 1), 5), (new DateOnly(2024, 1, 3), 0) };
        Assert.Equal(new[] { (new DateOnly(2024, 1, 1), 14), (new DateOnly(2024, 1, 2), 7),
            (new DateOnly(2024, 1, 3), 5) }, baseline);
        Assert.Equal(expected, AggregateRows(reference));
        Assert.Equal(expected, AggregateRows(result.Dax));
    }

    [Theory]
    [InlineData("""EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D], 'T'[K]), 'T'[D] <= TODAY()), "Day", 'T'[D])""")]
    [InlineData("""EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= MAX('T'[D])), "Day", 'T'[D])""")]
    [InlineData("""EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[K])""")]
    [InlineData("""EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([Other]))""")]
    [InlineData("""EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "D", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([D]))""")]
    [InlineData("""EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), REMOVEFILTERS('T'[K])), NOT ISBLANK([V]))""")]
    [InlineData("""EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[D] <= MAX('T'[D])), NOT ISBLANK([V]))""")]
    public void AmbiguousFilterWrappersAreRefused(string query)
    {
        Assert.Equal("Incompatible", QueryLinter.Check(query).Tier);
        var result = DaxRewriter.Rewrite(query, new([SinceJanuary]));
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void ResultFilterWithMeasureAliasIsRefused()
    {
        var schema = DateModel with { Measures = [new("T", "V")] };
        Assert.Equal("Incompatible", QueryLinter.Check(ResultFilter, null, schema).Tier);
        var result = DaxRewriter.Rewrite(ResultFilter, new([SinceJanuary]), schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void ProjectedFilterCannotIntersectAnotherColumnFromTheSameTable()
    {
        var result = DaxRewriter.Rewrite(ProjectedFilter, new([new("set", new("T", "K"), Values: [J("\"x\"")])]), DateModel);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");
    }

    [Fact]
    public void UnusedScalarCannotTakeThePlaceOfTheProjectedFilterTarget()
    {
        var schema = DateModel with
        {
            Tables = [.. DateModel.Tables, new("U")],
            Columns = [.. DateModel.Columns, new("U", "K", "String")]
        };
        var query = "DEFINE VAR unused = SUM('T'[X])\n" + ProjectedFilter;
        var disconnected = new Predicate("set", new("U", "K"), Values: [J("\"x\"")]);
        var result = DaxRewriter.Rewrite(query, new([disconnected]), schema);
        Assert.Null(result.Dax);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2004_AMBIGUOUS_FILTER_TARGET");

        var matching = Success(query, new([SinceJanuary]), schema);
        Assert.Equal(DateKeys(ProjectedFilter).Where(d => d >= new DateOnly(2024, 1, 1)), DateKeys(matching.Dax!));
    }

    // Evaluate the limited aggregate-wrapper forms used above, not arbitrary DAX.
    private static (DateOnly Date, int Sum)[] AggregateRows(string query)
    {
        var tree = DaxSyntaxTree.ParseQuery(query);
        Assert.Empty(tree.GetDiagnostics());
        var vars = tree.Root.DescendantNodes().OfType<QueryVariableDefinitionSyntax>()
            .ToDictionary(v => v.Identifier.ValueText, v => v.Initializer);
        var rows = new[]
        {
            (Date: new DateOnly(2023, 12, 31), K: "x", X: (int?)11),
            (Date: new DateOnly(2024, 1, 1), K: "x", X: (int?)2),
            (Date: new DateOnly(2024, 1, 1), K: "x", X: (int?)3),
            (Date: new DateOnly(2024, 1, 1), K: "y", X: (int?)9),
            (Date: new DateOnly(2024, 1, 2), K: "x", X: (int?)null),
            (Date: new DateOnly(2024, 1, 2), K: "y", X: (int?)7),
            (Date: new DateOnly(2024, 1, 3), K: "x", X: (int?)0),
            (Date: new DateOnly(2024, 1, 3), K: "y", X: (int?)5)
        };

        bool Matches(ExpressionSyntax filter, (DateOnly Date, string K, int? X) row)
        {
            if (filter is IdentifierNameSyntax id) return Matches(vars[id.ValueText], row);
            if (filter is Call call && call.FunctionName == "KEEPFILTERS")
                return Matches(((ArgumentSyntax)call.ArgumentList.Arguments.Single()).Expression, row);
            if (filter.ToString() == """TREATAS({ "x" }, 'T'[K])""" || filter.ToString() == "'T'[K]=\"x\"")
                return row.K == "x";
            if (filter.ToString() == "'T'[D] >= dt\"2024-01-01\"") return row.Date >= new DateOnly(2024, 1, 1);
            throw new NotSupportedException(filter.ToString());
        }

        var outer = Assert.IsType<Call>(tree.Root.DescendantNodes().OfType<EvaluateStatementSyntax>().Single().Expression);
        Assert.Equal("FILTER", outer.FunctionName);
        var outerArgs = outer.ArgumentList.Arguments.Cast<ArgumentSyntax>().Select(a => a.Expression).ToArray();
        Assert.Equal("NOT ISBLANK([V])", outerArgs[1].ToString());
        var calculation = Assert.IsType<Call>(outerArgs[0]);
        Assert.Equal("CALCULATETABLE", calculation.FunctionName);
        var calcArgs = calculation.ArgumentList.Arguments.Cast<ArgumentSyntax>().Select(a => a.Expression).ToArray();
        var summary = Assert.IsType<Call>(calcArgs[0]);
        Assert.Equal("SUMMARIZECOLUMNS", summary.FunctionName);
        var summaryArgs = summary.ArgumentList.Arguments.Cast<ArgumentSyntax>().Select(a => a.Expression).ToArray();
        Assert.Equal("'T'[D]", summaryArgs[0].ToString());
        Assert.Equal("\"V\"", summaryArgs[^2].ToString());
        Assert.Equal("SUM('T'[X])", summaryArgs[^1].ToString());
        var filters = calcArgs.Skip(1).Concat(summaryArgs.Skip(1).SkipLast(2)).ToArray();
        return rows.Where(row => filters.All(filter => Matches(filter, row)))
            .GroupBy(row => row.Date).OrderBy(group => group.Key)
            .Select(group => (Date: group.Key, Values: group.Where(row => row.X.HasValue).Select(row => row.X!.Value).ToArray()))
            .Where(group => group.Values.Length > 0)
            .Select(group => (group.Date, group.Values.Sum())).ToArray();
    }

    // Evaluate just the date sets in these fixtures. One nonblank row per date, K="y" on Jan 2.
    private static DateOnly[] DateKeys(string query)
    {
        var tree = DaxSyntaxTree.ParseQuery(query);
        Assert.Empty(tree.GetDiagnostics());
        var vars = tree.Root.DescendantNodes().OfType<QueryVariableDefinitionSyntax>()
            .ToDictionary(v => v.Identifier.ValueText, v => v.Initializer);
        var today = new DateOnly(2024, 1, 3);
        var all = Enumerable.Range(-3, 5).Select(today.AddDays).ToArray();

        bool Matches(ExpressionSyntax predicate, DateOnly date) => predicate switch
        {
            BinaryExpressionSyntax { OperatorToken.Text: "&&" } andAlso =>
                Matches(andAlso.Left, date) && Matches(andAlso.Right, date),
            BinaryExpressionSyntax b when b.Left.ToString() == "'T'[D]" => b.OperatorToken.Text switch
            {
                "<=" when b.Right.ToString() == "TODAY()" => date <= today,
                "<=" => date <= Bound(b.Right),
                ">=" => date >= Bound(b.Right),
                ">" => date > Bound(b.Right),
                _ => throw new NotSupportedException(b.ToString())
            },
            _ when predicate.ToString() == "'T'[K]=\"x\"" => date.Day != 2,
            _ when predicate.ToString() is "NOT ISBLANK([V])" or "NOT(ISBLANK('T'[D]))" => true,
            _ => throw new NotSupportedException(predicate.ToString())
        };

        static DateOnly Bound(ExpressionSyntax value) =>
            DateOnly.ParseExact(Assert.IsType<LiteralExpressionSyntax>(value).Token.ValueText[..10], "yyyy-MM-dd", CultureInfo.InvariantCulture);

        IEnumerable<DateOnly> Keys(ExpressionSyntax expression, IEnumerable<DateOnly> context)
        {
            if (expression is IdentifierNameSyntax id) return Keys(vars[id.ValueText], all);
            var call = Assert.IsType<Call>(expression);
            var args = call.ArgumentList.Arguments.Cast<ArgumentSyntax>().Select(a => a.Expression).ToArray();
            IEnumerable<DateOnly> Apply(IEnumerable<DateOnly> dates, ExpressionSyntax filter) =>
                filter is BinaryExpressionSyntax ? dates.Where(d => Matches(filter, d)) : dates.Intersect(Keys(filter, context));

            return call.FunctionName switch
            {
                "ALL" when args.Single().ToString() == "'T'[D]" => all,
                "FILTER" => Keys(args[0], context).Where(d => Matches(args[1], d)),
                "INTERSECT" => Keys(args[0], context).Intersect(Keys(args[1], context)),
                "KEEPFILTERS" or "SELECTCOLUMNS" => Keys(args[0], context),
                "SUMMARIZECOLUMNS" => args.Skip(1).TakeWhile(a => a is not LiteralExpressionSyntax)
                    .Aggregate(context, Apply),
                "CALCULATETABLE" => Keys(args[0], args.Skip(1).Aggregate(context, Apply)),
                _ => throw new NotSupportedException(call.ToString())
            };
        }

        return Keys(tree.Root.DescendantNodes().OfType<EvaluateStatementSyntax>().Single().Expression, all).ToArray();
    }
}
