using System.Diagnostics;
using DaxInteract.Core;
using Semanticus.Dax.Syntax;

namespace DaxInteract.Tests;

public partial class EngineTests
{
    private static readonly Field Month = new("Trend Date", "Year Month");
    private static readonly Field Billing = new("Invoices", "Billing Date");
    private static readonly Predicate DateFilter = new("set", Month, Values: [J("\"2026-01\"")]);

    [Theory]
    [InlineData("filterValues")]
    [InlineData("filterTable")]
    [InlineData("filterSlot")]
    public void SingleColumnBindingTypesMatchingPredicatesWithoutSchema(string kind)
    {
        var slot = kind == "filterValues" ? "TREATAS(@Dates, 'Invoices'[Billing Date])" : "@Dates";
        var dax = $"EVALUATE CALCULATETABLE(ROW(\"N\", 1), {slot})";
        var binding = new Binding(kind, Billing with { DataType = "date" });
        RewriteResult Run(string input) => DaxRewriter.Rewrite(dax, new([new("set", Billing, Values: [J(input)])],
            Config: new(new() { ["Dates"] = binding })));
        Assert.Contains("dt\"2025-01-01T00:00:00\"", Run("\"2025-01-01\"").Dax);
        Assert.Equal("refused", Run("\"not-a-date\"").Status);
    }

    [Fact]
    public void DeferredJsonStringsReportDecodingFailuresAsJsonErrors()
    {
        var empty = J("[]");
        Assert.Throws<System.Text.Json.JsonException>(() =>
            ModelSchema.FromInfoViews(J("""[{"\ud800":"x"}]"""), empty, empty, empty));
        var config = new QueryConfig(new() { ["N"] = new("scalar") });
        Assert.Throws<System.Text.Json.JsonException>(() => DaxRewriter.Rewrite("EVALUATE ROW(\"N\", @N)",
            new(Parameters: new() { ["N"] = J("""{"kind":"\ud800"}""") }, Config: config)));
    }

    [Theory]
    [InlineData("""{"\ud800":1}""")]
    [InlineData("""{"\ud800":1,"kind":"set"}""")]
    public void MalformedParameterKeysAreJsonErrors(string json)
    {
        const string dax = "EVALUATE ROW(\"N\", @N)";
        var value = J(json);
        var config = new QueryConfig(new() { ["N"] = new("scalar", Default: value, OnEmpty: "useDefault") });
        Assert.Throws<System.Text.Json.JsonException>(() => new PreparedQueryRegistry().PrepareQuery(dax, config));
        Assert.Throws<System.Text.Json.JsonException>(() => DaxRewriter.Rewrite(dax,
            new(Parameters: new() { ["N"] = value }, Config: new(new() { ["N"] = new("scalar") }))));
    }

    [Theory]
    [InlineData("""{"\ud800":1}""")]
    [InlineData("""{"table":{"\ud800":1}}""")]
    public void MalformedInfoViewWrapperKeysAreJsonErrors(string json)
    {
        var empty = J("[]");
        Assert.Throws<System.Text.Json.JsonException>(() => ModelSchema.FromInfoViews(J(json), empty, empty, empty));
    }

    [Theory]
    [InlineData("Date/Time")]
    [InlineData("unknown")]
    [InlineData(null)]
    public void DateHintsSurviveInfoViewAndSyntaxOnlyFallback(string? type)
    {
        var date = Billing with { DataType = "datetime" };
        var schema = Schema with { Columns = Schema.Columns.Select(c =>
            c.Table == date.Table && c.Name == date.Column ? c with { DataType = type } : c).ToArray() };
        var value = J("\"2026-01-01\"");
        Assert.Contains("dt\"2026-01-01T00:00:00\"", Success(Kpi, new([new("set", date, Values: [value])]), schema).Dax);
        var request = new InteractionRequest(Config: new(new() { ["When"] = new("scalar", date, value) }));
        Assert.Contains("dt\"2026-01-01T00:00:00\"", DaxRewriter.Rewrite("EVALUATE ROW(\"D\", @When)", request).Dax);
    }

    [Fact]
    public void TupleBindingAlignsSelectedValuesWithDeclaredColumns()
    {
        const string dax = "EVALUATE CALCULATETABLE(ROW(\"A\", 1), TREATAS(@Pairs, 'Account'[Account Type], 'Account'[Key]))";
        var binding = new Binding("filterValues", Columns: [Type, new("Account", "Key")], Default: J("[[\"old\",0]]"));
        var tuple = new Predicate("set", Columns: [new("account", "KEY"), Type], Operator: "tupleSet",
            Values: [J("[7,\"new\"]"), J("[9,\"other\"]")]);
        var result = Success(dax, new([tuple], Config: new(new() { ["Pairs"] = binding })));
        Assert.Contains("{ (\"new\", 7), (\"other\", 9) }", result.Dax);
        Assert.DoesNotContain("old", result.Dax);
    }

