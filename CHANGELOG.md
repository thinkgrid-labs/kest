# Changelog

The version of Kest and the version of its policy are separate. The policy changes only when Kest reports something else.
`kest --version` prints both.

## Unreleased

Policy 0.13 (in development), compiler tsrs 7.1.2 (TypeScript 7.1.2). Update the fingerprint for `--expect-policy`.

- **`--require-coverage` can fail where it passed before.** COV001 now also names scripts that nothing checks and that a checked
  source starts by a fixed path: `require("./x")`, `createRequire(import.meta.url)("./x")` and
  `new Worker(new URL("./x.js", import.meta.url))`. Without that option it is a warning. Add the files to `include`, with `allowJs`
  for JavaScript, or accept them for a time in `strict-exceptions.json`.
  [What is still not seen](https://github.com/thinkgrid-labs/kest/blob/main/docs/rules.md#known-gaps).
- COV001 no longer names a file that another project of the same run checks, nor what such a project compiles from a checked
  source into its `outDir`.
- Finds more: `async [Symbol.dispose]()` where a synchronous one is expected, an assignment of a promise as a condition, and
  `Set<any>` returned where an intersection of function types is expected.
- No longer reports correct code: `(promise.catch)(handler)`, `promise["finally"]` by a constant name, an async callback for a
  function with several overloads, skipped elements in `const [, second] = row`, `import.defer(...)`, and `any` for a rest
  parameter of tuples of `unknown`.
- **SEC001 follows a handler that a function of the project wraps**, as in `app.get("/", handled(async (request, response) => ...))`,
  also from another file that is loaded with `import`. It can find more in a project that uses such a wrapper. What the wrapper
  checks or replaces counts.
- SEC002 no longer reports `nodemailer` options that get `jsonTransport` or `streamTransport` from a constant or an assignment
  right before, or a mail transport of your own, if the file only sends mail with it.
- Still reports type assertions in JSDoc in JavaScript files, which the newer compiler leaves out.
- JavaScript with a JSDoc `@callback` without `@returns` gets a verdict. Before, one such comment ended the check of the whole project
  with an internal error and exit 3.
- Some findings of ANY003 change, without a statement that is no longer reported:
  - `class A extends value.Base` with `value` of type `any` has a second finding, for `.Base`.
  - `(value.a).b` has one finding, for `.a`, as `value.a.b` always had.
  - The place of a finding no longer includes the brackets in `(f as any)()` and the name in `{ icon: Icon = Default }`.
- With a baseline, run `kest baseline --shrink` for entries that are no longer needed. What counts as new has to be fixed, or
  delete the baseline and write a new one.

## 0.1.0

The first public version. Policy 0.12, compiler tsrs 7.1.0 (TypeScript 7.1.2), JSON report version 3.

- `kest check` and `kest build`: strict TypeScript with rules that code, comments and settings cannot turn off. Nothing is
  written unless everything passes.
- Rules for `any`, null safety, type assertions, suppressed errors, control flow and promises. PRM003 and PRM004 find
  promises whose failure is lost although every type is correct. SEC001 and SEC002 find
  two security problems: input from outside that reaches a shell, and TLS connections that accept any certificate.
- `kest init` writes a first `tsconfig.json`.
- Baselines and exceptions with an owner, a reason and an end date.
- JSON reports for tools and coding agents, and `kest explain` for every rule.
- Programs for Linux, macOS and Windows on x64 and ARM64, as npm packages and archives.

Kest is a strict verification tool with a small, bounded analysis of behavior and security. It is not a comprehensive
vulnerability scanner, and a pass does not prove that a program is correct or secure. Read the
[known gaps](https://github.com/thinkgrid-labs/kest/blob/main/docs/rules.md#known-gaps) before you rely on it. The compiler inside is young; Kest gives no
verdict where it fails.

[Install](https://github.com/thinkgrid-labs/kest/blob/main/docs/installation.md) · [Existing projects](https://github.com/thinkgrid-labs/kest/blob/main/docs/adopting.md) · [CI](https://github.com/thinkgrid-labs/kest/blob/main/docs/ci.md) ·
[Coding agents](https://github.com/thinkgrid-labs/kest/blob/main/docs/agents.md)

## Before 0.1.0

Only for those who built Kest from source. None of these versions was published. After an update, `--expect-policy` needs the new
fingerprint.

- Policy 0.12: a file no longer hides a problem from SEC001 and SEC002 by assigning to a function of a library. Before,
  `cp.exec = cp.exec`, a wrapper that writes a log, or a stub only for tests was enough. Now the replacement counts only if the
  real function certainly cannot run any more. SEC002 no longer reports `nodemailer` with `jsonTransport` or
  `streamTransport`, which never connect, or a `pg` client whose `connect` is replaced. The other rules did not change. Update the fingerprint for
  `--expect-policy`. [What to do](docs/adopting.md#from-policy-010-to-012).
- Policy 0.11: SEC001 and SEC002 know a library that JavaScript loads with `require`, as in
  `const { exec } = require("child_process")`. Before, they said nothing about such files. In TypeScript, they now also know modules
  of Node.js taken out with `let` or `var`. They no longer report a function that the same file replaced, with `Object.assign` or before
  it was taken out of the library, a `var` that is declared twice, or an installed package with the name of a module, such as `child_process/`.
  The other rules did not change. Update the fingerprint for `--expect-policy`. [What to do](docs/adopting.md#from-policy-010-to-012).
- Fixed: a call such as `spawn(command, { shell })`, with the option in its short form, stopped the whole check with an internal
  error (exit code 3) since policy 0.10.
- Security: `kest build` and `kest baseline` no longer write through symbolic links, nor through junctions on Windows. A project
  could bring links, such as `dist`, `dist/a.js.strict-new` or `.kest/lock`, with which building it changed files outside of
  it. `kest check` was not affected. If `.kest` or a directory of the output is a link, `build` now ends with exit code 3.
- Security: `kest build` and `kest baseline` no longer delete or replace files that they did not make. A file whose name ended in
  `.strict-new` or `.strict-old` was lost if it was next to the output, the record or the baseline, and also behind a linked
  directory that `build` had refused. Temporary files now have a new name in each run. If the last step of a build fails, the
  earlier output is put back. The policy is the same.
- Security: a file name or a name in the code with a line break in it can no longer add a line to the report as text, such as
  one that says `passed`. Further lines of a message now begin with `|`. The JSON report was not affected and is the same.
- Fixed: a pipe or a terminal in the place of `strict-exceptions.json` or `strict-baseline.json` made Kest wait for ever. It is now
  exit code 3.
- A report that is cut at 50,000 findings now keeps every violation of the security rules before any other. Before, those in
  the last files by name could be missing. Exit code 3 and the limit are the same, and so is the policy.
- Policy 0.10: SEC001 no longer takes every check for a good one. It works out whether a text with a command gets through, such
  as with `/[a-z]+/`, a check of the length or the first word, a list of bad characters without the new line, an `async` check
  without `await`, or an answer without `return`. If so, it reports the
  command and names the text. SEC001 also no longer reports input that is checked between the line that builds the command and
  the one that runs it, or in a comment of the command line behind a check for new lines. The other rules did not change. Update the fingerprint for `--expect-policy`.
- Exit code 3 comes before 1. If a check did not finish, there is no verdict, also when other checks found violations.
  That includes errors in the syntax or the settings, which keep later checks from running. The report still lists what was
  found, also when the compiler crashes on another project, and names each check that did not finish. The policy is the same:
  where every check finishes, nothing changes.
- JSON report version 3: the new field `incomplete`, violations also when `status` is `error`, the project status
  `incomplete`, and the three values of `role` for the security rules. [What a reader has to change](docs/ci.md#reports).
- An approved type test is no longer called unused (EXC003) by a run that did not get to it.
- Policy 0.9: two security rules. SEC001 reports input from an MCP tool, a Node.js HTTP request, an Express handler or a
  NestJS route that becomes part of a shell command. SEC002 reports TLS connections that do not check the certificate. The
  other rules report the same as before, and their fingerprints are the same. Update the fingerprint for `--expect-policy`.
- Policy 0.8: PRM001 no longer reports a method that is passed as a handler without its object, as in `.catch(log.add)`.
  The report was wrong where the method checks `this` first, or was bound or replaced elsewhere. PRM001 also leaves out a
  handler that may never get to its `throw`, or that is never called. Update the fingerprint for `--expect-policy`, and remove
  baseline entries and exceptions that are no longer used.
- Policy 0.7: JavaScript behind a hand-written declaration is COV001 wherever it is, also in a hidden directory. PRM001
  finds handlers that always fail and promises passed to a function that ignores them. PRM002 looks at each side of a
  condition. PRM003 follows a promise under a second name and in lists that a function fills.
