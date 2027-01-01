# Kest

**Generate freely. Compile strictly.**

Kest is a strict TypeScript toolchain in one native program. It type-checks, applies rules that code, comments and
settings cannot turn off, and compiles only what passed. It needs no separate TypeScript, linter or Rust.

```bash
npm install -D @kest-sh/cli
```

```json
{ "scripts": { "check": "kest check", "build": "kest build" } }
```

Run `npm run check`, or without a script `npx @kest-sh/cli check`. Keep the scope: the npm package named `kest` is another project. A
new project without a `tsconfig.json` can start with `npx @kest-sh/cli init`.

| Exit code | Meaning |
|---|---|
| 0 | Passed |
| 1 | Every check finished, and there are violations |
| 2 | Wrong options, or no project configuration |
| 3 | No verdict: a check did not finish, whether or not violations were found. Never a pass |

`kest explain ANY001` explains a rule. `kest check --format json` prints a report for tools and coding agents.

The program comes in a package for your platform, such as `@kest-sh/linux-x64`, that your package manager selects.
Nothing is downloaded or run during installation, so `--ignore-scripts` works. `--omit=optional` does not.

Kest does not prove that a program is correct or secure. It replaces neither bundlers and frameworks nor the TypeScript
that your editor uses.

- [Guide and documentation](https://github.com/thinkgrid-labs/kest#readme)
- [Rules and known gaps](https://github.com/thinkgrid-labs/kest/blob/main/docs/rules.md)
- [Frameworks](https://github.com/thinkgrid-labs/kest/blob/main/docs/frameworks.md)
- [Security](https://github.com/thinkgrid-labs/kest/blob/main/SECURITY.md)

Apache-2.0
