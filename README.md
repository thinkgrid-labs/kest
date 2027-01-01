<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/kest-banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/kest-banner-light.svg">
    <img alt="Kest — Generate freely. Compile strictly. The strict software toolchain." src="assets/brand/kest-banner-light.svg" width="100%">
  </picture>
</p>

# Kest — The strict TypeScript toolchain

**Generate freely. Compile strictly.**

Kest is a Rust-powered software toolchain for **strict TypeScript checking, policy enforcement, and verified builds**. It is designed for developers, teams, and AI coding agents that want correctness checks to be build requirements, not optional suggestions.

Kest works with ordinary TypeScript and existing `tsconfig.json` projects. It is not a new language, a new type system, or an AI model. The ambition is a correctness-first software toolchain; TypeScript is the first supported language.

```bash
kest check
kest build
```

One native program with the compiler inside. It needs no separate TypeScript, linter, or Rust.

> **Early version.** 0.1.0 is the first public version, [published](https://github.com/thinkgrid-labs/kest/releases/tag/v0.1.0) on npm and as archives on 31 December 2026. Kest is young, and so is the compiler inside it. Read the [known gaps](docs/rules.md#known-gaps) before you rely on it.

[Quick start](#quick-start) · [Why Kest?](#why-kest) · [What it enforces](#what-kest-enforces) · [Frameworks](docs/frameworks.md) · [Adoption](docs/adopting.md) · [CI integration](docs/ci.md) · [Architecture](docs/architecture.md)

## Why Kest?

AI coding agents can generate substantial amounts of code in seconds. But when a compiler complains, the fastest edit is sometimes the wrong one: adding `any`, asserting a type that is not known, ignoring a diagnostic, or weakening a compiler setting. These shortcuts also affect human-written code.

TypeScript provides a powerful type system and strict compiler options. Linters provide valuable additional rules. Both remain useful. The gap is that a contributor can sometimes relax those settings or suppress those diagnostics in the same change that introduces a problem.

Kest makes a different trade-off: **code must meet an explicit compile-time policy before Kest writes new build output.** Mandatory rules cannot simply be disabled in source comments or compiler configuration. Legitimate exceptions and incremental migration have separate, reviewable mechanisms.

### The goal

Detect JavaScript and TypeScript that is demonstrably dangerous, beyond ordinary type correctness, and keep it out of the build. Generated and human-written software pass the same deterministic quality gate. Developers and AI agents should get actionable feedback that explains what failed, why it failed, and how to fix it rather than how to silence it.

Today Kest enforces type strictness and correct use of promises, including some promises that fail before anything handles them. It also stops two security problems that it can prove from the source: input from outside that reaches a shell, and connections that accept any certificate. Kest is a strict verification tool with a small, bounded analysis of behavior and security. It is not a comprehensive vulnerability scanner; see [Security rules](docs/rules.md#security) and [Vision and roadmap](docs/roadmap.md).

Kest's engineering principles are **Knowledge, Enforcement, Strictness, and Trust**:

- Understand the code using semantic analysis, not text matching alone.
- Enforce mandatory checks rather than relying only on advice.
- Fail closed if verification cannot finish.
- Produce stable, inspectable evidence of what was checked.

## What Kest enforces

| Capability | What Kest does |
| --- | --- |
| Strict TypeScript checking | Locks essential compiler settings and reports attempts to weaken them. |
| Type discipline | Reports explicit, implicit, and leaked `any`, unverified assertions, and non-null shortcuts. |
| Diagnostic integrity | Reports prohibited suppression directives and the errors they would hide. Approved type tests use a separate controlled mechanism. |
| Async correctness | Flags unhandled or misused promises: discarded ones, ones whose handler always fails, ones in a variable that can fail before they have a handler, and ones that leave a `try` before they finish. |
| Security | Reports input from an MCP tool or an HTTP request that becomes part of a shell command, and TLS connections that do not check the certificate of the server. Two narrow rules, not a security audit. |
| Source coverage | Names source that nothing checks, such as JavaScript behind a hand-written declaration. An error with `--require-coverage`. |
| Control flow | Detects unreachable code, accidental switch fallthrough, and missing returns. |
| Verified compilation | Checks each referenced project before writing new build output; incomplete verification never counts as success. |
| Deterministic reports | Provides stable diagnostic codes, locations, explanations, remediation, and a versioned JSON report for tooling and CI. |

See the [full rule reference and known gaps](docs/rules.md). Kest preserves normal type inference and allows project settings that do not weaken its mandatory checks.

## See it in action

### Correct types, lost failure

Every type here is right, and `tsc --strict` accepts it:

```typescript
export async function dashboard() {
  const orders = loadOrders();
  const user = await loadUser();
  return { user, orders: await orders };
}
```

If `loadOrders` fails while `loadUser` is still running, nothing handles the failure yet, and Node.js ends the process. Kest follows the promise through the function:

```text
$ kest check
error[PRM003]: the promise from `loadOrders` in `orders` can be rejected before it has a handler, because the function waits for something else first
 --> src/index.ts:7:9
  |
7 |   const orders = loadOrders();
  |         ^^^^^^
  = src/index.ts:8:16: waits here, before the promise has a handler
  = why: If the promise is rejected before anything handles it, Node.js ends the process, even if it is awaited later inside a `try`. A browser reports an unhandled rejection.
  = help: Wait for both together, as in `await Promise.all([a(), b()])`, or start this one only where it is awaited. [...]

failed: 1 error(s), 0 warning(s); nothing was written
```

On 17 public projects, this rule and its companion PRM004 reported 64 places. Each was reviewed: 14 are defects in production code, one has little effect, and 49 are in tests, where a failure would be blamed on the wrong test. No false alarm is known. [How it decides, and what it misses](docs/rules.md#promises-in-variables).

### Input that a shell runs

An MCP tool that pings a host. The types are right, and `host` can be `x; cat ~/.npmrc`:

```typescript
server.tool("ping", { host: z.string() }, async ({ host }) => {
  const { stdout } = await execAsync(`ping -c 1 ${host}`);
  return { content: [{ type: "text", text: stdout }] };
});
```

```text
$ kest check
error[SEC001]: input `host` of the MCP tool `ping` becomes part of a shell command that `exec` runs
  --> src/index.ts:10:38
   |
10 |   const { stdout } = await execAsync(`ping -c 1 ${host}`);
   |                                      ^^^^^^^^^^^^^^^^^^^
   = src/index.ts:9:1: the input comes from here
   = why: Input from outside the program becomes part of a command line that a shell reads. Characters such as `;`, `|` or `$(...)` in it start other commands, with the rights of this program.
   = help: Start the program without a shell: `execFile` or `spawn` with a list of arguments, and without the `shell` option. [...]

failed: 1 error(s), 0 warning(s); nothing was written
```

Kest follows the value from the tool to the shell, also through variables and up to two functions. It checks that `execAsync` really is the `exec` of Node.js, and that `server` really is an MCP server, instead of trusting names or types. If the code tests `host` first, Kest works out whether a text with a command gets through: `/[a-z]+/` does not help, `/^[a-z]+$/` does. It says nothing where it cannot tell. [What it follows, and what it misses](docs/rules.md#security).

### No way around the types

A declaration that bypasses type checking is reported as a build error:

```typescript
export let a: any = 1;
```

```text
$ kest build
error[ANY001]: explicit `any` is not allowed
 --> src/index.ts:1:15
  |
1 | export let a: any = 1;
  |               ^^^
  = why: `any` turns type checking off for the value and for everything computed from it.
  = help: Write the real type. If it is not known, use `unknown` and narrow it; [...]

failed: 1 error(s), 0 warning(s); nothing was written
```

Use a real type or let TypeScript infer the type:

```typescript
export const a = 1;
```

Kest can explain a rule independently with `kest explain ANY001`. With `--format json`, the same diagnostic information is available to AI agents, CI systems, and other developer tools.

## Quick start

### Install

For Linux, macOS, and Windows on x64 and ARM64:

```bash
npm install -D @kest-sh/cli
```

Then add scripts to `package.json`, and run `npm run check`:

```json
{ "scripts": { "check": "kest check", "build": "kest build" } }
```

Without a script, use `npx @kest-sh/cli check`. Do not leave out the scope: [the npm package named `kest` is not this project](docs/installation.md#the-name-on-npm).

Or from source, with [rustup](https://rustup.rs/), CMake, and a C compiler:

```bash
git clone https://github.com/thinkgrid-labs/kest.git && cd kest
cargo install --locked --path crates/cli
```

The [installation guide](docs/installation.md) has the details, also for archives without Node.js.

### Check and build

```bash
kest init     # only for a new project without a tsconfig.json
kest check
kest build
```

If a framework builds your application, put Kest in front of it: `"build": "kest check && vite build"`. [Using Kest with frameworks](docs/frameworks.md) says what works with React, Next.js, NestJS, Express, and Bun, and where they still need TypeScript.

Run Kest where your `tsconfig.json` lives, or choose one with `-p`. Project references are followed automatically.

| Command | Purpose |
| --- | --- |
| `kest check` | Verify the project without emitting build output. |
| `kest build` | Verify the project, then compile if policy permits. |
| `kest init` | Write a first `tsconfig.json`. An existing one is never changed. |
| `kest check --format json` | Produce a structured verification report. |
| `kest explain ANY001` | Explain a diagnostic and its remediation. |
| `kest baseline` | Establish a controlled migration baseline; see the adoption guide for required options. |
| `kest --help` | See supported commands and options. |
| `kest --version` | Show the tool, compiler, and policy versions. |

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Verification passed under the selected policy; with `--migration`, recorded violations can remain. |
| `1` | Every check finished, and there are policy or compiler violations. |
| `2` | Invalid CLI options or project path. |
| `3` | No verdict: a check did not finish. This comes before violations: the report lists those that were found, and there can be more. Never treat this as a pass. |

For strict automation, inspect the [JSON report schema](schema/report.schema.json) as well as the exit code. A migration result is not a strict pass.

## Adopt Kest on an existing project

Existing applications do not need to fix every violation on day one. Kest provides a baseline for existing violations and narrowly scoped exceptions with a reason, owner, and expiry date.

```bash
kest baseline --owner "platform team" --reason "Gradual adoption" --expires 2027-03-31
kest check --migration
```

The date above is an example; set an appropriate future expiry for your project. The baseline prevents new violations while the team pays down existing ones. Expired or unused entries are rejected. An explicit migration result is not the same as a strict pass.

Some library functions handle the failure of their own promises, such as React Query's `invalidateQueries`. An owner can approve them by package, version, function, and options. Calls that Kest cannot follow are still reported.

Read [Adopting Kest on existing code](docs/adopting.md) for the baseline lifecycle, reviewed exceptions, approved promise functions, and type-test support. It has notes for React, Express, and NestJS. If something is unclear, start with [Troubleshooting](docs/troubleshooting.md).

Kest is tried on public projects at pinned commits, among them Next.js, React with Vite, Express, and NestJS applications, libraries, and npm, pnpm, and Yarn repositories. None of them passes as it is; each can start with a baseline once its own TypeScript 7 errors are fixed. To repeat this, see [Development and validation](#development-and-validation).

## Enforce Kest in CI

Kest is especially useful when human developers and AI coding agents share the same repository. The required CI check should use a trusted binary and policy configuration that the contributor cannot change unilaterally.

```bash
kest check --require-coverage
```

For a production enforcement setup, use protected workflow and policy files, pin the Kest binary, and use `--trusted` with approved exceptions plus `--expect-policy` to identify the expected policy. See the [complete CI integration guide](docs/ci.md), which also explains what a result is worth without branch protection.

Coding agents can run the same command and read the same JSON report. [Using Kest with coding agents](docs/agents.md) has instructions to give them, and says which attempts to get around the rules Kest catches and which it does not.

**Trust boundary:** Kest cannot stop someone who controls the binary, CI workflow, or approval mechanism from bypassing verification. A hash identifies evidence; it does not make an untrusted process trustworthy.

**Projects you do not trust:** `kest check` runs no code of the project and writes nothing into it. `kest build` runs none either, but it writes where the project's settings say, and that can be outside of the project. [Check, but do not build, a project you do not trust](SECURITY.md#projects-that-you-do-not-trust), or use a container.

## How Kest works

Kest pairs the Rust-based [tsrs](https://github.com/oxc-project/tsrs) TypeScript compiler engine with an independent policy layer. The compiler reports type and semantic findings; the policy evaluates mandatory rules, coverage, exceptions, and the verdict. Only the policy's approval permits writing new compiled output.

```text
TypeScript source + project configuration
                    |
                    v
          Parse and type-check
                    |
                    v
     Mandatory policy + coverage checks
              /                 \
       not verified           verified
              |                  |
       diagnostics          compile and write
       no new output         verified output
```

Each referenced project is verified in a worker process with time and memory limits. Reports include tool, compiler and policy identifiers; Kest returns no verdict on a compiler failure or incomplete check, also when violations were found. The compiler backend is separated from the policy so they can evolve independently.

For build integrity, output-state records, and compiler parity, see [Architecture](docs/architecture.md).

## Current scope and limitations

Kest is a developing toolchain, not a proof of program correctness.

- TypeScript is the supported language today. Further languages or compiler backends are a longer-term direction, not a supported feature.
- Kest does not make TypeScript sound or memory-safe, and it cannot prove business logic correctness. Type guards and installed declaration files remain trust boundaries.
- The security rules find two kinds of problems, and only where the source shows the whole way. No report does not mean that code is safe. In CommonJS, for example, Kest does not follow input into a helper file that starts a shell. Use a security scanner such as [CodeQL](https://codeql.github.com/) as well, and keep reviewing.
- The compiler backend is young. Kest compares diagnostics with Microsoft's `tsc` and type-aware findings with tsgolint, and documents [known differences](docs/rules.md#known-gaps).
- A failed build does not make output from an earlier successful build current; use Kest's output state and build only from verified inputs.
- Kest replaces neither bundlers and frameworks nor the TypeScript that your editor uses. `next build` and `nest build` still need the `typescript` package.
- Each run checks the project in full; incremental builds, watch mode, Yarn Plug'n'Play, editor integration, formatting, bundling, and automatic fixes are not currently supported.

## Documentation

- [Installation](docs/installation.md) — package managers, archives, supported systems, and verification.
- [Frameworks](docs/frameworks.md) — what Kest checks and builds, and what it leaves to the framework.
- [Rules and diagnostics](docs/rules.md) — mandatory checks, locked settings, and known gaps.
- [Adopting Kest](docs/adopting.md) — baselines, reviewed exceptions, type tests, and common fixes.
- [CI integration](docs/ci.md) — trusted policy, required checks, and enforcement boundaries.
- [Using Kest with coding agents](docs/agents.md) — instructions, the JSON report, and what is not caught.
- [Troubleshooting](docs/troubleshooting.md) — TypeScript 7 errors, exception codes, and runs without a verdict.
- [Architecture](docs/architecture.md) — compiler backend, policy engine, process limits, and build integrity.
- [Vision and roadmap](docs/roadmap.md) — where Kest is going, and what is not built yet.
- [Changelog](CHANGELOG.md), [Security](SECURITY.md), [Contributing](CONTRIBUTING.md), and [Releasing](docs/releasing.md).
- [Report schema](schema/report.schema.json) — machine-readable verification reports.

## Development and validation

```bash
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all -- --check
cargo deny check
```

For intentional fixture changes, run `UPDATE_EXPECTED=1 cargo test --workspace` and review the diff. The [CI workflow](.github/workflows/ci.yml) checks formatting, dependency security, cross-platform tests, compiler parity, and reproducible builds.

Parity validation requires Node.js 22 and downloads public test projects:

```bash
cargo build --release --locked
npm ci --ignore-scripts --prefix validation
node validation/fetch.mjs hono typescript tsgolint
node validation/parity.mjs fixtures hono typescript rule-cases
node validation/workspaces.mjs
node validation/licenses.mjs
```

`validation/real-world.mjs` measures time, memory, and findings on real projects. `validation/corpora.json` lists them with their commits, and `node validation/fetch.mjs <name>` downloads one. `validation/parity.mjs` also takes the names of single projects.

## License

Kest is licensed under [Apache-2.0](LICENSE). It includes tsrs and other libraries; see [NOTICE](NOTICE) and [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).

Maintained by [ThinkGrid Labs](https://github.com/thinkgrid-labs).
