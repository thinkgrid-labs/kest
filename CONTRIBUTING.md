# Contributing

Thank you for helping. For anything larger than a fix, please open an issue first.

## Reports that help most

- **Correct code that is reported**, or **broken code that is not**: a small example, the output of `kest --version`, and
  what happens when the code runs. Look into the [known gaps](docs/rules.md#known-gaps) first.
- **No verdict** (exit code 3) with a message about the compiler.

Problems that let code get around the check belong in a [private report](SECURITY.md).

## Working on it

Needs [rustup](https://rustup.rs/), CMake and a C compiler. Node.js 22 is needed for the comparisons.

```bash
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all -- --check
```

[Architecture](docs/architecture.md) explains the parts. [Development and validation](README.md#development-and-validation)
has the comparisons with `tsc` and tsgolint.

## Rules

- A rule is mandatory for everyone, so a new one needs [evidence](docs/roadmap.md#what-a-new-rule-has-to-show). Please ask
  before you write one.
- There are no options that turn a rule off, and no exceptions for a framework.
- A change of behavior needs a fixture or a test that fails without it. Regenerate fixtures with
  `UPDATE_EXPECTED=1 cargo test --workspace` and read the difference.
- If a run in which every check finishes reports something else than before, raise the policy version.
- If the JSON report can hold a value that its schema did not allow before, raise `SCHEMA_VERSION`, change the schema, and
  say in [the CI guide](docs/ci.md#reports) what a reader has to do.
- `unsafe` is not allowed. New dependencies need a reason.

Contributions are licensed under [Apache-2.0](LICENSE).
