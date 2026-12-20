using DaxInteract.Core;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    private static readonly ModelSchema Items = new([new("Item")],
        [new("Item", "Color", "string"), new("Item", "Cost", "double"), new("Item", "Day", "date")], [], []);

    [Fact]
    public void ReviewedBindingsMatchHandAuthoredStringsNumbersAndDates()
    {
        const string dax = """
            EVALUATE CALCULATETABLE(
                FILTER('Item', 'Item'[Cost] >= @MinCost && @Until > 'Item'[Day]),
                TREATAS(@Colors, 'Item'[Color]))
            """;
        var review = QueryAnalyzer.SuggestBindings(dax, schema: Items);
        Assert.Empty(review.Diagnostics);
        Assert.Equal(["MinCost", "Until", "Colors"], review.Suggestions.Select(s => s.Name));
        Assert.All(review.Suggestions, s =>
        {
            Assert.Equal("schemaConfirmed", s.Evidence);
            Assert.False(string.IsNullOrWhiteSpace(s.Reason));
            Assert.Null(s.Binding.Default);
            Assert.Null(s.Binding.OnEmpty);
        });
        var manual = new QueryConfig(new()
        {
            ["Colors"] = new("filterValues", new("Item", "Color", "string")),
            ["MinCost"] = new("scalar", new("Item", "Cost", "double")),
            ["Until"] = new("scalar", new("Item", "Day", "date"))
        });
        var request = new InteractionRequest(Parameters: new()
        {
            ["Colors"] = J("""["red","blue"]"""), ["MinCost"] = J("12.5"), ["Until"] = J("\"2025-02-03\"")
        });
        Assert.Equal("refused", DaxRewriter.Rewrite(dax, request, Items).Status);
        var approved = new QueryConfig(review.Suggestions.ToDictionary(s => s.Name, s => s.Binding));
        Assert.Equivalent(manual, approved, strict: true);
        var actual = Success(dax, request with { Config = approved }, Items);
        Assert.Equal(Success(dax, request with { Config = manual }, Items).Dax, actual.Dax);
        Assert.Contains("dt\"2025-02-03T00:00:00\"", actual.Dax);
        Assert.Contains(">= 12.5", actual.Dax);
        Assert.Contains("\"blue\"", actual.Dax);
    }

    [Fact]
    public void RepeatedReferencesUseOriginalSpansAndDecodedModelNames()
    {
        const string dax = """
            -- @ghost
            EVALUATE FILTER('O''Brien', 'O''Brien'[A]]B] = @Choice ||
                /* @other */ @choice == 'o''brien'[a]]b] || 'O''Brien'[A]]B] = "@text")
            """;
        var schema = new ModelSchema([new("O'Brien")], [new("O'Brien", "A]B", "string")], [], []);
        var review = QueryAnalyzer.SuggestBindings(dax, schema: schema);
        Assert.Empty(review.Diagnostics);
        var proposal = Assert.Single(review.Suggestions);
        Assert.Equal("Choice", proposal.Name);
        Assert.Equal(new Binding("scalar", new("O'Brien", "A]B", "string")), proposal.Binding);
        Assert.Equal(["@Choice", "@choice"], proposal.Spans.Select(s =>
            dax.Split('\n')[s.Line - 1].Substring(s.Col - 1, s.Length)));
    }

    [Theory]
    [InlineData("TREATAS(@p, 'Item'[Cost])")]
    [InlineData("FILTER('Item', 'Item'[Color] = @p)")]
    [InlineData("ROW(\"Label\", @p)")]
    public void AnyDisagreementBlocksTheWholeNameButNotOtherBindings(string second)
    {
        string dax = $"EVALUATE CALCULATETABLE(FILTER('Item', 'Item'[Cost] < @Max), TREATAS(@P, 'Item'[Color]), {second})";
        var review = QueryAnalyzer.SuggestBindings(dax, schema: Items);
        Assert.Equal("Max", Assert.Single(review.Suggestions).Name);
        Assert.Equal(["@P", "@p"], review.Diagnostics.Where(d => d.Code == "DAXR2023_BINDING_CONFLICT")
            .Select(d => dax.Substring(d.Span.Col - 1, d.Span.Length)));
    }

    [Fact]
    public void AuthoredConfigurationWinsAndConflictsAreReported()
    {
        const string dax = "EVALUATE FILTER('Item', 'Item'[Cost] > @Min)";
        var binding = new Binding("scalar", new("Item", "Cost"), J("0"), "useDefault");
        var config = new QueryConfig(new() { ["min"] = binding });
        var review = QueryAnalyzer.SuggestBindings(dax, config, Items);
        Assert.Empty(review.Suggestions);
        Assert.Empty(review.Diagnostics);
        Assert.Same(binding, config.Parameters!["min"]);
        foreach (var wrong in new[] { new Binding("filterValues", new("Item", "Cost")),
            new Binding("scalar", new("Item", "Day")), new Binding("scalar", new("Item", "Cost", "date")) })
        {
            config.Parameters["min"] = wrong;
            var conflict = QueryAnalyzer.SuggestBindings(dax, config, Items);
            Assert.Empty(conflict.Suggestions);
            Assert.Contains(conflict.Diagnostics, d => d.Code == "DAXR2023_BINDING_CONFLICT");
            Assert.Same(wrong, config.Parameters["min"]);
        }
    }

    [Theory]
    [InlineData("'Item'[Cost] > @Min && NOT ISBLANK(@Min)")]
    [InlineData("'Item'[Cost] > (@Min)")]
    public void UnsupportedUseDoesNotHideAuthoredTypeConflict(string condition)
    {
        string dax = $"EVALUATE FILTER('Item', {condition})";
        var config = new QueryConfig(new() { ["Min"] = new("scalar", new("Item", "Cost", "date")) });
        var review = QueryAnalyzer.SuggestBindings(dax, config, Items);
        Assert.Empty(review.Suggestions);
        Assert.Contains(review.Diagnostics, d => d.Code == "DAXR2023_BINDING_CONFLICT");

        config.Parameters!["Min"] = new("scalar", new("Item", "Cost", "double"));
        var compatible = QueryAnalyzer.SuggestBindings(dax, config, Items);
        Assert.Empty(compatible.Suggestions);
        Assert.Empty(compatible.Diagnostics);
    }

    [Theory]
    [InlineData("scalar", "EVALUATE FILTER('Item', 'Item'[Stamp] > @When)")]
    [InlineData("filterValues", "EVALUATE TREATAS(@When, 'Item'[Stamp])")]
    public void AuthoredTimestampAliasMatchesSchema(string kind, string dax)
    {
        var schema = Items with { Columns = [new("Item", "Stamp", "Date/Time")] };
        var config = new QueryConfig(new() { ["When"] = new(kind, new("Item", "Stamp", "datetime")) });
        var review = QueryAnalyzer.SuggestBindings(dax, config, schema);
        Assert.Empty(review.Suggestions);
        Assert.Empty(review.Diagnostics);
    }

    [Theory]
    [InlineData("number", "double")]
    [InlineData("number", "int64")]
    [InlineData("number", "decimal")]
    [InlineData("number", "currency")]
    [InlineData("Int64", "Double")]
    [InlineData("date", "datetime")]
    [InlineData("datetime", "date")]
    public void AuthoredTypeMatchesSchemaWithinLiteralFamily(string hint, string modelType)
    {
        const string dax = "EVALUATE FILTER('Item', 'Item'[X] > @P)";
        var schema = Items with { Columns = [new("Item", "X", modelType)] };
        var config = new QueryConfig(new() { ["P"] = new("scalar", new("Item", "X", hint)) });
        var review = QueryAnalyzer.SuggestBindings(dax, config, schema);
        Assert.Empty(review.Suggestions);
        Assert.Empty(review.Diagnostics);
    }

    [Theory]
    [InlineData("date", "double")]
    [InlineData("string", "int64")]
    [InlineData("boolean", "number")]
    public void AuthoredTypeConflictsAcrossLiteralFamilies(string hint, string modelType)
    {
        const string dax = "EVALUATE TREATAS(@P, 'Item'[X])";
        var schema = Items with { Columns = [new("Item", "X", modelType)] };
        var config = new QueryConfig(new() { ["P"] = new("filterValues", new("Item", "X", hint)) });
        var review = QueryAnalyzer.SuggestBindings(dax, config, schema);
        Assert.Empty(review.Suggestions);
        var conflict = Assert.Single(review.Diagnostics);
        Assert.Equal("DAXR2023_BINDING_CONFLICT", conflict.Code);
        Assert.Equal("error", conflict.Severity);
    }

    [Fact]
    public void AuthoredTupleChecksEachColumnWithoutProposingABinding()
    {
        const string dax = "EVALUATE TREATAS(@Pairs, 'Item'[Cost], 'Item'[Day])";
        Field[] columns = [new("Item", "Cost", "number"), new("Item", "Day", "datetime")];
        var config = new QueryConfig(new() { ["Pairs"] = new("filterValues", Columns: columns) });
        var review = QueryAnalyzer.SuggestBindings(dax, config, Items);
        Assert.Empty(review.Suggestions);
        Assert.Empty(review.Diagnostics);

        columns[1] = new("Item", "Day", "number");
        var conflict = QueryAnalyzer.SuggestBindings(dax, config, Items);
        Assert.Empty(conflict.Suggestions);
        var diagnostic = Assert.Single(conflict.Diagnostics);
        Assert.Equal("DAXR2023_BINDING_CONFLICT", diagnostic.Code);
        Assert.Contains("'Item'[Day]", diagnostic.Message);
    }

    [Fact]
    public void AbsentSchemaOrUnrecognizedTypeLeavesOnlySyntaxEvidence()
    {
        const string dax = "EVALUATE TREATAS(@Colors, 'Item'[Color])";
        foreach (var schema in new ModelSchema?[] { null, Items with { Columns = [new("Item", "Color")] },
            Items with { Columns = [new("Item", "Color", "unknown")] } })
        {
            var suggestion = Assert.Single(QueryAnalyzer.SuggestBindings(dax, schema: schema).Suggestions);
            Assert.Equal("syntaxOnly", suggestion.Evidence);
            Assert.Equal(new Binding("filterValues", new("Item", "Color")), suggestion.Binding);
        }
    }

    [Theory]
    [InlineData("EVALUATE TREATAS(@P, 'Item'[Missing])")]
    [InlineData("EVALUATE TREATAS(@P, 'Item'[Cost], 'Item'[Day])")]
    [InlineData("EVALUATE TREATAS({@P}, 'Item'[Cost])")]
    [InlineData("EVALUATE FILTER('Item', [Cost] < @P)")]
    [InlineData("EVALUATE FILTER('Item', 'Item'[Cost] + 1 = @P)")]
    [InlineData("EVALUATE FILTER('Item', 'Item'[Cost] > @P + 1)")]
    [InlineData("DEFINE COLUMN 'Item'[Cost] = 1 EVALUATE FILTER('Item', 'Item'[Cost] = @P)")]
    [InlineData("DEFINE MEASURE 'Item'[Other] = @P EVALUATE TREATAS(@P, 'Item'[Cost])")]
    public void MissingLineageAndUnsupportedPositionsAreNotProposed(string dax)
    {
        var review = QueryAnalyzer.SuggestBindings(dax, schema: Items);
        Assert.Empty(review.Suggestions);
        Assert.Contains(review.Diagnostics, d => d.Code is "DAXR2023_BINDING_CONFLICT" or "DAXR2024_BINDING_UNRESOLVED");
    }

    [Fact]
    public void AmbiguousMetadataCannotConfirmAColumn()
    {
        const string dax = "EVALUATE FILTER('Item', 'Item'[Cost] < @Limit)";
        foreach (var schema in new[] { Items with { Measures = [new("Item", "Cost")] },
            Items with { Columns = [.. Items.Columns, new("item", "cost", "string")] } })
        {
            var review = QueryAnalyzer.SuggestBindings(dax, schema: schema);
            Assert.Empty(review.Suggestions);
            Assert.Contains(review.Diagnostics, d => d.Code == "DAXR2024_BINDING_UNRESOLVED");
        }
    }
}
