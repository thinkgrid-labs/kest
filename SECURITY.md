# Security

## Reporting a problem

Please report privately, with
[Report a vulnerability](https://github.com/thinkgrid-labs/kest/security/advisories/new) on GitHub, and not in a public
issue. Say which version (`kest --version`) and how to repeat it. Fixes go into the next release. Only the latest version is
supported.

## What counts

Kest reads code that it does not trust, so these are security problems:

- Code, comments or settings of a project that make Kest pass it although a rule is broken, and that are not in the
  [known gaps](docs/rules.md#known-gaps)
- An exception or baseline entry that gets past `--trusted`
- Code that runs because a project was checked or built. Kest never runs it
- Files written outside of the output directories, or written after a failed check
- A crash or a spent limit that ends with exit code 0
- Anything in a published package or program that did not come from this repository

A rule that misses a pattern, or reports correct code, is an ordinary [issue](https://github.com/thinkgrid-labs/kest/issues).

## What Kest does not do

A passing check does not mean that a program is correct or secure. Kest has two [security rules](docs/rules.md#security):
input from outside that reaches a shell (SEC001), and connections that accept any certificate (SEC002). They report what
the source proves and stay silent about everything else, so they do not replace a security scanner such as
[CodeQL](https://codeql.github.com/), a check of dependencies for known vulnerabilities, or a review. Kest cannot protect a check that the author of the code can remove or replace; see
[where the trust is](docs/ci.md#where-the-trust-is).

## Projects that you do not trust

| | Runs code of the project | Writes |
|---|---|---|
| `kest check` | No | Nothing in the project |
| `kest build` | No | `.kest/`, and wherever `outDir` and `declarationDir` say, as `tsc` does |
| `kest baseline`, `kest init` | No | One file beside the `tsconfig.json` |

**Checking** such a project is meant to be safe. **Building** it is something else: its settings can name any directory that
you may write to, also outside of the project, and it decides what is in the files. Kest does not write through links that the
project brings, but it does what the settings say. Look at `outDir` and `declarationDir` in every config, or build in a
container.

Settings and imports can also name files outside of the project. As `tsc` does, Kest reads those that you may read, and shows
lines of them in its report if they have errors. So do not publish a report on a project from a stranger without looking at it,
or use an account that has nothing to hide. Kest opens no network connection, and names of other computers, such as
`//server/share`, are refused.

Kest does not install the packages of the project. That is a step of its own, and it can run code: use
`npm ci --ignore-scripts`.

## How releases are made

- GitHub builds them from a tag on `main`, without a build cache, twice, and compares the results.
- Every file has a checksum and an [attestation](docs/installation.md#without-nodejs) that names the workflow and commit.
- The npm packages have no installation scripts and no dependencies except the programs of the same version.
- Dependencies are pinned in `Cargo.lock` and checked for known vulnerabilities, licenses and origin in CI. Actions are
  pinned by commit.
