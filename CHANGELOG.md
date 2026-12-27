# Changelog

The version of Kest and the version of its policy are separate. The policy changes only when Kest reports something else.
`kest --version` prints both.

## 0.1.0

Not released yet. This will be the first public release, after milestone M4. Policy 0.9, compiler tsrs 7.1.0 (TypeScript
7.1.2).

- Policy 0.9: two security rules. SEC001 reports input from an MCP tool, a Node.js HTTP request, an Express handler or a
  NestJS route that becomes part of a shell command. SEC002 reports TLS connections that do not check the certificate. The
  other rules report the same as before, and their fingerprints are the same. Update the fingerprint for `--expect-policy`.
  In the JSON report, `role` has three new values.
- Policy 0.8: PRM001 no longer reports a method that is passed as a handler without its object, as in `.catch(log.add)`.
  The report was wrong where the method checks `this` first, or was bound or replaced elsewhere. PRM001 also leaves out a
  handler that may never get to its `throw`, or that is never called. Update the fingerprint for `--expect-policy`, and remove
  baseline entries and exceptions that are no longer used.
- Policy 0.7: JavaScript behind a hand-written declaration is COV001 wherever it is, also in a hidden directory. PRM001
  finds handlers that always fail and promises passed to a function that ignores them. PRM002 looks at each side of a
  condition. PRM003 follows a promise under a second name and in lists that a function fills.

- `kest check` and `kest build`: strict TypeScript with rules that code, comments and settings cannot turn off. Nothing is
  written unless everything passes.
- Rules for `any`, null safety, type assertions, suppressed errors, control flow and promises. PRM003 and PRM004 find
  promises whose failure is lost although every type is correct. SEC001 and SEC002 find two security problems.
- `kest init` writes a first `tsconfig.json`.
- Baselines and exceptions with an owner, a reason and an end date.
- JSON reports for tools and coding agents, and `kest explain` for every rule.
- Programs for Linux, macOS and Windows on x64 and ARM64, as npm packages and archives.
