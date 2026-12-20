using Semanticus.Dax.Syntax;
using Call = Semanticus.Dax.Syntax.CallExpressionSyntax;

namespace DaxInteract.Core;

public static partial class QueryAnalyzer
{
    /// <summary>Propose bindings for review without changing configuration or preparing a query.</summary>
    public static BindingSuggestions SuggestBindings(string dax, QueryConfig? config = null, ModelSchema? schema = null)
    {
        var plan = new Plan(dax, config, schema);
        var diagnostics = plan.Analysis.Diagnostics.Where(d => d.Code is
            "DAXR1000_PARSE" or "DAXR1001_QUERY" or "DAXR1002_UNKNOWN_REFERENCE" or
            "DAXR2021_BINDING" or "DAXR2022_UNUSED_PARAMETER" or "DAXR3001_SCHEMA_UNAVAILABLE").ToList();
        if (diagnostics.Any(d => d.Code is "DAXR1000_PARSE" or "DAXR1001_QUERY"))
            return new([], diagnostics.ToArray());

        List<BindingSuggestion> suggestions = [];
        var root = (QueryCompilationUnitSyntax)plan.Tree.Root;

        Field? ResolveColumn(Field field)
        {
            var matches = schema?.Columns.Where(c => Names.Equal(c.Table, field.Table) && Names.Equal(c.Name, field.Column))
                .Take(2).ToArray();
            if (matches is { Length: not 1 } || plan.Model.IsMeasure(field.Column, field.Table) ||
                ShadowsColumn(root, field))
                return null;
            return matches is [var column]
                ? new(column.Table, column.Name, ModelSchema.KnownDataType(column.DataType))
                : field;
        }

        // Include unsupported definition uses so a second, valid use cannot confirm the same name.
        var groups = root.DescendantNodes().OfType<PrefixUnaryExpressionSyntax>()
            .Where(p => p.OperatorToken.Text == "@").GroupBy(p => p.Operand.ToString(), Names.Comparer);
        foreach (var group in groups)
        {
            void Report(string message, bool conflict = false)
            {
                foreach (var use in group)
                    diagnostics.Add(plan.Report(conflict ? "DAXR2023_BINDING_CONFLICT" : "DAXR2024_BINDING_UNRESOLVED",
                        $"@{group.Key}: {message}", conflict ? "Reconcile the binding or use separate parameters." :
                        "Check the column and supply an explicit binding.", use.Span));
            }

            bool configured = plan.Bindings.TryGetValue(group.Key, out var authored);
            var uses = group.Select(Candidate).ToArray();
            var first = uses.FirstOrDefault(u => u is not null);
            if (first?.Column is { } candidate)
            {
                bool conflictingUse = uses.Any(u => u is not null && (u.Kind != first.Kind || !candidate.Matches(u.Column!)));
                bool conflictingBinding = authored is not null && (authored.Kind != first.Kind ||
                    authored.Fields.Length > 0 && (authored.Fields is not [Field target] || !candidate.Matches(target)));
                if (conflictingUse || conflictingBinding)
                {
                    Report("Uses or configured binding disagree on kind or column.", conflict: true);
                    continue;
                }
            }
            if (configured)
            {
                if (schema is not null && authored is { Kind: "filterValues" } or { Kind: "scalar", Fields.Length: 1 })
                {
                    foreach (var source in authored.Fields)
                        if (source?.DataType is { } hint && ResolveColumn(source) is { DataType: { } type } resolved &&
                            LiteralFamily(hint) != LiteralFamily(type))
                            Report($"Configured type disagrees with {resolved.Dax}.", conflict: true);
                }
                continue;
            }
            if (first?.Column is not { } column)
            {
                Report("Expected a direct single-column TREATAS constructor or a comparison with a qualified column.");
                continue;
            }
            if (uses.Contains(null))
            {
                Report("Another use has an unsupported position or ambiguous lineage.", conflict: true);
                continue;
            }
            if (ResolveColumn(column) is not { } field)
            {
                Report($"{column.Dax} does not resolve to a unique model column.");
                continue;
            }
            string reason = first.Kind == "filterValues" ? "Direct single-column TREATAS constructor." :
                "Direct scalar comparison with a qualified column.";
            reason += field.DataType is not null ? " Model column and type confirmed." :
                schema is null ? " No schema supplied." : " Column type is missing or unknown.";
            suggestions.Add(new(group.Key, first with { Column = field },
                field.DataType is null ? "syntaxOnly" : "schemaConfirmed",
                group.Select(p => plan.Location(p.Span)).ToArray(), reason));
        }
        return new(suggestions.ToArray(), diagnostics.ToArray());
    }

    private static string? LiteralFamily(string type) => ModelSchema.KnownDataType(type)?.ToLowerInvariant() switch
    {
        "int64" or "double" or "decimal" or "currency" or "number" => "number",
        "date" or "datetime" or "date/time" => "datetime",
        var other => other
    };

    private static Binding? Candidate(PrefixUnaryExpressionSyntax parameter)
    {
        if (parameter.Operand is not IdentifierNameSyntax || Plan.InDefinition(parameter)) return null;
        Binding binding;
        if (parameter.Parent is ArgumentSyntax { Parent.Parent: Call call } && call.Function() == "TREATAS" &&
            call.ArgumentList.Arguments.Count == 2 && call.Args() is [var value, QualifiedNameSyntax column] &&
            value.Span == parameter.Span)
            binding = new("filterValues", new(column.QualifierName, column.ObjectName));
        else if (parameter.Parent is BinaryExpressionSyntax comparison &&
            comparison.OperatorToken.Text is "=" or "==" or "<>" or "<" or "<=" or ">" or ">=" &&
            (comparison.Left.Span == parameter.Span ? comparison.Right : comparison.Left) is QualifiedNameSyntax other)
            binding = new("scalar", new(other.QualifierName, other.ObjectName));
        else return null;
        return Writer.Compatible(parameter, binding, binding.Fields) ? binding : null;
    }

    private static bool ShadowsColumn(QueryCompilationUnitSyntax root, Field field) =>
        root.DefineSection?.Definitions.Any(d => d switch
        {
            TableDefinitionSyntax { Name: QuotedNameSyntax t } => Names.Equal(t.ValueText, field.Table),
            TableDefinitionSyntax { Name: IdentifierNameSyntax t } => Names.Equal(t.ValueText, field.Table),
            ColumnDefinitionSyntax { Name: QualifiedNameSyntax q } => field.Matches(new(q.QualifierName, q.ObjectName)),
            MeasureDefinitionSyntax { Name: QualifiedNameSyntax q } => field.Matches(new(q.QualifierName, q.ObjectName)),
            _ => false
        }) == true;
}
