# Architecture

How the tool is built, and why it can be trusted to stop when something goes wrong.

## Parts

| Crate | Job | Knows about |
|---|---|---|
| [core](../crates/core) | Rules, policy, exceptions, verdict, report format | No compiler, no files |
| [backend-tsrs](../crates/backend-tsrs) | Runs [tsrs](https://github.com/oxc-project/tsrs) and turns its results into neutral findings | tsrs |
| [cli](../crates/cli) | Commands, worker processes, project references, writing output | core and the backend |

Only one crate knows the compiler, so the compiler can be replaced without touching a rule.

## What happens in a run

```text
kest (supervisor)
   |  reads the exception files, finds all referenced projects, orders them
   |
   |-- worker: library       parse, check, apply rules, emit into memory
   |-- worker: application   the same, against the declarations the library just produced
   |
   |  all passed?  no -> report, write nothing, exit 1
   |               yes -> stage, swap, record what was written
```

- **One process per project, one after another.** The compiler never frees memory. A fresh process for each project
  keeps the peak at the largest project instead of the sum of all.
- **The supervisor holds the limits.** It stops a worker that takes too long. A worker measures its own memory every
  20 ms and ends itself above the limit. A worker whose supervisor is gone ends too.
- **Any crash, timeout or strange answer means "no verdict"** (exit code 3). It is never a pass.

## Rules that the code enforces

1. **Output needs an approval.** Only the policy can create the value that the write step requires. Code that writes
   unverified output does not compile.
2. **A pass needs proof of work.** The backend lists which checks finished. If one is missing, there is no verdict.
3. **What is checked is what is written.** Every file read from disk is recorded with its SHA-256. If a file changes
   during the run, there is no verdict.
4. **Referenced projects are checked, not trusted.** Declarations in their output directories are ignored. The
   application sees what the library's current source produces.
5. **Source code cannot grant itself anything.** Comments and compiler settings do not turn a rule off.
6. **The compiler side reports, the policy decides.** For a promise nobody handles, the backend only names the library
   functions it comes from and the options they were called with, or nothing if it is not sure about every one. Whether
   they are approved is decided with all other exceptions.
7. **A type is not evidence of origin.** [promises.rs](../crates/backend-tsrs/src/promises.rs) follows a value to the
   call or `new` that made it, through at most 16 names, members and calls, and gives up at anything it does not know.
   It reads the code as written. It does not track what values flow where.
8. **Nothing that was found is left out.** A use of a type that the compiler could not resolve is usually the consequence of
   another error. It still counts and still needs its own entry in a baseline. Only the text output shortens the list.

## Writing output

Beside each project, `.kest/` holds a record of what is on disk:

| State | Meaning |
|---|---|
| `current` | The output belongs to the last verified build |
| `stale` | The last build failed. The output is from an earlier one |
| `incomplete` | A build was interrupted while writing. Build again |

New files are written next to their destination, compared with what was verified, and then moved into place. An error
puts the old files back. If the process is killed in the middle, the record says `incomplete`; it is not repaired until
the next build. Files from an earlier build that no longer have a source are reported, not deleted.

## Gaps in tsrs

tsrs contains a Rust port of the type-aware rules of [tsgolint](https://github.com/oxc-project/tsgolint). A few fixes
made in tsgolint are not in tsrs 7.1.0. [gaps.rs](../crates/backend-tsrs/src/gaps.rs) makes up for the ones that let bad
code through in practice. The rest are listed in [rules.md](rules.md#known-gaps).

[parity.mjs](../validation/parity.mjs) compares this tool with Microsoft's `tsc` and with tsgolint. Each known difference
is recorded in [known.json](../validation/known.json) by file and position. Where Kest is stricter on purpose, the
difference is only counted: discarded promises and base classes of type `any`, which tsgolint accepts. Nothing that
tsgolint reports may be missing without an entry. Any other difference fails. Run it before and after changing the tsrs
version, and delete the entries it reports as gone.

## Not supported

- `composite` and `incremental` projects are built in full each time. No `.tsbuildinfo` is written.
- Yarn Plug'n'Play: packages must be in `node_modules`.
- Watch mode, editor integration, formatting and bundling.
