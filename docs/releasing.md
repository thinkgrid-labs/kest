# Releasing

Only the owner releases. A tag starts [release.yml](../.github/workflows/release.yml), and the environment `release` waits
for approval before anything is signed or published.

1. In a pull request: set `version` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and give
   `CHANGELOG.md` a section `## <version>`. The policy version in `crates/core/src/policy.rs` is separate, and changes only
   when Kest enforces something else.
2. Merge it and wait until CI has passed on `main`.
3. `git tag v<version> <commit on main> && git push origin v<version>`
4. The workflow compares tag, version, changelog and CI, builds everything twice, installs and runs it on every platform,
   and waits. Approve it.
5. It signs the files with [attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations) and
   makes a **draft** release. Look at it, then publish it.
6. The npm packages follow with [trusted publishing](https://docs.npmjs.com/trusted-publishers): npm accepts the identity of
   the workflow, and there is no token to steal. The platform packages go first, because Yarn 1 installs nothing while one of
   them is missing.

A version on npm cannot be replaced. If one is wrong, `npm deprecate` it and release the next.

## The first version

Trusted publishing can only be set up for packages that exist, so the first version is published by hand, from the files
that the workflow made. npm's staged publishing does not help: for a new package it puts a public placeholder in the
registry.

```bash
gh release download v0.1.0 --repo thinkgrid-labs/kest --dir release && cd release    # drafts too, for the owner
shasum -a 256 --check SHA256SUMS
for file in *.tgz; do gh attestation verify "$file" --repo thinkgrid-labs/kest || break; done

npm login    # with two-factor authentication, as a member of kest-sh that may publish
for name in linux-x64 linux-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64 cli; do
  npm publish "./kest-sh-$name-0.1.0.tgz" --access public || break
done
npm logout
```

npm shows no provenance for this version, because it did not come from a workflow. The attestations on GitHub cover the same
files.

Then, for each of the seven packages, with npm 11.15 or later:

```bash
npm trust github @kest-sh/<name> --file release.yml --repo thinkgrid-labs/kest --env release --allow-publish
```

On npmjs.com, set each package to *Require two-factor authentication and disallow tokens*. In the repository, set the
Actions variable `NPM_TRUSTED_PUBLISHING` to `true`. npm drops a new trusted publisher that has not published within two
days, so do this shortly before the second release, not right after the first.

## Trying the packages

```bash
cargo build --release --locked && mkdir -p out/bin/darwin-arm64 && cp target/release/kest out/bin/darwin-arm64/
node packaging/pack.mjs out/bin out/dist --partial
node packaging/test.mjs out/dist --with npm,pnpm,yarn,bun
```

`packaging/test.mjs` serves the packages from a registry on your machine. Nothing is published.
