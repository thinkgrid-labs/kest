# Installing Kest

The first public version is 0.1.0. [Releases](https://github.com/thinkgrid-labs/kest/releases) lists all of them.

## From source

Install [rustup](https://rustup.rs/), CMake and a C compiler. The Rust version is pinned in the repository. The first
build takes some minutes.

```bash
git clone https://github.com/thinkgrid-labs/kest.git && cd kest
cargo install --locked --path crates/cli
kest --version
```

In your project, write `kest check` where the guides say `npx @kest-sh/cli check`.

## With a package manager

```bash
npm install -D @kest-sh/cli
pnpm add -D @kest-sh/cli
yarn add -D @kest-sh/cli
bun add -d @kest-sh/cli
```

Then add a script to `package.json`. Every package manager starts it with `run check`, such as `npm run check`:

```json
{ "scripts": { "check": "kest check" } }
```

That is all. TypeScript, a linter and Rust are not needed. Install Kest in the project rather than globally: the lockfile
then gives everyone, and CI, the same version and the same rules.

- Without a script: `npx @kest-sh/cli check`, `pnpm exec kest check`, `yarn kest check` or `bun run kest check`. `npx` takes the
  version that is installed in the project, and downloads the newest one only if there is none.
- For all projects of a machine: `npm install --global @kest-sh/cli`.
- In a repository with several packages, install it once at the root, and name the package: `kest check -p packages/app`.
- The command needs Node.js 18 or later, or Bun, to start. The program itself does not use it.

### The name on npm

The package is `@kest-sh/cli`, and the command that it installs is `kest`. **The npm package named `kest`, without the scope, belongs to
somebody else.** Where `@kest-sh/cli` is not installed, such as in a fresh checkout or in the wrong directory, `npx kest` and
`bunx kest` download and run that package instead, and in CI without asking. A script in `package.json` and
`npx @kest-sh/cli` cannot do that.

### What is installed

`@kest-sh/cli` is a small script. The program is in a package for your platform, such as `@kest-sh/linux-x64`, of exactly
the same version. Your package manager selects it as an optional dependency. Nothing is downloaded or run during
installation, so `--ignore-scripts` works. `--omit=optional` and `--no-optional` leave the program out.

## Without Node.js

Each [release](https://github.com/thinkgrid-labs/kest/releases) has an archive with the program for each platform. It is one
file and needs nothing else.

```bash
version=0.1.0 platform=linux-x64
base=https://github.com/thinkgrid-labs/kest/releases/download/v$version
curl -fsSLO "$base/kest-v$version-$platform.tar.gz" && curl -fsSLO "$base/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS    # macOS: shasum -a 256 --check --ignore-missing SHA256SUMS
tar -xzf "kest-v$version-$platform.tar.gz"
"kest-v$version-$platform/kest" --version
```

A checksum from the same place shows that the download is complete, not who made it. For that, ask GitHub which workflow
built the file:

```bash
gh attestation verify "kest-v$version-$platform.tar.gz" --repo thinkgrid-labs/kest
```

The programs are not signed with an Apple or Microsoft certificate. If you download an archive with a browser, macOS or
Windows can refuse to start it. Installing with a package manager or `curl` avoids that.

## Supported systems

Every release is installed and run on these before it is published. Others may work, but are not tested.

| System | x64 | ARM64 | Tested on |
|---|---|---|---|
| Linux | yes | yes | Ubuntu 20.04, 22.04 and 24.04, Debian 11, Rocky Linux 8, Amazon Linux 2, Alpine 3.18, all with a current kernel |
| macOS | yes | yes | 15 and 26 |
| Windows | yes | yes | Server 2022 and 2025 on x64, Windows 11 on ARM64 |

The Linux programs are static. They need no particular C library, so there are no separate packages for Alpine.

## Removing

`npm uninstall @kest-sh/cli` removes the script and the program. In each project that was built, also delete `.kest/`, which git
ignores. Kest keeps nothing else on the machine.

## Updating

```bash
npm install -D @kest-sh/cli@latest
```

From source, run `git pull` and `cargo install` again.

A new version can report more than the old one. The [changelog](../CHANGELOG.md) says when the policy changed. While you
use a baseline, see [adopting](adopting.md#2-record-what-is-there). If CI uses `--expect-policy`, update the fingerprint in
the same change. `kest --version` prints it.
