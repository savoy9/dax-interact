using System.Diagnostics;
using System.Text.Json;
using DaxInteract.Core;
using Semanticus.Dax.Syntax;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    private static string FileText(string name) => File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "Fixtures", name));
    private static JsonElement J(string json) => JsonSerializer.Deserialize(json, DaxJsonContext.Default.JsonElement);
    private static readonly ModelSchema Schema = JsonSerializer.Deserialize(FileText("schema.json"), DaxJsonContext.Default.ModelSchema)!;
    private static readonly InteractionRequest Account = JsonSerializer.Deserialize(FileText("request.json"), DaxJsonContext.Default.InteractionRequest)!;
    private static readonly Field Type = new("Account", "Account Type");
    private const string Kpi = """EVALUATE ROW("Sales", [Net sales EUR])""";
    private const string Param = """
        EVALUATE
        VAR SelectedTypes = TREATAS(@Types, 'Account'[Account Type])
        RETURN SUMMARIZECOLUMNS('Trend Date'[Year Month], SelectedTypes, "Sales", [Net sales EUR])
        """;

    private static RewriteResult Success(string dax, InteractionRequest request, ModelSchema? schema = null)
    {
        var result = DaxRewriter.Rewrite(dax, request, schema ?? Schema);
        Assert.True(result.Status != "refused", string.Join("\n", result.Diagnostics.Select(d => d.Message)));
        Assert.NotNull(result.Dax);
        Assert.Empty(DaxSyntaxTree.ParseQuery(result.Dax).GetDiagnostics());
        if (result.HighlightDax is not null) Assert.Empty(DaxSyntaxTree.ParseQuery(result.HighlightDax).GetDiagnostics());
        return result;
    }

    [Theory]
    [InlineData("04-round-2")]
    [InlineData("03-round-1")]
    [InlineData("02-pbi-style")]
    [InlineData("nonvisual-grain")]
    [InlineData("invoice-lines")]
    [InlineData("invoice-kpis")]
    public void Corpus(string name)
    {
        var source = FileText(name + ".dax");
        Assert.Equal(source, Success(source, new()).Dax);
        var result = Success(source, Account);
        Assert.Equal("ok", result.Status);
        Assert.Contains("KEEPFILTERS(", result.Dax);
        Assert.Contains("TREATAS({ \"Key Account\" }, 'Account'[Account Type])", result.Dax);
        var paired = Success(source, new(Highlights: Account.Filters, HighlightMode: "singleQuery"));
        Assert.Contains("\"__hl_Sales\"", paired.Dax);
        Assert.Null(paired.HighlightDax);
        var registry = new PreparedQueryRegistry();
        var prepared = registry.PrepareQuery(source, null, Schema);
        Assert.Equal("Canonical", prepared.Analysis.Tier);
        var times = new double[200];
        for (int i = -30; i < times.Length; i++)
        {
            var start = Stopwatch.GetTimestamp();
            var warm = registry.RewritePrepared(prepared.Handle, Account);
            if (i >= 0) times[i] = Stopwatch.GetElapsedTime(start).TotalMilliseconds;
            Assert.Equal(result.Dax, warm.Dax);
        }
        Array.Sort(times);
        Assert.True(times[189] < 2, $"{name} p95 {times[189]} ms");
        Assert.True(registry.Release(prepared.Handle));
        Assert.Equal("refused", registry.RewritePrepared(prepared.Handle, Account).Status);
    }

    [Fact]
    public void TrendGrainSurvivesUnrelatedFilter()
    {
        var source = FileText("04-round-2.dax");
        var result = Success(source, Account);
        var declarations = DaxSyntaxTree.ParseQuery(result.Dax!).Root.DescendantNodes()
            .OfType<VariableDeclarationSyntax>().ToDictionary(v => v.Identifier.Text, v => v.Initializer.ToString());
        Assert.Equal("SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start], MonthFilter)", declarations["Grain"]);
        Assert.Equal("SUMMARIZECOLUMNS('Trend Date'[Month Start], MonthFilter)", declarations["MonthKeys"]);
        Assert.Contains("GENERATESERIES(0, 23)", declarations["Months"]);
        Assert.Contains("NATURALLEFTOUTERJOIN(Grain, CALCULATETABLE(ADDCOLUMNS(MonthKeys,", result.Dax);
        var analysis = QueryLinter.Check(source, null, Schema);
        Assert.Contains(analysis.Variables, v => v.Name == "MonthFilter" && v.Classification == "filterTable");
        Assert.Contains(analysis.Variables, v => v.Name == "Grain" && v.Classification == "dimensionGrain");
        var date = new Predicate("set", new("Trend Date", "Year Month"), Values: [J("\"2026-01\"")]);
        Assert.Contains("[Month Start], KEEPFILTERS(MonthFilter), KEEPFILTERS(", Success(source, new([date])).Dax);
    }

    [Fact]
    public void CanonicalOutputAndEscaping()
    {
        var set = new Predicate("set", Type, Values: [J("\"Z\""), J("\"A\\\"X\""), J("\"Z\"")]);
        var blank = new Predicate("blank", Type, "isNotBlank");
        var a = Success(Kpi, new([set, blank]));
        var b = Success(Kpi, new([blank, set with { Values = [J("\"A\\\"X\""), J("\"Z\"")] }]));
        Assert.Equal(a.Dax, b.Dax);
        Assert.Equal(a.StateHash, b.StateHash);
        Assert.Equal("""
            DEFINE
            VAR __ix_f1 = FILTER(ALL('Account'[Account Type]), NOT ISBLANK('Account'[Account Type]))
            VAR __ix_f2 = TREATAS({ "A""X", "Z" }, 'Account'[Account Type])
            EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), KEEPFILTERS(__ix_f1), KEEPFILTERS(__ix_f2))
            """.ReplaceLineEndings("\n"), a.Dax);
    }

    [Fact]
    public void FilterFamilies()
    {
        var date = new Field("Trend Date", "Month Start");
        var predicates = new Predicate[]
        {
            new("range", date, Lower:J("\"2026-01-01\""), IncludeLower:false),
            new("datePart", date, Part:"quarter", Value:J("1")),
            new("text", Type, "contains", Value:J("\"a*b\"")),
            new("text", Type, "startsWith", Value:J("\"a\""), CaseSensitive:true),
            new("set", Operator:"tupleSet", Columns:[Type, new("Account","Key")], Values:[J("[\"A\",2]")]),
            new("set", Type, "notIn", Values:[J("3")], GroupOnKeys:[new("Account","Key")]),
            new("topN", Count:5, OrderBy:"[Net sales EUR]", RankingFields:[Type], IncomingFilters:Account.Filters)
        };
        var result = Success(Kpi, new(predicates));
        foreach (string expected in new[] { " > dt\"2026-01-01T00:00:00\"", "QUARTER(", "a~*b", "EXACT(LEFT(",
                     "(\"A\", 2)", "EXCEPT(ALL('Account'[Key])", "CALCULATETABLE(TOPN(5", "KEEPFILTERS(TREATAS(" })
            Assert.Contains(expected, result.Dax);
        var equals = new Predicate("text", Type, "equals", Value: J("\"Retail\""));
        Assert.Contains("TREATAS(", Success(Kpi, new([equals])).Dax);
        Assert.Contains("EXACT(UPPER(", Success(Kpi, new([equals]), Schema with { CaseSensitive = true }).Dax);
    }

    [Theory]
    [InlineData("highlightOnly", false, "highlightOnly")]
    [InlineData("singleQuery", false, "singleQuery")]
    [InlineData("dualQuery", false, "dualQuery")]
    [InlineData("auto", true, "highlightOnly")]
    [InlineData("auto", false, "singleQuery")]
    public void HighlightStrategies(string mode, bool cached, string expected)
    {
        var r = Success(Kpi, new(Highlights: Account.Filters, HighlightMode: mode, BaselineCached: cached));
        Assert.Equal(expected, r.AppliedStrategy.HighlightMode);
        Assert.Equal(expected == "dualQuery", r.HighlightDax is not null);
        Assert.Equal(expected == "singleQuery", r.Dax!.Contains("__hl_Sales"));
        Assert.Contains("KEEPFILTERS(", r.HighlightDax ?? r.Dax);
        if (r.HighlightDax is not null) Assert.Equal(Kpi, r.Dax);
    }

    [Fact]
    public void FallbackRequiresAuto()
    {
        const string query = "EVALUATE CALCULATETABLE('Invoices')";
        var r = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("degraded", r.Status);
        Assert.NotNull(r.HighlightDax);
        Assert.Contains(r.Diagnostics, d => d.Code == "DAXR3012_HIGHLIGHT_FALLBACK");
        var refused = DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery"), Schema);
        Assert.Null(refused.Dax);
        Assert.Contains(refused.Diagnostics, d => d.Code == "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT");
        var ranked = Success(FileText("invoice-lines.dax"), new(Highlights: Account.Filters, BaselineCached: true));
        Assert.Equal("singleQuery", ranked.AppliedStrategy.HighlightMode);
    }

    [Fact]
    public void ElisionDefaultsAndReplacement()
    {
        QueryConfig Config(string? policy) => new(new() { ["Types"] = new("filterValues", Type, J("[\"A\"]"), policy) });
        Assert.Contains("TREATAS({ \"A\" },", Success(Param, new(Config: Config("useDefault"))).Dax);
        var cleared = Success(Param, new(Config: Config("elide")));
        Assert.DoesNotContain("SelectedTypes", cleared.Dax);
        Assert.DoesNotContain("TREATAS", cleared.Dax);
        var replacement = Account.Filters![0] with { Mode = "replace" };
        var bound = Success(Param, new([replacement], Config: Config(null)));
        Assert.Contains("TREATAS({ \"Key Account\" }", bound.Dax);
        Assert.Equal(0, bound.AppliedStrategy.InjectedSites);
        Assert.Null(DaxRewriter.Rewrite(Param, new(Config: Config("error")), Schema).Dax);
        Assert.Null(DaxRewriter.Rewrite(Kpi, new([replacement]), Schema).Dax);
    }

    [Fact]
    public void FilterSlotsAndScalar()
    {
        const string dax = "EVALUATE TOPN(@Size, CALCULATETABLE('Invoices', @A, @Rest), 'Invoices'[Billing Date], ASC)";
        var config = new QueryConfig(new()
        {
            ["Size"] = new("scalar", Default: J("10")),
            ["A"] = new("filterTable", Type),
            ["Rest"] = new("filterSlot")
        });
        var cleared = Success(dax, new(Config: config));
        Assert.DoesNotContain("@", cleared.Dax);
        Assert.Contains("TOPN(10", cleared.Dax);
        var result = Success(dax, new([Account.Filters![0], new("blank", new("Invoices", "Ship Date"), "isBlank")],
            Parameters: new() { ["Size"] = J("20") }, Config: config));
        Assert.Contains("TOPN(20", result.Dax);
        Assert.Contains("KEEPFILTERS(TREATAS(", result.Dax);
        Assert.Contains("ISBLANK(", result.Dax);
    }

    [Fact]
    public void PagingAndAlignment()
    {
        var dax = FileText("invoice-lines.dax");
        var sort = JsonSerializer.Deserialize(FileText("sort.json"), DaxJsonContext.Default.InteractionRequest)!;
        var first = Success(dax, sort);
        Assert.Contains("[Invoice line sales EUR], DESC, 'Invoices'[Ingestion Row Id], ASC", first.Dax);
        Assert.Contains("ORDER BY [Sales] DESC, [RowId] ASC", first.Dax);
        var page = sort with { StartAt = new([J("50"), J("42")], first.StateHash!) };
        Assert.Contains(DaxRewriter.Rewrite(dax, page, Schema).Diagnostics, d => d.Code == "DAXR2032_CAPPED_CURSOR");
        Assert.DoesNotContain("START AT", Success(dax, page with { Filters = Account.Filters }).Dax);
        Assert.DoesNotContain("START AT", Success(dax, page with { OrderBy = [new("Line")] }).Dax);
        Assert.DoesNotContain(QueryLinter.Check(dax, null, Schema).Diagnostics, d => d.Code == "DAXR3020_SORT_MISMATCH");
        Assert.Contains(QueryLinter.Check(FileText("02-pbi-style.dax"), null, Schema).Diagnostics, d => d.Code == "DAXR3020_SORT_MISMATCH");
    }

    [Fact]
    public void BackingSortAndNonVisual()
    {
        var dax = "EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], \"Sales\", [Net sales EUR])";
        var result = Success(dax, new([Account.Filters![0] with { Mode = "nonVisual" }],
            OrderBy: [new(Column: new("Trend Date", "Year Month"))]));
        Assert.Contains("SUMMARIZECOLUMNS('Trend Date'[Month Start],", result.Dax);
        Assert.Contains("NONVISUAL(TREATAS(", result.Dax);
        Assert.Contains("ORDER BY 'Trend Date'[Month Start] ASC", result.Dax);
    }

    [Fact]
    public void DiagnosticsAndHints()
    {
        var config = new QueryConfig(new() { ["Unused"] = new("scalar") });
        var lint = QueryLinter.Check(Param, config, Schema);
        Assert.Contains(lint.Diagnostics, d => d.Code == "DAXR2022_UNUSED_PARAMETER");
        Assert.Contains(lint.Diagnostics, d => d.Code == "DAXR2020_UNBOUND_REQUIRED_PARAMETER" && d.Span.Line == 2);
        Assert.Equal("degraded", DaxRewriter.Rewrite(Kpi, Account).Status);
        const string union = "UNION('Invoices','Invoices')";
        foreach (var query in new[] { "EVALUATE " + union, "EVALUATE ROW(", "EVALUATE 'Missing'", "EVALUATE 'Invoices' EVALUATE 'Invoices'" })
        {
            var r = DaxRewriter.Rewrite(query, Account, Schema);
            Assert.Equal("refused", r.Status);
            Assert.Null(r.Dax);
            Assert.Contains(r.Diagnostics, d => d.Severity == "error" && d.FixHint.Length > 0);
        }
        Assert.Contains("CALCULATETABLE(UNION(", Success("EVALUATE\n-- @dax-interact: filter-target\n" + union, Account).Dax);
    }

    private static ModelSchema SpacePartsInfoViews()
    {
        var views = J(FileText("spaceparts-live-infoview.json"));
        return ModelSchema.FromInfoViews(views.GetProperty("tables"), views.GetProperty("columns"),
            views.GetProperty("relationships"), views.GetProperty("measures"));
    }

    [Theory]
    [InlineData("Invoices", "Customer Key", "string")]
    [InlineData("Invoices", "Product Key", "int64")]
    [InlineData("Invoices", "OTD Indicator", "boolean")]
    [InlineData("Invoices", "Net Invoice Value", "Number")]
    [InlineData("Invoices", "Billing Date", "Date")]
    [InlineData("Forecast", "Forecast (EUR)", "Currency")]
    public void SpacePartsInfoViewTypes(string table, string column, string expected)
    {
        var model = new ModelIndex(SpacePartsInfoViews());
        var field = new Field(table, column);
        Assert.Equal(expected, model.Column(field)?.DataType);
        Assert.Equal(expected, Filters.TypeOf(model, field));
    }

    [Theory]
    [InlineData("Text", "string")]
    [InlineData("integer", "int64")]
    [InlineData("TRUE/FALSE", "boolean")]
    [InlineData("String", "String")]
    [InlineData("Int64", "Int64")]
    [InlineData("Boolean", "Boolean")]
    [InlineData("Decimal", "Decimal")]
    [InlineData("Double", "Double")]
    [InlineData("Date/Time", "Date/Time")]
    public void CachedColumnTypes(string type, string expected)
    {
        var model = new ModelIndex(new([new("T")], [new("T", "C", type)], [], []));
        Assert.Equal(expected, Filters.TypeOf(model, new("T", "C")));
        Assert.Equal(expected, Filters.TypeOf(model, new("T", "C", "date")));
    }

    [Fact]
    public void UnknownInfoViewTypesRetainMetadataAndFallBackToFieldHints()
    {
        var schema = ModelSchema.FromInfoViews(J("""[{"Name":"T"}]"""),
            J("""[{"Table":"T","Name":"C","DataType":"Unknown"}]"""), J("[]"), J("[]"));
        Assert.Equal("Unknown", schema.Columns[0].DataType);
        Assert.Equal("date", Filters.TypeOf(new(schema), new("T", "C", "date")));
    }

    [Fact]
    public void SpacePartsBindingsAndCursorInheritColumnTypes()
    {
        var schema = SpacePartsInfoViews();
        const string dax = """
            EVALUATE CALCULATETABLE(ROW("AsOf", @AsOf), TREATAS(@Dates, 'Invoices'[Billing Date]))
            """;
        var config = new QueryConfig(new()
        {
            ["AsOf"] = new("scalar", Billing),
            ["Dates"] = new("filterValues", Billing)
        });
        var result = Success(dax, new([new("set", Billing, Values: [J("\"2026-01-01\"")])],
            Parameters: new() { ["AsOf"] = J("\"2026-02-01\"") }, Config: config), schema);
        Assert.Contains("ROW(\"AsOf\", dt\"2026-02-01T00:00:00\")", result.Dax);
        Assert.Contains("TREATAS({ dt\"2026-01-01T00:00:00\" }", result.Dax);

        const string query = "EVALUATE VALUES('Invoices'[Billing Date])";
        var sort = new InteractionRequest(OrderBy: [new(Column: Billing)]);
        var first = Success(query, sort, schema);
        var page = sort with { StartAt = new([J("\"2026-03-01\"")], first.StateHash!) };
        Assert.Contains("START AT dt\"2026-03-01T00:00:00\"", Success(query, page, schema).Dax);
    }

    [Fact]
    public void InfoViewsAndActiveGraph()
    {
        var live = new ModelIndex(SpacePartsInfoViews());
        Assert.True(live.Reaches("Customers", "Invoices"));
        Assert.False(live.Reaches("Invoices", "Customers"));
        var schema = ModelSchema.FromInfoViews(J("""[{"[Name]":"Account"},{"[Name]":"Invoices"}]"""),
            J("""{"rows":[{"[Table]":"Account","[Name]":"Account Type","[IsKey]":true},{"[Table]":"Invoices","[Name]":"ID"}]}"""),
            J("""[{"FromTable":"Invoices","FromColumn":"ID","ToTable":"Account","ToColumn":"Account Type","CrossFilteringBehavior":"BothDirections"}]"""), J("[]"));
        Assert.True(schema.Columns[0].IsKey);
        const string query = "EVALUATE VALUES('Invoices'[ID])";
        Assert.Contains("KEEPFILTERS(", Success(query, Account, schema).Dax);
        Assert.Contains("KEEPFILTERS(", Success("EVALUATE VALUES('Account'[Account Type])",
            new([new("set", new("Invoices", "ID"), Values: [J("1")])]), schema).Dax);
        var inactive = schema with { Relationships = [schema.Relationships[0] with { IsActive = false }] };
        Assert.Null(DaxRewriter.Rewrite(query, Account, inactive).Dax);
    }

    [Fact]
    public void ElisionAndAutomaticInjectionCompose()
    {
        const string dax = """
            DEFINE VAR F = TREATAS(@Types, 'Account'[Account Type])
            EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], F, "Sales", [Net sales EUR])
            """;
        var config = new QueryConfig(new() { ["Types"] = new("filterValues", Type) });
        var remaining = new Predicate("blank", new("Invoices", "Ship Date"), "isBlank");
        var r = Success(dax, new([remaining], Config: config));
        Assert.DoesNotContain("VAR F =", r.Dax);
        Assert.Contains("DEFINE\nVAR __ix_f1", r.Dax);
        Assert.Contains("KEEPFILTERS(__ix_f1)", r.Dax);
        Assert.DoesNotContain("DEFINE", Success(dax, new(Config: config)).Dax);
        Assert.Null(DaxRewriter.Rewrite("EVALUATE TREATAS(@Types, 'Account'[Account Type])", new(Config: config), Schema).Dax);
    }

    [Fact]
    public void IgnoreHintsAndReservedNames()
    {
        const string dax = """
            EVALUATE
            -- @dax-interact: ignore-filters
            VAR __ix_f1 = [Trend start month]
            RETURN ROW("Sales", [Net sales EUR])
            """;
        var result = Success(dax, new([new("blank", Type, "isBlank")]));
        Assert.Contains("VAR __ix_f1 = [Trend start month]", result.Dax);
        Assert.Contains("VAR __ix_f2 = FILTER(", result.Dax);
    }

    [Fact]
    public void AddColumnsSortUsesSourceInsideCap()
    {
        const string dax = """
            EVALUATE ADDCOLUMNS(TOPN(10, 'Invoices', 'Invoices'[Billing Date], ASC), "Sales", [Invoice line sales EUR])
            """;
        var result = Success(dax, new(OrderBy: [new("Sales", Direction: "desc")]));
        Assert.Contains("TOPN(10, 'Invoices', [Invoice line sales EUR], DESC)", result.Dax);
        Assert.EndsWith("ORDER BY [Sales] DESC", result.Dax);
    }

    [Fact]
    public void InvalidInputsOmitDaxAtJsonBoundary()
    {
        var bad = DaxRewriter.Rewrite(Kpi, new([new("set", Type, Values: [J("[1,2]")])]), Schema);
        var json = J(JsonSerializer.Serialize(bad, DaxJsonContext.Default.RewriteResult));
        Assert.Equal("refused", json.GetProperty("status").GetString());
        Assert.False(json.TryGetProperty("dax", out _));
        Assert.False(json.TryGetProperty("highlightDax", out _));
        Assert.Throws<JsonException>(() => JsonSerializer.Deserialize("""{"filtres":[]}""", DaxJsonContext.Default.InteractionRequest));
    }
}