    [Fact]
    public void CommutativeFiltersPreserveCursorState()
    {
        var text = new Predicate("text", Type, "equals", Terms: ["Two", "One", "Two"]);
        var date = new Predicate("datePart", Billing, Part: "month", Values: [J("2"), J("1"), J("2")]);
        var blank = new Predicate("blank", Type, "isBlank");
        var either = new Predicate("anyOf", Columns: [Type], Alternatives: [[text], [blank], [text]]);
        var sorted = text with { Terms = ["One", "Two"] };
        var a = Success(Kpi, new([text, date, either]));
        var b = Success(Kpi, new([sorted, date with { Values = [J("1"), J("2")] },
            either with { Alternatives = [[blank], [sorted]] }]));
        Assert.Equal(a.Dax, b.Dax);
        Assert.Equal(a.StateHash, b.StateHash);
    }

    [Theory]
    [InlineData("filterTable")]
    [InlineData("filterSlot")]
    public void TupleBindingsPreserveDateHintsWithoutSchema(string kind)
    {
        const string dax = "EVALUATE CALCULATETABLE(ROW(\"A\", 1), @Pairs)";
        var binding = new Binding(kind, Columns: [Billing with { DataType = "datetime" }, Type], OnEmpty: "error");
        var tuple = new Predicate("set", Columns: [Type, Billing], Operator: "tupleSet", Values: [J("[\"A\",\"2026-01-01\"]")]);
        var result = DaxRewriter.Rewrite(dax, new([tuple], Config: new(new() { ["Pairs"] = binding })));
        Assert.Contains("(dt\"2026-01-01T00:00:00\", \"A\")", result.Dax);
    }

    [Fact]
    public void SyntaxOnlyCursorPreservesDateHint()
    {
        const string dax = "EVALUATE VALUES('Invoices'[Billing Date])";
        var request = new InteractionRequest(OrderBy: [new(Column: Billing with { DataType = "date" })]);
        var first = DaxRewriter.Rewrite(dax, request);
        var next = DaxRewriter.Rewrite(dax, request with { StartAt = new([J("\"2026-01-01\"")], first.StateHash!) });
        Assert.Contains("START AT dt\"2026-01-01T00:00:00\"", next.Dax);
    }

    [Fact]
    public void BlankDatesAndWhitespaceDoNotUseLooseEquality()
    {
        var result = Success(Kpi, new([
            new("datePart", Billing, Part: "hour", Value: J("0")),
            new("text", Type, "equals", Value: J("\"\"")),
            new("text", Type, "equals", Terms: ["A "]),
            new("text", Type, "startsWith", Terms: ["A* "])
        ]));
        Assert.Contains("NOT(ISBLANK('Invoices'[Billing Date])) && HOUR(", result.Dax);
        Assert.DoesNotContain("TREATAS(", result.Dax);
        Assert.Contains("EXACT(UPPER(", result.Dax);
        Assert.Contains("SEARCH(\"A~* \", 'Account'[Account Type], 1, 0) == 1", result.Dax);
    }

    [Fact]
    public void AddMissingItemsFiltersBothStagesWithoutWrapping()
    {
        var dax = Success(FileText("02-pbi-style.dax"), new([DateFilter])).Dax!;
        Assert.DoesNotContain("CALCULATETABLE(ADDMISSINGITEMS", dax);
        var calls = DaxSyntaxTree.ParseQuery(dax).Root.DescendantNodes().OfType<CallExpressionSyntax>()
            .Where(c => c.FunctionName is "ADDMISSINGITEMS" or "SUMMARIZECOLUMNS").ToArray();
        Assert.Equal(2, calls.Length);
        Assert.All(calls, call =>
        {
            Assert.Contains("KEEPFILTERS(__DS0FilterTable)", call.ToString());
            Assert.Contains("KEEPFILTERS(__ix_f1)", call.ToString());
        });
        var direct = Success("EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], ALL('Trend Date'))", new([DateFilter]));
        Assert.Contains("KEEPFILTERS(ALL('Trend Date')), KEEPFILTERS(TREATAS(", direct.Dax);
    }

