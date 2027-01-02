# Adopting on existing code

Most existing projects fail at first. You do not have to fix everything at once.

## 1. Look

```bash
kest check
```

[Install Kest](installation.md) first. With the npm package, put the command into a script of `package.json`, or write `npx @kest-sh/cli check`. For React, Next.js, NestJS and others, start with
[Using Kest with frameworks](frameworks.md).

TypeScript 7 itself rejects some older settings, such as `baseUrl` and `moduleResolution: "node"`. Fix those first. No
baseline covers them. Also generate what your build generates, such as a database client. [Troubleshooting](troubleshooting.md)
lists the usual errors.

## 2. Record what is there

```bash
kest baseline --owner "web team" --reason "adopting strict rules in Q1" --expires 2027-03-31
kest check --migration
```

This writes `strict-baseline.json`. From then on only new violations fail.

- The baseline is used only with `--migration`. The result is `migration`, never a strict pass.
- It does not cover errors that `tsc` already reported with your own settings. Fix those before you start.
- Each entry matches one line of code in one file, with a count. Moving the line is fine. Changing it is not.
- When you fix a violation, its entry becomes an error. `kest baseline --shrink` removes it. Nothing adds to
  an existing baseline.
- A new version of Kest can report more. If so, fix what is new, or delete the baseline and write a new one. Policy 0.6
  added PRM003 and PRM004. Policy 0.7 finds more with PRM001, PRM002, PRM003 and COV001. Policy 0.8 finds less with
  PRM001. If an entry was only for that, run `kest baseline --shrink`. Policy 0.9 adds [SEC001 and SEC002](#security-rules).
  Policy 0.10 finds more with SEC001: input whose check lets commands through. No other rule changed, and existing entries
  stay valid. Policy 0.11 finds more with SEC001 and SEC002 in files that load libraries with `require`, and policy 0.12 in files
  that replace a function of a library, [see below](#from-policy-010-to-012). Policy 0.13 finds more with COV001: scripts that are
  started by a fixed path with `require`, `createRequire` or `new Worker`. That is a warning. With `--require-coverage` it is an
  error, and then it needs an entry, or better, [a project that includes the file](rules.md#source-that-nothing-checks).
- It ends on the given date, at most a year away.

When the baseline is empty, delete it and drop `--migration`.

## 3. Keep a few exceptions

Some violations are right to keep. List them in `strict-exceptions.json`, beside `tsconfig.json`:

```json
{
  "version": 1,
  "exceptions": [
    {
      "rule": "CST001",
      "file": "src/ids.ts",
      "fingerprint": "copy it from `check --format json`",
      "count": 1,
      "reason": "branding is the only way to make an opaque id",
      "owner": "platform team",
      "expires": "2027-06-30"
    }
  ]
}
```

Every field is required. There are no wildcards, no exceptions for a whole file, and no way to turn a rule off. Every
run lists the exceptions it used. An entry that is expired or matches nothing fails the build. So does an accepted line
once somebody edits it, because its fingerprint changes.

`file` is relative to `strict-exceptions.json`. The report names files relative to where you run Kest, and files outside of
that with their full path, so for a package beside yours write `../other/src/ids.ts`.

### Security rules

SEC001 and SEC002 came with policy 0.9. SEC001 finds more since 0.10, and both do since 0.11 and 0.12. **Fix a finding if you can**: the fix is usually one line, and
`kest explain SEC001` shows it. A baseline can record them as well, but it means that the hole stays open until somebody
closes it.

The fingerprint of a security finding depends on the line and on what makes it unsafe: which input of which tool or route
reaches the shell, or which setting turns the check off. So an entry never covers more than what was reviewed:

| Change | The entry |
|---|---|
| The line moves, or the code around it changes | Still matches |
| Another tool or route reaches the same line | No longer matches. Both the entry and the new finding are reported |
| Another field of the same input reaches it | No longer matches |
| The same line is there twice | Needs `"count": 2` |

For a connection of a test that needs `rejectUnauthorized: false`, accept that line:

```json
{
  "rule": "SEC002",
  "file": "test/server.test.ts",
  "fingerprint": "copy it from `check --format json`",
  "count": 1,
  "reason": "connects to a server that this test starts itself",
  "owner": "platform team",
  "expires": "2027-06-30"
}
```

There is no setting that turns a security rule off, none for test directories, and none that names functions that make input
safe. Kest could not check such a claim.

#### From policy 0.10 to 0.12

Before 0.11, JavaScript that loaded a library with `const { exec } = require("child_process")` was checked by neither rule, and
the report did not say so. Before 0.12, a file that assigned something to `child_process.exec` or `https.request` was not
checked for that function, even if the real one still ran. Such projects can now have findings that were always there.

1. Run `kest check` with the new version. New findings can only be SEC001 and SEC002, nearly all in `.js` and `.cjs` files.
2. Fix them, or accept single lines as shown above. An existing baseline does not cover them, and nothing adds to it. If there are
   too many to fix now, write a new baseline.
3. Run `kest baseline --shrink` if an entry is no longer used. That is rare: Kest no longer reports a library function that the
   same file [certainly replaces](rules.md#security), a `var` that is declared twice, an installed package called `child_process`
   or `https`, or a `nodemailer` transport that only writes the mail out.
4. Update the fingerprint for `--expect-policy`. `kest --version` prints it.

Fingerprints of findings, the JSON report (version 3) and the exit codes are the same. All other entries stay valid.

## 4. Name functions that handle their own failures

Some libraries catch the failure of a promise themselves. React Query's `invalidateQueries` does: it stores the error in
the query. PRM001, PRM002 and PRM003 still report such calls, because the types do not show the difference. An exception for
each line would be tedious, so you can approve the function instead:

```json
{
  "version": 1,
  "handledPromises": [
    {
      "package": "@tanstack/query-core",
      "version": "5",
      "function": "QueryClient.invalidateQueries",
      "options": ["queryKey"],
      "reason": "stores the failure in the query state",
      "owner": "web team",
      "expires": "2027-06-30"
    }
  ]
}
```

Copy `package`, `function` and `options` from `promisesFrom` in `kest check --format json`. If `promisesFrom` is empty,
Kest cannot tell what is called or with what, and the function cannot be approved for this call. See
[When a call is still reported](#when-a-call-is-still-reported).

**Read the function in the library first.** You are saying that no call with these options loses a failure, now or in
later versions that the entry covers.

- **`options`** lists what calls may set. Leave it out if they set nothing. Leave out every option that makes the function
  fail: with the entry above, `invalidateQueries({ queryKey }, { throwOnError: true })` is reported. The value of a listed
  option is not looked at.
- **`version`**: `5` covers all of 5.x, `5.90` and `5.90.1` cover less. Below 1.0, name the minor version. A pre-release
  needs its exact version. After an update outside the range, the entry stops working and the build fails.
- **Settings made elsewhere** are not looked at, such as those of `new QueryClient({ ... })`. Neither is plain text or a
  number, as in `navigate("/home")`. Do not approve a function that fails because of these.

An entry covers one function in one package, everywhere in the project. It accepts only calls whose promise nobody waits
for, or waits for too late:

| Code | With the entry above |
|---|---|
| `client.invalidateQueries({ queryKey })` | Accepted, also behind `void`, `&&` or `?:` |
| `onClick={() => client.invalidateQueries()}` | Accepted |
| `client.invalidateQueries({ queryKey, type: "all" })` | Reported: `type` is not listed |
| `client.invalidateQueries(filters)` | Reported: the call does not show what `filters` holds |
| `onClick={client.invalidateQueries}` | Reported: whoever calls it chooses the arguments |
| `onClick={async () => { await client.invalidateQueries(); }}` | Reported: other code in the function can fail too |
| `client.invalidateQueries().then(show)` | Reported: `show` can fail |
| `ready ? client.invalidateQueries() : save()` | Reported, because of `save` |
| `if (client.invalidateQueries())` | Reported: a promise is always true |
| `const done = client.invalidateQueries(); await save(); await done;` | Accepted |
| `try { return client.invalidateQueries(); } finally { ... }` | Reported: `finally` runs before it is done |

**The object must come from the library**, and a type does not show that. `const client: QueryClient = new MyClient()` is
your own code with the library's type on it. Kest follows the value to what made it:

| Where `client` comes from | |
|---|---|
| `const client = useQueryClient()`, `const client = new QueryClient()` | The library |
| `const { refetch } = useQuery(...)`, `const navigate = useNavigate()` | The library |
| `const { refetch } = useUser()`, where `useUser` is your function that only returns `useQuery(...)` | The library |
| A parameter, a class field, or a `let` | Unknown: anything can be passed or assigned |
| `useQueryClient(mine)`, `useRef(mine).current` | Unknown: the library can hand back what it was given |
| A package in the same repository | Your code |

### When a call is still reported

In this order:

1. **Handle the failure.** `client.prefetchQuery(options).catch(report)` is always accepted and needs no approval.
2. **Write the call so that it can be followed.** Put the options in the call instead of a variable. Use
   `() => client.refetchQueries()` instead of `client.refetchQueries`. Get the client from `useQueryClient()` instead of a
   parameter.
3. **Accept the single line** with an entry under `exceptions`, as in step 3 above. It names the file and the line, and
   ends when the line changes.

## Type tests

Libraries often test that wrong code is rejected. Approve the file:

```json
{
  "version": 1,
  "typeTests": [
    { "file": "types/parse.test-d.ts", "reason": "wrong calls must be rejected", "owner": "platform team", "expires": "2027-06-30" }
  ]
}
```

and name the error you expect:

```ts
// @ts-expect-error TS2345: only text can be parsed
parse(42);
```

A missing or different error fails. All other rules still apply in the file. Nothing may import it, and it cannot be
part of a build that writes output, so use a separate config with `noEmit`.

## Common fixes

### Async event handlers in React

React ignores the promise a handler returns, so an error in it is lost.

```tsx
// PRM002
<button onClick={async () => { await save(); }}>Save</button>

// Handle the failure
<button onClick={() => { save().catch(showError); }}>Save</button>
```

A `try` with a `catch` inside an `async` handler [is not enough](rules.md#async-callbacks), because `catch` can fail too.

If many handlers look alike, write the wrapper once:

```ts
export const handled =
  <Args extends readonly unknown[]>(run: (...args: Args) => Promise<void>, onError: (error: unknown) => void) =>
  (...args: Args): void => {
    run(...args).catch(onError);
  };
```

```tsx
<form onSubmit={handled(form.handleSubmit(submit), showError)} />
```

### Express

Express 4 ignores the promise of a handler, so every `async` handler is reported, also one that calls `next` in a `catch`.
Attach `next` to the promise, as in the [example](rules.md#async-callbacks), or use one wrapper for all routes:

```ts
const handled =
  (run: (request: Request, response: Response) => Promise<void>): RequestHandler =>
  (request, response, next) => {
    run(request, response).catch(next);
  };

router.get("/articles", handled(async (request, response) => {
  response.json(await load(request.query));
}));
```

SEC001 follows the request through such a wrapper into the handler. It reads the code of the wrapper, whatever its name is, so the
wrapper has to be a function of the project, in TypeScript or in a file that is loaded with `import`. **It does not see the
handlers of a wrapper from a package**, such as `express-async-handler`, or from a file that JavaScript loads with `require`.
[What else it does not follow](rules.md#known-gaps).

Express 5 waits for the promise, and its types say so, so nothing is reported there. For existing handlers, use the
baseline.

### NestJS

Every field of a DTO or an entity is reported, because its class never sets it:

```ts
// NUL001, and NUL003 with `email!: string`
export class CreateUser {
  @IsEmail()
  email: string;
}
```

The report is right: `new CreateUser().email` is `undefined`. Nothing in the code says that a pipe fills it, so Kest has no
setting for it. For existing classes use the baseline: it matches each line. For new ones, let a schema make the type, so
that nobody can forget the check:

```ts
const CreateUser = z.object({ email: z.email() });
type CreateUser = z.infer<typeof CreateUser>;
```

Do not write `declare email: string` instead. It silences the report and is no safer.

### Generic function constraints

`any` is not needed to say "any function":

```ts
// ANY001
function once<F extends (...args: any[]) => any>(run: F) {}

// Every function is assignable to this one
function once<F extends (...args: never[]) => unknown>(run: F) {}

// If you call it, name the parts
function traced<Args extends readonly unknown[], Result>(run: (...args: Args) => Result) {
  return (...args: Args): Result => run(...args);
}
```

### Parsed JSON

```ts
// ANY003
const port: number = JSON.parse(text).port;

// Check first
const data: unknown = JSON.parse(text);
if (!isConfig(data)) throw new Error("invalid config");
const port: number = data.port;
```
