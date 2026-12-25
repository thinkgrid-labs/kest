# Kest

**Generate freely. Compile strictly.**

A TypeScript checker and compiler with mandatory rules that code, configuration and comments cannot switch off. It is
written in Rust, runs without Node.js, and uses no AI model.

> This is a development version. Nothing is published yet. CI tests it on Linux, macOS and Windows.

## Why

Coding agents write more and more TypeScript. When a build fails, the easy way out is `any`, `as T`, `!` or
`// @ts-ignore`. Each makes the error disappear without fixing it. Lint rules catch these, but a comment or a config
change turns the rule off again.

Here, those are build failures. No comment or setting disables them, and no output is written until the code passes.

## Example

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

`--format json` gives agents and CI the same information as structured data.

## Use

Building needs only [rustup](https://rustup.rs); it installs the pinned Rust version. The first build takes several
minutes.

```bash
git clone https://github.com/thinkgrid-labs/kest.git
cd kest
cargo install --locked --path crates/cli     # installs `kest`

cd your-project
kest check     # verify
kest build     # verify, then compile
```

Run it in a directory with a `tsconfig.json`, or name one with `-p`. Projects it references are checked as well.
`explain ANY001` describes a rule. `--help` lists all options.

| Exit code | Meaning |
|---|---|
| 0 | Every mandatory check ran and passed. With `--migration`, recorded violations can remain |
| 1 | The project has violations |
| 2 | The command line or project path is wrong |
| 3 | No verdict: the toolchain could not finish. Never treat this as a pass |

## What it enforces

- No explicit, implicit or leaked `any`
- `null` and `undefined` handled; no `value!`
- No type assertion the compiler cannot verify
- No `@ts-ignore`, `@ts-expect-error` or `@ts-nocheck`; the errors they hide are reported too
- No unhandled or misused promises
- No unreachable code, accidental fallthrough or missing return
- Every other error TypeScript reports under `strict`

Your `tsconfig.json` still controls everything else. Settings that would weaken these rules are overridden with a
warning. The [rules](docs/rules.md) page has the full list and the known gaps.

## Existing projects

Most will fail at first. `kest baseline` records what is there, so that only new violations fail. The few
violations worth keeping go into a reviewed file, each with a reason, an owner and an end date. See
[Adopting on existing code](docs/adopting.md).

## In CI

The tool cannot stop someone from removing it from the workflow. [Enforcing it in CI](docs/ci.md) shows which repository
settings are needed, above all when coding agents can open pull requests.

## How it works

The compiler is [tsrs](https://github.com/oxc-project/tsrs), a Rust port of TypeScript 7. It parses, checks and compiles.
A separate policy layer decides whether the result is good enough, and only its approval allows writing output. Each
project runs in its own process with a time and memory limit. If anything goes wrong there, the answer is "no verdict",
never a pass.

More in [Architecture](docs/architecture.md).

## Limitations

- **It does not make TypeScript sound or memory-safe.** Type guards and declaration files are still trusted.
- **It depends on a young compiler.** We compare it with Microsoft's `tsc` and list every known difference, but tsrs is
  less than three months old.
- **Linux and Windows are untested.**
- Every run checks everything again; there is no incremental mode.
- No Yarn Plug'n'Play, watch mode, editor integration or automatic fixes.

## Development

```bash
cargo test --workspace                          # includes the projects in fixtures/
UPDATE_EXPECTED=1 cargo test --workspace        # after an intended change; review the difference
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
```

The comparison with other tools needs Node.js 22 and downloads public projects:

```bash
cargo build --release
npm ci --ignore-scripts --prefix validation
node validation/fetch.mjs hono typescript tsgolint
node validation/parity.mjs                      # must end with "no unexplained difference"
node validation/workspaces.mjs                  # npm, pnpm and Yarn workspaces
node validation/licenses.mjs                    # after changing a dependency
```

`validation/real-world.mjs` measures time, memory and findings on larger projects.

## License

[Apache-2.0](LICENSE). It contains tsrs and other libraries; see [NOTICE](NOTICE) and
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