    [Theory]
    [InlineData("02-pbi-style")]
    [InlineData("04-round-2")]
    [InlineData("03-round-1")]
    public void HighlightPreservesWindow(string name)
    {
        var result = Success(FileText(name + ".dax"), new(Highlights: Account.Filters, HighlightMode: "dualQuery"));
        Assert.Contains("WindowStart = [Trend start month]", result.HighlightDax);
        Assert.Contains("WindowEnd = [Trend end month]", result.HighlightDax);
        Assert.Contains("KEEPFILTERS(__ix_hl1)", result.HighlightDax);
    }

    [Fact]
    public void SiblingMeasureScopesAreOpaque()
    {
        const string defs = """
            DEFINE
            MEASURE 'Invoices'[M1] = VAR v = [Net sales EUR] RETURN v
            MEASURE 'Invoices'[M2] = VAR v = [Invoiced EUR] RETURN v
            """;
        var query = defs + "\nEVALUATE VAR v = [Net sales EUR] + 1 VAR w = COALESCE([Invoiced EUR], 0) RETURN ROW(\"V\", v, \"W\", w)";
        var analysis = QueryLinter.Check(query, null, Schema);
        Assert.Equal(2, analysis.Variables.Length);
        var result = Success(query, Account);
        Assert.Contains(defs[6..], result.Dax);
        Assert.Contains("VAR v = CALCULATE([Net sales EUR] + 1, KEEPFILTERS(", result.Dax);
        Assert.Contains("VAR w = CALCULATE(COALESCE([Invoiced EUR], 0), KEEPFILTERS(", result.Dax);
    }

    [Fact]
    public void NestedCalculateFindsGrainAndRank()
    {
        const string query = """
            EVALUATE VAR G = CALCULATETABLE(VALUES('Trend Date'[Year Month]))
            RETURN CALCULATETABLE(TOPN(10, ADDCOLUMNS(G, "Sales", [Net sales EUR]), [Invoiced EUR], DESC))
            """;
        var result = Success(query, Account);
        Assert.Contains("VAR G = CALCULATETABLE(VALUES('Trend Date'[Year Month]))", result.Dax);
        Assert.Contains("CALCULATE([Invoiced EUR], KEEPFILTERS(", result.Dax);
        Assert.Contains("VALUES('Trend Date'[Year Month]), KEEPFILTERS(", Success(query, new([DateFilter])).Dax);
        var sorted = Success(query, new(OrderBy: [new("Sales")]));
        Assert.Contains("[Sales], ASC)", sorted.Dax);
        Assert.Contains("CALCULATETABLE(Invoices, KEEPFILTERS(", Success("EVALUATE CALCULATETABLE(Invoices)", Account).Dax);
        Assert.Equal("Incompatible", QueryLinter.Check("EVALUATE CALCULATETABLE(UnknownTable)", null, Schema).Tier);
    }

    [Theory]
    [InlineData("CALENDARAUTO()", "Date")]
    [InlineData("CALENDAR(DATE(2025,1,1),DATE(2026,1,1))", "Date")]
    [InlineData("DATATABLE(\"N\", INTEGER, {{1}})", "N")]
    [InlineData("SUMMARIZE(Invoices, 'Invoices'[Billing Date], \"Total\", [Net sales EUR])", "Total")]
    public void GeneratedColumnsAreNotUnknown(string input, string alias)
    {
        var analysis = QueryLinter.Check($"EVALUATE SELECTCOLUMNS({input}, \"X\", [{alias}])", null, Schema);
        Assert.DoesNotContain(analysis.Diagnostics, d => d.Code == "DAXR1002_UNKNOWN_REFERENCE");
    }

