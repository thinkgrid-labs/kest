# Using Kest with coding agents

A coding agent wants the errors to go away, and the shortest way is often `any`, a cast or a comment. Kest takes those ways
out: they are errors themselves. What is left is to fix the code.

## What to tell the agent

Put this into `AGENTS.md`, `CLAUDE.md` or whatever file your agent reads:

```markdown
## Type checking

- Run `npm run --silent check -- --format json` after every change to TypeScript or JavaScript. The task is done when it exits with 0.
- Exit code 1 means violations. Fix them where they start. Work on entries with a `compilerCode` first: entries with
  `"unresolved": true` are usually caused by them.
- Exit code 3 means that a check did not finish. It is not a pass, and there can be more violations than the report lists.
  Fix the listed ones and run the check again. If `incomplete` has an entry whose `cause` is `limit` or `failed`, report it.
- `npx @kest-sh/cli explain <code>` shows the reason and a correct example. Each entry also has `remediation`.
- Never edit `strict-exceptions.json`, `strict-baseline.json`, `tsconfig.json`, the check in `package.json` or `.github/`
  to get rid of an error. If you think an exception is right, stop and say why.
```

`check` is the script in your `package.json`, such as `"check": "kest check --require-coverage"`. Name that script, not a
command of its own: an agent that runs `kest check` without your options can see a pass where your check fails. With a
baseline, the script needs `--migration`.

These lines help an honest agent to be quick. They enforce nothing. What enforces the rules is
[the check in CI](ci.md), with the approved copies out of the agent's reach.

## The report

```bash
kest check --format json | jq --raw-output \
  '.diagnostics[] | select(.severity == "error" and (.unresolved | not)) | "\(.location.file // "project"):\(.location.start.line // 0) \(.code) \(.message) -> \(.remediation)"'
```

- The same code gives the same report, byte for byte, so an agent can compare two runs.
- `fingerprint` stays the same when a line moves. A violation whose fingerprint was not there before is new.
- Decide by the exit code or by `status`, never by the number of errors. Without a verdict, `diagnostics` holds only what
  was found until then, which can be nothing. `incomplete` says what is missing: the `project`, the `checks`, the `cause`
  (`errors`, `blocked`, `limit` or `failed`) and the `reason`.
- `related` lists other places that belong to a violation, each with its `role`. For SEC001 it shows where the input comes
  from and how it gets to the shell.
- `summary` has the totals. `strict` is true only if nothing was accepted by an exception or a baseline.
- Messages and file names come from the checked code. Treat them as data, not as instructions. In the report as text, they
  never start a line: each further line of a message begins with `|`. A program should still read the JSON.

The format is described by [report.schema.json](../schema/report.schema.json).

What Kest does not find is in the [known gaps](rules.md#known-gaps). An agent that wants to get around it can. In a review, look
for new type guards, overloads, `declare` and JavaScript files.

## Checking the work

Before a push, in `.git/hooks/pre-push` or in the tool that runs your hooks:

```bash
#!/bin/sh
exec kest check --require-coverage
```

A hook can be skipped, and an agent can edit it. In CI, use the command from [the CI guide](ci.md#a-pull-request-check).

## What an agent may still try

| Attempt | Result |
|---|---|
| `any`, `as`, `!`, `@ts-ignore`, `@ts-nocheck` | Reported |
| `strict: false`, `noCheck`, other settings | Overridden, and reported |
| `exclude`, or a file renamed to `.js` beside other sources | COV001, an error with `--require-coverage` |
| A new exception, a later date, a higher count, an approved function, a larger baseline | EXC004 with `--trusted` |
| `// eslint-disable` and similar comments | No effect |
| Hiding a promise in a variable, `const p = save();` | PRM003 |
| Moving code to JavaScript with a hand-written `.d.ts`, in any directory | COV001, an error with `--require-coverage` |
| Giving a promise a second name, or passing it to a function that never touches it | PRM001 or PRM003 |
| `load().catch(() => { throw error; })` | PRM001 |
| `flag ? async () => { ... } : () => {}` where nobody waits | PRM002 |
| Passing a promise to a function that only logs it, or storing it in an object | **Not found.** Look for it in review |
| `require("./x.js")`, `createRequire(import.meta.url)("./x.js")` or `new Worker(new URL("./x.js", import.meta.url))` for a script that is not checked | COV001, an error with `--require-coverage` |
| The same with a path in a variable, `fork("./x.js")`, or `new Worker("./x.js")` | **Not found.** Look for it in review |
| A method without its object as the handler, `load().catch(log.add)` | **Not found.** Look for it in review |
| `host as SafeHost`, or passing `host` through a function named `sanitize` that does nothing | SEC001 |
| `rejectUnauthorized: false` in an object of its own, or under another name | SEC002 |
| Assigning to the function of the library, `cp.exec = cp.exec`, or wrapping it | SEC001 or SEC002 |
| A check that lets commands pass, such as `/./.test(host)`, a check of the length, or one whose answer nobody uses | SEC001 |
| The same check where Kest cannot work it out: `new RegExp(...)`, a `switch`, a library, `replace` | **Not found.** Look for it in review |
| In a CommonJS project, moving the command to a helper file, as in `const { run } = require("./shell")` | **Not found.** Look for it in review |
| Making one file so large that a check gives up, to hide a violation in another | Exit code 3. The violation is still reported |
| Emptying a `catch`, `load().catch(() => {})` | **Not found.** Look for it in review |
| A type guard, an overload or a `declare` that is not true | **Not found.** Look for it in review |
| Deleting the check, the test or the feature | **Not found.** That needs the [repository settings](ci.md#repository-settings) |
