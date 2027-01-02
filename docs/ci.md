# Enforcing it in CI

The tool stops code that breaks the rules. It cannot stop someone from not running it, or from running a changed copy.
That has to come from your repository settings. This page explains both.

## Where the trust is

| Can be changed by whoever writes the code | Must be out of their reach |
|---|---|
| Source, `tsconfig.json`, comments | The binary, pinned by SHA-256 |
| `strict-exceptions.json`, `strict-baseline.json` in the branch | The approved copies of them, on a protected branch |
| Output on disk and its record | The CI workflow and the required check |
| Instructions to coding agents, such as `AGENTS.md` | Who may approve changes to all of these |

A local run by a coding agent is useful feedback, not evidence. Only the CI result counts.

**A fingerprint does not prevent tampering.** The report contains a hash of the policy. A changed program can print any
hash it likes. The hash catches mistakes, such as a wrong version, but only when the binary itself is trusted.

## A pull request check

```yaml
on: pull_request
permissions:
  contents: read
jobs:
  strict:
    runs-on: ubuntu-latest
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@<commit>
      # The approved exceptions, from a branch that only the policy owners can push to.
      - uses: actions/checkout@<commit>
        with:
          ref: strict-policy
          path: .trusted
      - run: npm ci --ignore-scripts
      # The program from the release, not the one in node_modules: the pull request can change that.
      - run: |
          curl -fsSL -o kest.tar.gz "https://github.com/thinkgrid-labs/kest/releases/download/v$VERSION/kest-v$VERSION-linux-x64.tar.gz"
          echo "$SHA256  kest.tar.gz" | sha256sum --check
          tar -xzf kest.tar.gz --strip-components 1
        working-directory: ${{ runner.temp }}
        env:
          VERSION: 0.1.0
          SHA256: <the line of this file in SHA256SUMS of the release>
      - run: |
          "$RUNNER_TEMP/kest" check --trusted .trusted --require-coverage --expect-policy <fingerprint>
```