    [Fact]
    public void SharedVariableRemainsEligibleWhenReachedAsOutput()
    {
        const string query = """
            EVALUATE
            VAR G = SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR])
            RETURN NATURALLEFTOUTERJOIN(SELECTCOLUMNS(G, "Month", 'Trend Date'[Year Month]), G)
            """;
        var result = Success(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery"));
        Assert.Contains("\"__hl_Sales\", IGNORE(CALCULATE(", result.Dax);
    }

    [Fact]
    public void UnrelatedJoinBranchCannotSupplyBackingColumn()
    {
        const string query = """
            EVALUATE NATURALLEFTOUTERJOIN(SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start]),
                ADDCOLUMNS(VALUES('Invoices'[Billing Date]), "Sales", [Net sales EUR]))
            """;
        var result = DaxRewriter.Rewrite(query, new(OrderBy: [new(Column: Month)]), Schema);
        Assert.Contains(result.Diagnostics, d => d.Code == "DAXR2030_SORT");
    }

    [Fact]
    public void DynamicMeasureRankingReceivesSameFiltersAsRows()
    {
        var request = Account with { OrderBy = [new("Sales", Direction: "desc")] };
        var output = Success(FileText("invoice-lines.dax"), request);
        Assert.Contains("CALCULATE([Invoice line sales EUR], KEEPFILTERS(__ix_f1)), DESC", output.Dax);
        Assert.Contains("CALCULATETABLE('Invoices', KEEPFILTERS(__ix_f1))", output.Dax);
    }

    [Fact]
    public void TopDependsOnOutputDespiteLexicalOrder()
    {
        var result = Success(FileText("02-pbi-style.dax"), new(OrderBy: [new("Sales", Direction: "desc")]));
        Assert.Contains("TOPN(1001, __DS0PrimaryShowAll, [Sales], DESC)", result.Dax);
        Assert.Contains("ORDER BY [Sales] DESC", result.Dax);
        const string upstream = "EVALUATE VAR T = TOPN(10, Invoices, 'Invoices'[Billing Date], ASC) RETURN SELECTCOLUMNS(T, \"Amount\", [Net sales EUR])";
        Assert.Contains("TOPN(10, Invoices, [Net sales EUR], ASC)", Success(upstream, new(OrderBy: [new("Amount")])).Dax);
        var invoice = FileText("invoice-lines.dax");
        Assert.False(QueryLinter.Check(invoice, null, Schema).Capabilities.TopNPaging);
        Assert.Contains("ORDER BY [Sales] DESC, [BillingDocument] ASC, [Line] ASC, [RowId] ASC",
            Success(invoice, new(OrderBy: [new("Sales", Direction: "desc")])).Dax);
    }

    [Fact]
    public void BackingColumnUsesCorrectRowContext()
    {
        const string after = "EVALUATE TOPN(5, SELECTCOLUMNS('Trend Date', \"Month\", 'Trend Date'[Year Month]), [Month], ASC)";
        var request = new InteractionRequest(OrderBy: [new("Month")]);
        Assert.Contains("\"__ix_sort0\", 'Trend Date'[Month Start]), [__ix_sort0], ASC)", Success(after, request).Dax);
        const string before = "EVALUATE SELECTCOLUMNS(TOPN(5, Invoices, 'Invoices'[Billing Date], ASC), \"Month\", RELATED('Trend Date'[Year Month]))";
        var sorted = Success(before, request);
        Assert.Contains("TOPN(5, Invoices, RELATED('Trend Date'[Month Start]), ASC)", sorted.Dax);
        Assert.Contains("\"__ix_sort0\", RELATED('Trend Date'[Month Start])", sorted.Dax);
        Assert.Null(DaxRewriter.Rewrite(before, request, Schema with { Relationships = [] }).Dax);
    }

    [Theory]
    [InlineData("DISTINCT('Invoices'[Billing Date])")]
    [InlineData("ADDCOLUMNS(VALUES('Invoices'[Billing Date]), \"Sales\", [Net sales EUR])")]
    [InlineData("CALCULATETABLE(Invoices)")]
    public void ActualLineageAndDateCursor(string expression)
    {
        var query = "EVALUATE " + expression;
        var request = new InteractionRequest(OrderBy: [new(Column: Billing)]);
        var first = Success(query, request);
        var cursor = new Cursor([J("\"2026-03-01\"")], first.StateHash!);
        Assert.Contains("START AT dt\"2026-03-01T00:00:00\"", Success(query, request with { StartAt = cursor }).Dax);
        Assert.Null(DaxRewriter.Rewrite(query, new(OrderBy: [new(Column: Month)]), Schema).Dax);
    }

    [Fact]
    public void AuthoredOrderAndDualState()
    {
        const string query = "EVALUATE SELECTCOLUMNS(Invoices, \"Day\", 'Invoices'[Billing Date]) ORDER BY [Day] ASC";
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "dualQuery");
        var first = Success(query, request);
        var page = request with { StartAt = new([J("\"2025-02-01\"")], first.StateHash!) };
        var next = Success(query, page);
        Assert.Contains("START AT dt\"2025-02-01T00:00:00\"", next.Dax);
        Assert.Contains("START AT dt\"2025-02-01T00:00:00\"", next.HighlightDax);
        var changed = Success(query, page with { Highlights = [DateFilter] });
        Assert.NotEqual(first.StateHash, changed.StateHash);
        Assert.DoesNotContain("START AT", changed.Dax);
        Assert.DoesNotContain("START AT", changed.HighlightDax);
    }

