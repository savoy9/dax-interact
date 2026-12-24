# Changelog

## Compatibility before 1.0

Patch releases never break compatibility. Minor releases may introduce breaking changes only with a changelog entry explaining the change and how to migrate. This covers the public TypeScript SDK and types, CLI commands, flags, output and exit codes, and diagnostics. A diagnostic code is never reused or given a new meaning, even after retirement.

## 0.1.0 (unreleased)

- With `dax-core` v0.3.0, `check` reports `DAXR1000_PARSE` and rewrites are refused for invalid `DEFINE` targets. Use `'Table'[Name]` for `MEASURE` and `COLUMN`, a bare or single-quoted name for `TABLE`, and a bare or dotted name for `FUNCTION`.
- When `EVALUATE` references a duplicate `DEFINE VAR` name, analysis no longer infers output columns from an arbitrary declaration. Give each variable a unique name to restore column inference.
- Initial `dax-interact` npm package: ESM SDK, TypeScript declarations and the `schema import`, `check`, `rewrite` and `bench` Node CLI commands backed by the bundled WASM engine. No native binaries or Rust installation required.
- Both CLIs discover `dax-interact.config.json` for `check`. Run `check` without a path to check a whole configured project. The npm package includes the JSON Schema and `resolveProject` in `dax-interact/build`.
- Native and Node CLIs now link diagnostics to `explain CODE [--json]`. Unknown model references can suggest a unique close spelling. `DAXR3040_RAYFIN_FILTER_MARKER` reports leftover Rayfin filter comments as information, including under `--strict`.
