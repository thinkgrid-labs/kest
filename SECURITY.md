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

`kest check` writes nothing into the project. `kest build` writes where `outDir` and `declarationDir` say, as `tsc` does,
and that can be outside of the project. Look at these settings, or use a container, before you build a project that you do
not trust.

## How releases are made

- GitHub builds them from a tag on `main`, without a build cache, twice, and compares the results.
- Every file has a checksum and an [attestation](docs/installation.md#without-nodejs) that names the workflow and commit.
- The npm packages have no installation scripts and no dependencies except the programs of the same version.
- Dependencies are pinned in `Cargo.lock` and checked for known vulnerabilities, licenses and origin in CI. Actions are
  pinned by commit.