    [Fact]
    public void HighlightsCoverEveryMeasureWithoutChangingNonblankRows()
    {
        const string query = """
            EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], "A", [Net sales EUR],
                "B", [Net sales EUR] * 1.1, "C", CALCULATE([Invoiced EUR]))
            """;
        var request = new InteractionRequest(Highlights: Account.Filters, HighlightMode: "singleQuery");
        var result = Success(query, request);
        foreach (var label in new[] { "A", "B", "C" })
            Assert.Contains($"\"__hl_{label}\", IGNORE(CALCULATE(", result.Dax);
        Assert.Contains("CALCULATE([Net sales EUR] * 1.1, KEEPFILTERS(", result.Dax);
        Assert.Null(DaxRewriter.Rewrite(query, request).Dax);
    }

    [Fact]
    public void IsolatedRankingAndLiteralText()
    {
        var rank = new Predicate("topN", Count: 4, RankingFields: [Type], OrderBy: "'Invoices'[Net sales EUR]");
        Assert.Contains("CALCULATETABLE(TOPN(4, VALUES('Account'[Account Type]), CALCULATE('Invoices'[Net sales EUR]), DESC), REMOVEFILTERS())",
            Success(Kpi, new([rank])).Dax);
        Assert.Contains("CALCULATETABLE(CALCULATETABLE(TOPN(", Success(Kpi, new([rank with { IncomingFilters = [DateFilter] }])).Dax);
        Assert.Null(DaxRewriter.Rewrite(Kpi, new([rank with { OrderBy = "'Invoices'[Unknown]" }]), Schema).Dax);
        var text = new Predicate("text", Type, "contains", Value: J("\"~*?\""), CaseSensitive: true,
            GroupOnKeys: [], Columns: [], RankingFields: []);
        Assert.Contains("CONTAINSSTRINGEXACT('Account'[Account Type], \"~*?\")", Success(Kpi, new([text])).Dax);
        Assert.Contains("CONTAINSSTRING('Account'[Account Type], \"~~~*~?\")", Success(Kpi, new([text with { CaseSensitive = false }])).Dax);
        Assert.Contains("LEFT('Account'[Account Type], LEN(\"~*?\")) = \"~*?\"",
            Success(Kpi, new([text with { Operator = "startsWith", CaseSensitive = false }])).Dax);
    }

    [Fact]
    public void ModelMetadataAndManyToMany()
    {
        var schema = Schema with { Relationships = [Schema.Relationships.Single(r => r.ToTable == "Account") with { ToCardinality = "many" }] };
        Assert.Contains("KEEPFILTERS", Success("EVALUATE VALUES('Invoices'[Customer Key])", Account, schema).Dax);
        Assert.Null(DaxRewriter.Rewrite("EVALUATE VALUES('Account'[Key])", new([new("blank", Billing, "isBlank")]), schema).Dax);
        Assert.Throws<ArgumentException>(() => QueryLinter.Check(Kpi, null, Schema with { Tables = [] }));
        var info = ModelSchema.FromInfoViews(J("""[{"Name":"CG","CalculationGroupPrecedence":0}]"""), J("[]"), J("[]"), J("[]"));
        Assert.True(info.Tables[0].IsCalculationGroup);
    }

    [Theory]
    [InlineData("null")]
    [InlineData("{\"kind\":\"set\",\"values\":[]}")]
    public void EmptyDirectParametersHonorPolicy(string json)
    {
        var direct = new Dictionary<string, System.Text.Json.JsonElement> { ["Types"] = J(json) };
        var config = new QueryConfig(new() { ["Types"] = new("filterValues", Type, J("[\"A\"]"), "useDefault") });
        Assert.Contains("TREATAS({ \"A\" }", Success(Param, new(Parameters: direct, Config: config)).Dax);
        config.Parameters!["Types"] = new("filterValues", Type, OnEmpty: "elide");
        Assert.DoesNotContain("TREATAS", Success(Param, new(Parameters: direct, Config: config)).Dax);
    }

    [Fact]
    public void TypedParametersAndWrapperSafety()
    {
        const string query = "EVALUATE VAR Account = @A RETURN CALCULATETABLE(VALUES(Account[Account Type]), Account)";
        var config = new QueryConfig(new() { ["A"] = new("filterTable", Type) });
        var valued = Account with { Config = config };
        Assert.Contains("KEEPFILTERS(Account)", Success(query, valued).Dax);
        Assert.Contains("VALUES(Account[Account Type])", Success(query, new(Config: config)).Dax);
        const string wrapped = "EVALUATE CALCULATETABLE(Invoices, KEEPFILTERS(@A))";
        Assert.Contains("KEEPFILTERS(TREATAS(", Success(wrapped, valued).Dax);
        Assert.DoesNotContain("KEEPFILTERS", Success(wrapped, new(Config: config)).Dax);
        var direct = new InteractionRequest(Parameters: new() { ["A"] = J("""{"kind":"set","column":{"table":"Account","column":"Account Type"},"values":["A"],"mode":"replace"}""") }, Config: config);
        Assert.Null(DaxRewriter.Rewrite("EVALUATE CALCULATETABLE(Invoices, @A)", direct, Schema).Dax);
        var scalar = new QueryConfig(new() { ["D"] = new("scalar", Billing, J("\"2026-01-02\"")) });
        Assert.Contains("dt\"2026-01-02T00:00:00\"", Success("EVALUATE ROW(\"Day\", @D)", new(Config: scalar)).Dax);
        foreach (var kind in new[] { "scalar", "filterValues" })
            Assert.Equal("Incompatible", QueryLinter.Check("EVALUATE CALCULATETABLE(Invoices, @A)",
                new(new() { ["A"] = new(kind, Type) }), Schema).Tier);
    }

