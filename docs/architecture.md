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
   |  every check finished?  no -> report what was found and what is missing, write nothing, exit 3
   |  no violation?           no -> report, write nothing, exit 1
   |                          yes -> stage, swap, record what was written, exit 0
```

- **One process per project, one after another.** The compiler never frees memory. A fresh process for each project
  keeps the peak at the largest project instead of the sum of all.
- **The supervisor holds the limits.** It stops a worker that takes too long. A worker measures its own memory every
  20 ms and ends itself above the limit. A worker whose supervisor is gone ends too.
- **Any crash, timeout or strange answer means "no verdict"** (exit code 3). It is never a pass. The run goes on with the
  projects that do not depend on the lost one, so that what is wrong with them is still reported.

## Rules that the code enforces

1. **Output needs an approval.** Only the policy can create the value that the write step requires. Code that writes
   unverified output does not compile.
2. **A verdict needs proof of work.** The backend lists which checks finished. If one is missing, there is no verdict,
   whatever the others found: violations are a complete answer only if every check gave one.
   [policy.rs](../crates/core/src/policy.rs) asks this first, in one place for every rule, so a new check cannot forget it.
   [behavior.rs](../crates/backend-tsrs/src/behavior.rs) follows promises through a function with a fixed number of steps.
   Steps are counted, not timed, so the answer is the same on every machine. A function that needs more is named, and
   there is no verdict either.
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

## Following promises

PRM003 needs more than the type of an expression: it asks what happens to a promise on each way through a function.

1. **Choose.** While the other rules visit a file, functions are noted that keep a promise in a variable. Only those are
   looked at again.
2. **Walk.** [flow.rs](../crates/backend-tsrs/src/behavior/flow.rs) goes through the function once, in the order in which
   it runs. It carries the promises that are still open, and joins them where ways meet. A loop is walked twice, the
   first time to learn what one round leaves to the next.
3. **Rule out.** [conditions.rs](../crates/backend-tsrs/src/behavior/conditions.rs) remembers what earlier conditions say.
   It is only used to drop ways that cannot be taken, never to add a report.
4. **Judge.** [outcome.rs](../crates/backend-tsrs/src/behavior/outcome.rs) decides whether a promise can fail and whether an
   `await` waits. What it does not know is not reported.

A promise can have several names. A name that is given up loses nothing as long as another one is left, so only the end of
the last one counts.

It does not follow values through other functions. It asks one question about a function whose body is in sight: does it
mention this parameter at all? [discarded.rs](../crates/backend-tsrs/src/behavior/discarded.rs) asks two more about a
handler: does it always throw, and is it a method that needs its object? Each answer is kept, so a function is read once.
The gaps that follow from this are in [rules.md](rules.md#known-gaps).

## Following values

SEC001 and SEC002 ask where a value comes from. [security.rs](../crates/backend-tsrs/src/security.rs) answers that
backwards, starting at the operation.

1. **Choose.** While the other rules visit a file, calls are noted whose name could be a shell command or a connection.
   Most files have none and cost nothing more. The name only decides what is looked at, never what is reported.
2. **Identify.** [library.rs](../crates/backend-tsrs/src/security/library.rs) follows the function to its import and the
   package that it comes from. A function of the project with the same name is not the operation, and the type of an
   object is not proof of what made it.
3. **Trace.** [trace.rs](../crates/backend-tsrs/src/security/trace.rs) follows the value back to fixed text, input from
   outside, or "not known". A value that can be made in several ways keeps all of them.
4. **Doubt.** [checks.rs](../crates/backend-tsrs/src/security/checks.rs) looks for code that tests the value on the way to the
   shell.
5. **Try the test.** To prove that a test is good is hard. To prove that it is not takes one text that gets through and starts
   a command. [judge.rs](../crates/backend-tsrs/src/security/judge.rs) has up to 63 such texts and adds more from what the
   test asks for. [trial.rs](../crates/backend-tsrs/src/security/trial.rs) works out what the code answers for each, and
   [pattern.rs](../crates/backend-tsrs/src/security/pattern.rs) does so for regular expressions, without going back in the
   text. One text has to pass every test. If none does, or if a test cannot be worked out, the value is not known.
6. **Report** only what is proven on some way: input from outside, in text that a shell reads.

Step 5 never runs code of the project, and never a command. A unit test runs the texts themselves in the shell of the
system, with a harmless command, to show that they work with every kind of quote.

"Not known" is not "safe". It is never shown as such, and [rules.md](rules.md#known-gaps) lists what leads to it.

The limits are part of the policy and no option changes them:

| | |
|---|---|
| Steps for one file | 2,000,000. In 35 real projects, the most was 231,517 |
| Calls of project functions in a row | 2 |
| Ways in which a value can be made, and parts of each | 24 and 48 |
| Nesting | 10,000 |

Too many calls, ways or parts make a value "not known". Running out of steps or nesting means that the file was not
checked: there is no verdict, and nothing is written.

The fingerprint of a finding contains its origin: a digest of the inputs that reach the operation. So an exception for one
tool does not cover another that uses the same function.

## Finding what runs

Where a declaration describes a module, the compiler looks no further. For each import that ends at a declaration of the
project, [session.rs](../crates/backend-tsrs/src/session.rs) therefore resolves the same name again, with the same settings
but without declarations. What it finds is what runs. If nothing checks that file, it is COV001. So the answer depends on
what is imported and not on the name of a directory, and no directory has to be searched for it.

The compiler follows no `require` in TypeScript, and no worker. [loads.rs](../crates/backend-tsrs/src/security/loads.rs) finds these
with the same means as the security rules: what is called has to come from Node.js or the browser, and its name alone is no
evidence. It takes its steps from the same budget, so there is no verdict if they run out. Each path is then resolved like an
import, from the source and, if that leads to nothing unchecked, from the place of the compiled file. Found files are compared by
their real path, and with the sources of all projects of the run. Nothing in them is followed any further, and nothing is run.

## Writing output

Beside each project, `.kest/` holds a record of what is on disk:

| State | Meaning |
|---|---|
| `current` | The output belongs to the last verified build |
| `stale` | The last build failed. The output is from an earlier one |
| `incomplete` | A build was interrupted while writing. Build again |

New files are written next to their destination, compared with what was verified, and then moved into place. They are always
new files: a symbolic link in the place of the output is replaced, not followed. Their temporary names, such as `a.js.new-1f3a9c`, are
different in each run, and a name that is taken is refused. Kest removes only files that the same run made. A directory on the way to them, and `.kest`
itself, must not be a link, nor a junction on Windows: the build ends with exit code 3. Only links above the directory that
holds both the project and its output are followed, since they belong to the machine and not to the project. An error puts the old files back. If the process is killed in the middle, the record says `incomplete`; it is not repaired until
the next build. Files with a temporary name (`*.new-*`, `*.old-*`) can then stay behind. Kest cannot know that they are not yours, so it
leaves them; you can delete them after the next build. Files from an earlier build that no longer have a source are reported, not deleted.

## Packages

[packaging](../packaging) turns the program into npm packages and archives.

- **The script in `@kest-sh/cli`** finds the package for the platform, compares its version with its own, and starts the
  program. Arguments, output, signals and the exit code pass through. If anything is wrong, it exits with 3. It has no
  setting for another program, because such a setting would be a way around the check.
- **Linux programs are static**, built with musl. The allocator of musl costs up to three times the CPU time, so these use
  mimalloc, which tsrs brings along.
- **The same source gives the same program.** Each one is built twice in different directories and compared. The one that the
  tests ran is the one that is packed.

[releasing.md](releasing.md) describes a release.

## Gaps in tsrs

tsrs contains a Rust port of the type-aware rules of [tsgolint](https://github.com/oxc-project/tsgolint). A few cases
are missing there or are left out on purpose. [gaps.rs](../crates/backend-tsrs/src/gaps.rs) makes up for the ones that let bad
code through in practice. The rest are listed in [rules.md](rules.md#known-gaps).

[parity.mjs](../validation/parity.mjs) compares this tool with Microsoft's `tsc` and with tsgolint. Each known difference
is recorded in [known.json](../validation/known.json) by file and position. Where Kest is stricter on purpose, the
difference is only counted: discarded promises and base classes of type `any`, which tsgolint accepts. PRM003 has no
counterpart there. Nothing that
tsgolint reports may be missing without an entry. Any other difference fails. Run it before and after changing the tsrs
version, and delete the entries it reports as gone.

## Not supported

- `composite` and `incremental` projects are built in full each time. No `.tsbuildinfo` is written.
- Yarn Plug'n'Play: packages must be in `node_modules`.
- Watch mode, editor integration, formatting and bundling.