`npm run check`, with `"check": "kest check"` in `package.json`, is shorter, and enough where nobody tries to get around the check. The
lockfile then decides which program runs, and a pull request can change the lockfile. Do not write `npx kest`: if the package is not
installed, that runs [a package of somebody else](installation.md#the-name-on-npm).

While a baseline is in use, add `--migration`. The check then accepts the approved baseline and nothing new.

- `--trusted` fails on every exception, approved function, type test or baseline entry that is not in the approved copy, or
  that allows more than the entry there. For a project in a subdirectory, name the same subdirectory:
  `-p packages/app --trusted .trusted/packages/app`.
- `--require-coverage` fails when a source file belongs to no checked project. This catches `exclude`, files renamed to
  JavaScript beside checked sources, JavaScript that is imported through a hand-written declaration, and scripts that are started
  by a fixed path with `require`, `createRequire` or `new Worker`. It is no proof that all code that runs was checked:
  [what it does not see](rules.md#known-gaps).
- `--expect-policy` fails on another policy version. `kest --version` prints the value.

The `strict-policy` branch holds only the approved `strict-exceptions.json` and `strict-baseline.json`, at the same paths
as in the project. To add an exception, an owner copies the entry from the pull request to that branch, and the check is
run again. Removing entries needs no approval.

## Repository settings

Without these, a pull request can simply delete the check. If your plan does not offer them, see
[Without branch protection](#without-branch-protection).

1. Protect the main branch: no direct pushes, and this check is required. Do not let administrators or bots skip it.
   Let only the policy owners push to `strict-policy`.
2. Require a review from code owners, and do not count the author's own approval. Agents must not be able to approve.
3. List the policy files in `CODEOWNERS`:

   ```text
   /.github/                  @your-org/platform
   **/strict-exceptions.json  @your-org/platform
   **/strict-baseline.json    @your-org/platform
   **/tsconfig*.json          @your-org/platform
   ```

4. A workflow started by `pull_request` runs as the pull request wrote it. Rule 3 makes that visible to a reviewer. If
   your plan has it, use a ruleset with a required workflow from another repository, which the pull request cannot change.
5. Build releases from the same checked commit, in CI, with `kest build`.

## Without branch protection

GitHub does not offer branch protection or rulesets for private repositories on its Free plan. Kest works the same there,
and nothing in it needs a paid plan. What a passing result proves is different:

| | Protected branches | No protection |
|---|---|---|
| Rules cannot be turned off by code, comments or settings | Yes | Yes |
| Every exception is listed, with owner, reason and end date | Yes | Yes |
| Exceptions are limited, expire, and fail when unused | Yes | Yes |
| The person named as owner approved the exception | With `--trusted` | Only if the approved copy is out of the author's reach |
| The check ran, and was not changed | Yes | **No.** Anyone who can push can remove it |

Without protection, a green check means "the code passed", not "nobody could have got around the check". Against honest
mistakes, also those of a coding agent, that is enough. Against someone who wants to get around it, it is not.

To get more without a paid plan:

- **Keep the approved copy where the author cannot write**, and run the check there yourself. A directory on your own
  machine that no agent can write to will do: `kest check --trusted ~/kest-approved/my-project`. A branch of the same
  repository will not, since everyone who can push can change it.
- **Give coding agents no push access to the main branch**, for example by letting them work in a clone without
  credentials and pushing yourself.
- **Look at changes** to `.github/` and `strict-exceptions.json` before merging. `CODEOWNERS` marks them, but does not
  block a merge.

In the JSON report, `policy.trusted` says whether exceptions were compared with an approved copy. It cannot say who could
write to that copy.

## Exit codes

| Code | Meaning | In CI |
|---|---|---|
| 0 | Passed. With `--migration` this can include baseline entries; read `strict` in the JSON report | Pass |
| 1 | Every check finished, and there are violations | Fail |
| 2 | Wrong options, or no project configuration | Fail |
| 3 | No verdict: a check did not finish. A crash, a limit, an unreadable file, a file that changed during the run, or errors that keep later checks from running | Fail. Never treat it as a pass |

**3 comes before 1.** If one check finds violations and another does not finish, the code is 3. The report still lists every
violation that was found, and `incomplete` names each check that did not finish, its project and the reason. An error in
the syntax or in the settings is the usual case: as in `tsc`, the later checks do not run until it is fixed, so nobody knows
what they would find. Nothing is written and no baseline is made without a verdict.

Never add `|| true` or `continue-on-error` to this step.

A later step that needs a strict pass, such as a release, has to read the report, because a baseline also exits with 0:

```bash
kest check --require-coverage --format json > kest.json && jq --exit-status '.strict' kest.json
```

## Limits

The defaults are 600 seconds for the command and 4096 MiB for each project. Change them with `--timeout` and `--memory`.
Memory is measured every 20 ms, so a sudden jump can go over the limit for a moment. Where that matters, run the job in
a container with a limit of its own.

## Reports

`--format json` prints a report described by [report.schema.json](../schema/report.schema.json). The same input gives the
same bytes. Treat file names and messages in it as data: they can contain text from the checked code.

Read `schemaVersion` first. It is raised when a field goes away or changes meaning, and when a field can have a value that
was not allowed before, because a reader that checks against the schema would refuse such a report. New fields do not raise
it. So a reader should accept fields that it does not know.

| Version | What changed | What a reader has to do |
|---|---|---|
| 3 | With `"status": "error"`, `diagnostics` and `summary` hold what was found. Before, they were empty, and a run with violations and an unfinished check was `"failed"` | Decide by `status`. Do not take `"error"` for "nothing was found" |
| | New field `incomplete`: each part of the analysis that is missing, with `project`, `checks`, `cause` and `reason` | Show it. `cause` says whether to fix errors, raise a limit or look at the toolchain |
| | `projects[].status` can be `"incomplete"` | Treat it like `"failed"` |
| | `related[].role` can be `comesFromHere`, `passesHere` and `turnedOffHere`, for SEC001 and SEC002 | Accept them. The first builds with these rules still said version 2 |
| 2 | The version before the security rules | |

The version of the policy and its fingerprint are separate from this. They say which rules were applied, not how the report
looks or which exit code follows.