    [Fact]
    public async Task BoundedRegistryAndConcurrentRewrites()
    {
        var registry = new PreparedQueryRegistry(2);
        Assert.Throws<ArgumentNullException>(() => registry.PrepareQuery(null!));
        Assert.Throws<ArgumentNullException>(() => registry.RewritePrepared(1, null!));
        var old = registry.PrepareQuery(Kpi).Handle;
        var current = registry.PrepareQuery(Kpi, null, Schema).Handle;
        registry.PrepareQuery(Kpi);
        Assert.Equal("refused", registry.RewritePrepared(old, Account).Status);
        Assert.Equal("refused", registry.RewritePrepared(current, Account with { Config = new() }).Status);
        var expected = Success(Kpi, Account).Dax;
        await Task.WhenAll(Enumerable.Range(0, 32).Select(i => Task.Run(() =>
            Assert.Equal(i % 2 == 0 ? expected : Kpi, registry.RewritePrepared(current, i % 2 == 0 ? Account : new()).Dax))));
    }

    [Fact]
    public void RankingScopeRetainsCandidateRestrictions()
    {
        var key = new Field("Account", "Key");
        var rank = new Predicate("topN", Count: 1, RankingFields: [key], OrderBy: "[Net sales EUR]",
            IncomingFilters: [new("set", key, Values: [J("2"), J("1")])]);
        var one = Success(Kpi, new([rank]));
        Assert.Contains("CALCULATETABLE(CALCULATETABLE(TOPN(1, VALUES('Account'[Key]), CALCULATE([Net sales EUR]), DESC), KEEPFILTERS(TREATAS({ 1, 2 }, 'Account'[Key]))), REMOVEFILTERS())", one.Dax);
        var many = Success(Kpi, new([rank with { RankingFields = [key, Type] }]));
        Assert.Contains("TOPN(1, SUMMARIZE('Account', 'Account'[Key], 'Account'[Account Type])", many.Dax);
    }

    [Fact]
    public void AuthoredCursorDoesNotInvalidateItsReplacement()
    {
        const string query = "EVALUATE VALUES('Account'[Key]) ORDER BY 'Account'[Key] START AT 1";
        var first = Success(query, new());
        Assert.Equal(query, first.Dax);
        var second = Success(query, new(StartAt: new([J("2")], first.StateHash!)));
        Assert.Equal(first.StateHash, second.StateHash);
        Assert.Equal(query.Replace("START AT 1", "START AT 2"), second.Dax!.Trim().ReplaceLineEndings(" "));
        Assert.DoesNotContain(second.Diagnostics, d => d.Code == "DAXR3030_STALE_CURSOR");
    }

    [Theory]
    [InlineData("ROLLUPADDISSUBTOTAL('Account'[Account Type], \"Total\")")]
    [InlineData("ROLLUPGROUP('Account'[Account Type])")]
    [InlineData("ROLLUP('Account'[Account Type])")]
    [InlineData("ROLLUPISSUBTOTAL('Account'[Account Type], \"Total\")")]
    public void GroupingModifiersAreNeverFilterTables(string group)
    {
        var r = Success($"EVALUATE SUMMARIZECOLUMNS({group}, ALL('Account'))", Account);
        Assert.Contains($"SUMMARIZECOLUMNS({group}, KEEPFILTERS(ALL('Account')), KEEPFILTERS(", r.Dax);
    }

