# Releasing dax-interact to npm

The maintainer owns the public, unscoped `dax-interact` package on a personal npm account with 2FA. The [release workflow](../.github/workflows/release.yml) builds a tarball, never publishes directly, and does not release native binaries or Rust crates.

## Prepare a release

1. Update the [changelog](../CHANGELOG.md) under the compatibility policy. Use one stable `X.Y.Z` version for the Cargo workspace, all three crates and `packages/dax-interact/package.json`. Refresh `Cargo.lock` and `packages/dax-interact/package-lock.json` when bumping versions. Keep dependency URLs public; private mirrors belong only in user settings.
2. Follow the [source build instructions](../README.md#build-from-source-powershell). In `packages/dax-interact`, run `npm run pack:smoke -- vX.Y.Z` after the build. This checks the tag against npm, its lockfile and the workspace crates, checks the exact file list, then installs offline in a temporary app and runs `schema import`, `check`, `rewrite` and `bench`. It rejects local source paths and compares the installed notices with the locked WASM dependencies and Rust toolchain. The tested file is `dax-interact.tgz`.
3. After human review, merge and wait for CI to pass. On the reviewed `main` commit, create and push only the matching tag, e.g. `git tag v0.1.0` then `git push origin v0.1.0`. Restrict release tag creation to maintainers. Check the **npm release** run's commit and build log. It uses `npm ci`, locked Cargo builds and the matching locked wasm-bindgen CLI, then uploads the tested `.tgz` directly (not a ZIP) and logs its SHA-256.

The build and pack check use a temporary offline build script to ask Cargo for the effective WASM flags and compiler, including `build.rustc` from Cargo configuration. The build appends path remaps, generates `dist/THIRD-PARTY-NOTICES.txt` from the normal WASM dependency graph and the selected compiler's license files, and includes the standard library's `dist/COPYRIGHT-library.html`. Use the same Rust toolchain to build and pack. Review dependency license and attribution changes with lockfile updates; an unrecognized license requires explicit handling before release.

## First release only: v0.1.0

The staging job is skipped. Download `dax-interact.tgz` from the successful run on another machine with access to the public npm registry. Compare its SHA-256 with the build log (`Get-FileHash .\dax-interact.tgz` or `sha256sum dax-interact.tgz`), review `tar -tzf dax-interact.tgz`, and confirm the account with `npm whoami`. From the download directory, publish that file with 2FA:

```sh
npm publish ./dax-interact.tgz --access public
```

This manual bootstrap has **no provenance**. It creates the package so the maintainer can configure its trusted publisher. Do not add an npm token to GitHub.

## One-time setup before the next release

On npmjs.com, open **dax-interact → Settings → Trusted Publisher**. Add **GitHub Actions** with user `savoy9`, repository `dax-interact`, workflow filename `release.yml` (no path), and no environment. Allow **only** `npm stage publish`: leave direct `npm publish` and dist-tag management disabled. Under **Publishing access**, require 2FA and disallow tokens.

Set this up when ready for the next release: npm expires an unvalidated trusted publisher after two days. Complete the first trusted release within that window or delete and recreate the expired configuration. Keep the repository and package public for provenance.

## Subsequent tags

The staging job runs on a fresh GitHub-hosted runner with OIDC (`id-token: write`), downloads the tested tarball without checking out or rebuilding source, and runs `npm stage publish ./dax-interact.tgz --access public --provenance`. The version is **not live**. Staging requires Node 22.14+ and npm 11.15+; use those minimums for local staging commands too.

1. On npmjs.com open **Staged Packages**, or use `npm stage list dax-interact` and `npm stage view <stage-id>`. Check the package, version, `latest` dist-tag, publisher and provenance against the expected workflow and commit. Download the staged file (`npm stage download <stage-id>`) and compare its SHA-256 with the build log.
2. Approve with 2FA in the UI or with `npm stage approve <stage-id>`. If anything differs, reject instead. A pending stage reserves that version; inspect it before retrying a failed run. Never fall back to a direct CI publish.
3. After publication, verify the version and provenance on npmjs.com. In a clean app with Node and no Rust, run `npm install dax-interact` and `npx dax-interact check query.dax` with `EVALUATE ROW("Value", 1)` in `query.dax`. A missing-schema warning is expected without a model.

References: npm [staged publishing](https://docs.npmjs.com/staged-publishing/), [stage commands](https://docs.npmjs.com/cli/v11/commands/npm-stage/) and [trusted publishers](https://docs.npmjs.com/trusted-publishers/).
