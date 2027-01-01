# Releasing

Only the owner releases. A tag starts [release.yml](../.github/workflows/release.yml), and the environment `release` waits
for approval twice: before anything is signed, and before anything is published on npm.

1. In a pull request: set `version` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and give
   `CHANGELOG.md` a section `## <version>`. The policy version in `crates/core/src/policy.rs` is separate, and changes only
   when Kest enforces something else. Between releases it ends in `-dev`; remove that now.
2. Merge it and wait until CI has passed on `main`.
3. For the first release with trusted publishing, [set it up](#trusted-publishing) now, not earlier.
4. `git tag v<version> <commit on main> && git push origin v<version>`
5. The workflow compares tag, version, changelog and CI, builds everything twice, installs and runs it on every platform,
   and waits. **Approve it.** It signs the files with
   [attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations), which stay in a public log
   for good, and makes a **draft** release.
6. It waits again. Look at the draft and its notes, then **approve**. From here on it cannot be undone.
7. The workflow does the rest, and stops at the first thing that is wrong:
   - It checks that every file has an attestation from this workflow, tag and commit.
   - It publishes the platform packages, waits until npm serves their files, and only then publishes `@kest-sh/cli`.
   - It installs the release from npm on all six platforms and tries it, also without a network.
   - It makes the draft public.

A version on npm cannot be replaced. If one is wrong, `npm deprecate` it and release the next.

## If a job fails

Read why, then use *Re-run failed jobs*, not *Re-run all jobs*. Never move the tag.

| Job | What it means |
|---|---|
| `npm`, "Gave up after" | npm was slow or not available. Run it again: it compares what is there, skips it, and goes on |
| `npm`, "OTHER contents" or "another file" | **Stop.** Somebody else published something under this name. Look at the members of `kest-sh`, and do not use this version |
| `npm`, "published before and removed" | The version cannot be used again. Release the next |
| `smoke test on …` | Users can install the version already. If it fails again, `npm deprecate` it and release the next. The draft stays a draft |
| `public` | npm is done. If the draft has other files, find out who changed it |

## Trusted publishing

npm accepts the identity of the workflow, so there is no token to steal, and it shows where each package was built.
[npm's guide](https://docs.npmjs.com/trusted-publishers) has the details. This is done once, by an owner of `kest-sh`:

1. Directly before pushing the tag, because npm drops a trusted publisher that has not published within two days. With npm
   11.15 or later:

   ```bash
   npm login
   for name in linux-x64 linux-arm64 darwin-x64 darwin-arm64 win32-x64 win32-arm64 cli; do
     npm trust github "@kest-sh/$name" --file release.yml --repo thinkgrid-labs/kest --env release --allow-publish || break
   done
   npm logout
   ```

2. In the repository, set the Actions variable `NPM_TRUSTED_PUBLISHING` to `true`. Without it, the workflow ends with the
   draft and publishes nothing.
3. After the release has succeeded, set each package on npmjs.com to *Require two-factor authentication and disallow tokens*.

Version 0.1.0 was published by hand, because npm can trust a workflow only for packages that exist. So npm shows no
provenance for it. The attestations on GitHub cover the same files. The version `0.0.0-stage` of each package is an empty
placeholder that npm made then.

## Trying the packages

```bash
cargo build --release --locked && mkdir -p out/bin/darwin-arm64 && cp target/release/kest out/bin/darwin-arm64/
node packaging/pack.mjs out/bin out/dist --partial
node packaging/test.mjs out/dist --with npm,pnpm,yarn,bun
node packaging/smoke.mjs out/dist --local
node packaging/publish.test.mjs
```

They use a registry on your machine. Nothing is published. Without `--local`, `smoke.mjs` installs from npm and compares it
with the directory.
