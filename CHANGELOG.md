# Changelog

The version of Kest and the version of its policy are separate. The policy changes only when Kest reports something else.
`kest --version` prints both.

## 0.1.0

The first public release. Policy 0.6, compiler tsrs 7.1.0 (TypeScript 7.1.2).

- `kest check` and `kest build`: strict TypeScript with rules that code, comments and settings cannot turn off. Nothing is
  written unless everything passes.
- Rules for `any`, null safety, type assertions, suppressed errors, control flow and promises. PRM003 and PRM004 find
  promises whose failure is lost although every type is correct.
- `kest init` writes a first `tsconfig.json`.
- Baselines and exceptions with an owner, a reason and an end date.
- JSON reports for tools and coding agents, and `kest explain` for every rule.
- Programs for Linux, macOS and Windows on x64 and ARM64, as npm packages and archives.