    [Theory]
    [InlineData("KEEPFILTERS(@P)", "KEEPFILTERS(TREATAS(")]
    [InlineData("NONVISUAL(@P)", "NONVISUAL(KEEPFILTERS(TREATAS(")]
    [InlineData("F", "KEEPFILTERS(F)")]
    public void BoundFilterClusters(string slot, string expected)
    {
        var query = "EVALUATE " + (slot == "F" ? "VAR F = @P RETURN " : "") +
            $"SUMMARIZECOLUMNS('Account'[Account Type], ALL('Account'), {slot})";
        var config = new QueryConfig(new() { ["P"] = new("filterTable", Type, Columns: []) });
        var r = Success(query, Account with { Config = config });
        Assert.Contains("KEEPFILTERS(ALL('Account')), " + expected, r.Dax);
        Assert.Equal(0, r.AppliedStrategy.InjectedSites);
    }

    [Theory]
    [InlineData("DISTINCTCOUNT('Invoices'[Customer Key])")]
    [InlineData("COUNT('Invoices'[Customer Key])")]
    [InlineData("COUNTAX(Invoices, 'Invoices'[Customer Key])")]
    [InlineData("CONCATENATEX(Invoices, 'Invoices'[Customer Key])")]
    [InlineData("[Net sales EUR]")]
    public void PrecomputedScalarDisablesPartialPairing(string aggregation)
    {
        string query = $"EVALUATE VAR v = {aggregation} VAR w = v * 2 RETURN ROW(\"A\", w, \"B\", [Invoiced EUR])";
        var analysis = QueryLinter.Check(query, null, Schema);
        Assert.All(analysis.Variables, v => Assert.Equal("evaluation", v.Classification));
        Assert.False(analysis.Capabilities.SingleQueryHighlight);
        var r = Success(query, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", r.AppliedStrategy.HighlightMode);
        Assert.Contains($"VAR v = CALCULATE({aggregation}, KEEPFILTERS(", r.HighlightDax);
        Assert.Null(DaxRewriter.Rewrite(query, new(Highlights: Account.Filters, HighlightMode: "singleQuery"), Schema).Dax);
    }

    [Fact]
    public void PrecomputedTableAndScalarKpiReceiveHighlightAtDefinition()
    {
        const string table = """EVALUATE VAR t = CALCULATETABLE(Invoices) RETURN ROW("N", COUNTROWS(t))""";
        var r = Success(table, new(Highlights: Account.Filters));
        Assert.Equal("dualQuery", r.AppliedStrategy.HighlightMode);
        Assert.Contains("VAR t = CALCULATETABLE(Invoices, KEEPFILTERS(__ix_hl1))", r.HighlightDax);
        Assert.Contains("VAR t = CALCULATETABLE(Invoices, KEEPFILTERS(", Success(table, Account).Dax);
        const string scalar = """EVALUATE VAR v = [Net sales EUR] RETURN ROW("Sales", v)""";
        Assert.Contains("VAR v = CALCULATE([Net sales EUR], KEEPFILTERS(__ix_hl1))",
            Success(scalar, new(Highlights: Account.Filters, HighlightMode: "highlightOnly")).Dax);
    }

    [Theory]
    [InlineData("EVALUATE SELECTCOLUMNS(ADDCOLUMNS(TOPN(5, Invoices, 'Invoices'[Billing Date], ASC), \"Computed\", [Net sales EUR]), \"X\", [Computed])")]
    [InlineData("EVALUATE VAR T = TOPN(5, Invoices, 'Invoices'[Billing Date], ASC) VAR Later = 2 RETURN SELECTCOLUMNS(T, \"X\", Later)")]
    public void RankSourceMustExistAtTop(string query)
    {
        var r = DaxRewriter.Rewrite(query, new(OrderBy: [new("X")]), Schema);
        Assert.Null(r.Dax);
        Assert.Contains(r.Diagnostics, d => d.Code == "DAXR2030_SORT");
    }

    [Fact]
    public void OutputAliasesWinOverSameNamedMeasures()
    {
        const string query = """
            EVALUATE TOPN(5, SELECTCOLUMNS(Invoices, "X", 'Invoices'[Billing Date], "Net sales EUR", [Invoiced EUR]),
            [X], ASC, [Net sales EUR], DESC) ORDER BY [X] ASC, [Net sales EUR] DESC
            """;
        Assert.DoesNotContain("CALCULATE([Net sales EUR]", Success(query, Account).Dax);
        Assert.Contains("[X], DESC, [Net sales EUR], DESC)",
            Success(query, Account with { OrderBy = [new("X", Direction: "desc")] }).Dax);
    }

    [Fact]
    public void SharedBackingColumnAndAddMissingConsistency()
    {
        const string grouped = "SUMMARIZECOLUMNS('Trend Date'[Year Month])";
        var request = new InteractionRequest(OrderBy: [new(Column: Month), new(Column: Month)]);
        Assert.Equal("EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], 'Trend Date'[Year Month])\nORDER BY 'Trend Date'[Month Start] ASC",
            Success("EVALUATE " + grouped, request).Dax);
        var missing = $"EVALUATE ADDMISSINGITEMS('Trend Date'[Year Month], {grouped}, 'Trend Date'[Year Month])";
        var r = DaxRewriter.Rewrite(missing, request, Schema);
        Assert.Contains(r.Diagnostics, d => d.Code == "DAXR2030_SORT");
        var inner = """EVALUATE ADDMISSINGITEMS('Trend Date'[Year Month], SUMMARIZECOLUMNS('Trend Date'[Year Month], "X", SUM('Invoices'[Net Invoice Value])), 'Trend Date'[Year Month])""";
        Assert.Equal(1, Success(inner, Account).AppliedStrategy.InjectedSites);
    }

    [Fact]
    public void InnerShadowDoesNotConsumeOuterFilter()
    {
        const string query = """
            EVALUATE VAR F = @P RETURN CALCULATETABLE(ROW("X", VAR F = 2 RETURN F + 1), F)
            """;
        var config = new QueryConfig(new() { ["P"] = new("filterTable", Type) });
        var cleared = Success(query, new(Config: config));
        Assert.Contains("VAR F = 2 RETURN F + 1", cleared.Dax);
        Assert.DoesNotContain(", F)", cleared.Dax);
        Assert.Contains("VAR F = 2 RETURN F + 1), KEEPFILTERS(F)", Success(query, Account with { Config = config }).Dax);
    }

    [Theory]
    [InlineData("@A")]
    [InlineData("VAR v = 1 RETURN @A")]
    [InlineData("ROW(\"N\", COUNTROWS(@A))")]
    [InlineData("TOPN(1, @A, [Net sales EUR], ASC)")]
    [InlineData("FILTER(@A, TRUE())")]
    [InlineData("SUMMARIZE(@A, 'Invoices'[Billing Date])")]
    [InlineData("UNION(Invoices, @A)")]
    [InlineData("VALUES(@A)")]
    [InlineData("ADDMISSINGITEMS('Trend Date'[Month Start], @A)")]
    public void ScalarBindingCannotSupplyTable(string expression)
    {
        var config = new QueryConfig(new() { ["A"] = new("scalar", Default: J("1")) });
        var r = DaxRewriter.Rewrite("EVALUATE " + expression, new(Config: config), Schema);
        Assert.Null(r.Dax);
        Assert.Contains(r.Diagnostics, d => d.Code == "DAXR2021_BINDING");
    }

    [Fact]
    public void ReverseOneToOnePathCanSupplyBackingKey()
    {
        var schema = Schema with { Relationships = [new("Trend Date", "Month Start", "Invoices", "Billing Date", "one", "one")] };
        const string query = """EVALUATE SELECTCOLUMNS(Invoices, "Month", RELATED('Trend Date'[Year Month]))""";
        Assert.Contains("RELATED('Trend Date'[Month Start])", Success(query, new(OrderBy: [new("Month")]), schema).Dax);
        foreach (var target in new[] { "Customers", "Regions", "Product Type", "Budget Rate", "Invoice Document Type" })
            Assert.Contains(Schema.Relationships, r => r.ToTable == target && r.IsActive);
    }

    [Fact]
    public void CliExitCodes()
    {
        var fixtures = Path.Combine(AppContext.BaseDirectory, "Fixtures");
        int Run(params string[] args)
        {
            var start = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false,
                WorkingDirectory = fixtures,
                RedirectStandardOutput = true,
                RedirectStandardError = true
            };
            start.ArgumentList.Add(Path.Combine(AppContext.BaseDirectory, "dax-interact.dll"));
            foreach (var arg in args) start.ArgumentList.Add(arg);
            using var process = Process.Start(start)!;
            string stdout = process.StandardOutput.ReadToEnd();
            string stderr = process.StandardError.ReadToEnd();
            process.WaitForExit();
            Assert.True(stdout.Length + stderr.Length > 0);
            return process.ExitCode;
        }
        Assert.Equal(0, Run("check", ".", "--schema", "schema.json"));
        Assert.Equal(1, Run("check", ".", "--schema", "schema.json", "--strict"));
        Assert.Equal(2, Run("check", ".", "--config", "empty-config.json"));
        Assert.Equal(0, Run("check", "invoice-lines.dax", "--config", "empty-config.json"));
        Assert.Equal(1, Run("rewrite", "04-round-2.dax", "--request", "sort.json"));
        Assert.Equal(2, Run("bench", "invoice-lines.dax", "--request", "sort.json", "--iterations", "0"));
    }
}
