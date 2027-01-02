# Rules

`kest explain <code>` prints the reason, the fix and an example for each rule. It also accepts TypeScript's
own codes, such as `TS2322`.

## Code

| Code | Reports | Can be accepted by |
|---|---|---|
| ANY001 | `any` written in code | Exception or baseline |
| ANY002 | A type that silently became `any` | Baseline |
| ANY003 | Using a value of type `any` | Exception or baseline |
| NUL001 | A value that can be `null`, `undefined` or unassigned | Baseline |
| NUL002 | `value!` | Exception or baseline |
| NUL003 | `name!: string` | Exception or baseline |
| CST001 | `as T` that the compiler cannot verify | Exception or baseline |
| SUP001 | `@ts-ignore`, `@ts-expect-error` | Baseline |
| SUP002 | `@ts-nocheck` | Baseline |
| PRM001 | A promise nobody waits for or handles, also behind `void` | Exception, [approved function](adopting.md#4-name-functions-that-handle-their-own-failures) or baseline |
| PRM002 | A promise where a plain value or a synchronous callback is expected | Exception, approved function (callbacks only) or baseline |
| PRM003 | [A promise in a variable that can fail before it has a handler](#promises-in-variables) | Exception, approved function or baseline |
| PRM004 | [`return load()` in a `try` that has to see the result](#returning-a-promise-from-a-try) | Exception or baseline |
| FLW001 | Code that cannot run | Baseline |
| FLW002 | A `case` that falls through | Baseline |
| RET001 | A path that returns nothing | Baseline |
| SEC001 | [Input from outside in a shell command](#sec001-input-that-reaches-a-shell) | Exception or baseline |
| SEC002 | [A connection that accepts any certificate](#sec002-connections-that-accept-any-certificate) | Exception or baseline |
| TSC001 | Any other error of the TypeScript compiler | Baseline, only if the project did not have it before |

Errors under a removed `@ts-ignore` are reported too, so one directive can lead to two reports.

A type that the compiler cannot resolve behaves as `any`, so one missing package can lead to hundreds of ANY003. The JSON
report lists them all and marks each with `unresolved`. The text output only counts them while there are compiler errors.
Fix those first.

### Async callbacks

PRM002 reports an `async` function where nobody waits for it, because its failure would be lost. That includes one whose
body is a `try` with a `catch`:

```ts
router.get("/articles", async (request, response, next) => {
  try {
    response.json(await load(request.query));
  } catch (error) {
    next(error); // If this fails, nothing catches it, and Node.js ends the process.
  }
});
```

Any call in `catch` or `finally` can fail, and so can reading a property that has a getter. Kest does not look into them,
so it does not assume that they are safe. Pass a function that is not `async`, and attach the handler to the promise:

```ts
async function list(request: Request, response: Response): Promise<void> {
  response.json(await load(request.query));
}
router.get("/articles", (request, response, next) => {
  list(request, response).catch(next);
});
```

Here the line that handles the failure is in plain sight. Kest still trusts the handler itself: if `next` fails, that
failure is lost as well.

Each side of a condition counts, as in `const run: () => void = isReady ? async () => { ... } : () => {}`, and so do both
sides of `??` and `||`.

### Handlers that handle nothing

A `.catch(...)` is no help if the handler fails as well. PRM001 reports it where the code proves that it always does:

```ts
load().catch((error) => { throw new Error("Failed", { cause: error }); }); // Always fails, so nothing is handled.
```

It makes no difference that the handler logs the error first, or throws the same one again on purpose: the rejection is
still not handled. To end the process, say so with `process.exit(1)`, or `await` the promise.

A handler is not reported if something before the `throw` may keep it from getting there: a `return`, a loop without a
clear end, or a call or an `await` that never comes back, such as `process.exit()`.

A promise passed to a function that never touches it is reported too, as PRM001, or as PRM003 if it is in a variable:

```ts
function ignore(_promise: Promise<unknown>): void {}
ignore(save());
```

### Promises in variables

A promise that fails while nothing handles it is an unhandled rejection. Node.js then ends the process, and it makes no
difference that the code would have awaited the promise a moment later:

```ts
const orders = loadOrders();
const user = await loadUser(); // If the orders fail while this waits, nothing handles it.
return { user, orders: await orders };
```

PRM003 follows each promise that a function starts and keeps in a variable, through conditions, loops, `switch` and
`try`. It reports a promise once and names the places, at most four, where it goes wrong:

| `role` in the report | On some way through the function |
|---|---|
| `waitsHere` | The function waits for something else, and the promise has no handler yet |
| `droppedHere` | The function ends, or a loop goes on, and nobody looked at the promise |
| `overwrittenHere` | The variable gets another value first |

Start both where they are awaited together, or one after the other:

```ts
const [orders, user] = await Promise.all([loadOrders(), loadUser()]);
```

These count as looking at the promise: `await`, `return`, `.then` and `.catch`, passing it to a function that uses it, and
storing it elsewhere. Mentioning it does not, as in `if (orders)`, `typeof orders` or `void orders`. A second name, as in
`const same = orders`, does not either: the promise is followed under both. `orders.catch(handler)`
gives a new promise, which fails if `handler` does. So that one has to be handled as well, unless the handler plainly
cannot fail, like `() => {}`.

Not reported, because nothing can go wrong:

- A promise that is already fulfilled, such as `Promise.resolve(1)`. `Promise.resolve(other)` is as good as `other`.
- Waiting for something that is no promise or is settled already, as in `await null` and `await Promise.resolve()`.
  Node.js looks for unhandled rejections only after that.
- Two conditions that exclude each other: a promise started `if (a)` and awaited `if (a)`, while `a` does not change.

It makes no difference that a failure is unlikely, or that the code is a test.

### Returning a promise from a `try`

`return load()` in an `async` function hands the promise to the caller, and the function is over. A `catch` around it never
sees the failure, and `finally` runs before the work is done:

```ts
try {
  return load(); // Write `return await load();`
} catch {
  return fallback;
}
```

PRM004 reports this only where a `catch` or `finally` is left behind. Anywhere else, `return load()` is fine. A promise
that is already fulfilled is not reported, and neither is one in an `async` generator, where `return` waits by itself.

An approved function is still reported here, because the approval says nothing about when its work is done.

### Security

Two rules report what the source proves. **No report does not mean that the code is safe.** Kest follows a value only
through code that it can read, and stays silent where it cannot tell. It is not a security scanner: use one such as
[CodeQL](https://codeql.github.com/) as well.

Neither rule goes by names or types. `execSync` counts only if it is the function of `node:child_process`, under whatever
name, and `req` only if it is what the framework passes to a handler. A cast changes nothing.

It makes no difference how a file loads the library:

| | JavaScript | TypeScript |
|---|---|---|
| `import`, `import("...")`, `export ... from` | Yes | Yes |
| `import name = require("...")` | | Yes |
| `require("...")`, also with `const`, `let`, `var`, `{ exec: run }`, `.exec` or a second name | Yes | Only modules of Node.js |
| The same with a `require` that `createRequire` made | Yes. Only modules of Node.js if it has another name | Only modules of Node.js |

`require` counts only if it is the one of Node.js. A function or a parameter of that name is followed like any other, and after
`require = ...` nothing that the file loads is known. A library also stops counting if its variable gets another
value, or if a second `var` declares it again.

**A function of a library that the same file replaces** stops counting only if the real one certainly cannot run any more, as in
`https.request = mine` or `Object.assign(https, { request: mine })`:

| | |
|---|---|
| The replacement always runs | It is a statement of its own, and not in a function, an `if` or a `try` |
| It is written out | With `=`, `Object.assign`, `Object.defineProperty` or `Reflect.set`, and with the name of the function |
| It reaches no library | The new function, and all that it uses, comes from the same file or is a plain global such as `Promise`. It does not use `this`, `import` or `require` |
| Nobody gets the module | The file does not pass it to a function, or put it into another object or a list. Whoever has it could put the real function back |

Everything else is still reported, such as a wrapper that writes a log and calls the real function, a stub that is only there
`if (process.env.NODE_ENV === "test")`, or `jest.fn()`. What was taken out of the library before also still counts. For `Client`
of `pg`, a replaced `Client.prototype.connect` counts as well.

JavaScript is checked only if the project includes it, with `allowJs`. For JavaScript that is left out, see
[COV001](#source-that-nothing-checks).

#### SEC001: input that reaches a shell

```ts
server.tool("ping", { host: z.string() }, async ({ host }) => {
  await execAsync(`ping -c 1 ${host}`); // `host` can be "x; cat ~/.npmrc"
});
```

Reported if input from outside becomes part of the text that a shell reads. Pass it as an argument of its own instead, and
no shell reads it: `execFile("ping", ["-c", "1", "--", host])`.

| | |
|---|---|
| Input | Tools and prompts of an MCP server, also through `setRequestHandler` (`@modelcontextprotocol/sdk` 1.x, `@modelcontextprotocol/server` 2.x), requests of `node:http` and `node:https`, of Express 4 and 5, and of routes in NestJS 10 to 12 |
| Shell | `exec`, `execSync`, `spawn`, `spawnSync`, `execFile` and `execFileSync` with `shell`, a shell started by name as in `spawn("sh", ["-c", text])`, and the same through `promisify` |
| Followed | Variables, templates, `+`, `join`, lists, objects, destructuring, classes, constants of other files, and up to two calls of functions in the project. Also a handler that functions of the project wrap, up to three of them, as in `app.get("/", handled(async (request) => ...))` |

A finding names the input and the shell command. `related` lists where the input `comesFromHere` and which calls it
`passesHere`.

**If the code checks the input first, Kest tries the check.** It takes texts that contain a command, such as
`$(id)'$(id)'&id&"&id&"`, which runs `id` without quotes, in `'` and in `"`. Some of them begin or end with what the check
asks for, such as `https://` or `.txt`. Where nothing in the command line is in quotes, it also takes `;id;` and `id` on a line
of its own. Nothing is run: Kest works out what the check answers. There are three outcomes:

| The checks before the command | Kest |
|---|---|
| One of these texts gets through all of them | **Reports it** and names the text. The check is not enough |
| None of them gets through | Is silent. The check may still miss another text, so this is no proof |
| One of the checks cannot be worked out | Is silent, and **does not say that it could not tell**. Look for this in review |

```ts
if (!/[a-z]+/.test(host)) return;     // Reported: `^` and `$` are missing
if (host.length > 255) return;        // Reported: a short text can hold a command
if (!host.startsWith("10.")) return;  // Reported: `10.$(id)`
if (/[;&|`$]/.test(host)) return;     // Reported: a new line starts a command as well
if (!/^[a-z0-9.-]+$/.test(host)) res.status(400).send("no"); // Reported: `return` is missing
if (!/^[a-z0-9.-]+$/.test(host)) return; // Fine
if (!HOSTS.includes(host)) return;       // Fine
```

Kest can work out: comparisons, `!`, `&&`, `||`, `? :`; `startsWith`, `endsWith`, `includes`, `indexOf`, `match`, `split`,
`trim`, `length`, `parseInt`; regular expressions without the flags `g` and `y`, back references and look-behind; lists and sets that are
written out and never changed, or that `split` gives, with `includes`, `has`, `some`, `every`, `find` and `for`; `node:path`; functions of the project made
of these, which return or throw; `try` and `catch`; an `async` check without `await`; an answer to the request without
`return`, in Express and `node:http`; and `regex`, `refine`, `startsWith`, `endsWith`, `includes` and `max` of zod. It does so for
`sh`, `bash`, `zsh`, `dash`, `ksh`, and the shell that Node.js picks. For `powershell` or `cmd` started by name, any check
silences the rule. A weak check also silences it where the shell does not read the text as a command: in a comment, or in a
text after `<<`. The texts with `;` and a new line are for `sh` and shells like it, not for `cmd.exe` on Windows.

A check counts from where the input comes in until the shell starts, also after the command line was built. These do not count:

- a check of another value, after the command, on another way through the function, or before the variable gets a new value
- a middleware that is added after the route or for another one
- a check in another route, also if that has the same wrapper
- a cast, a type, a comment, or a function that is only named `sanitize`. If its body is in sight, its result is followed

A parameter of an exported function is not taken for input. Its name and its type do not say who calls it.

#### SEC002: connections that accept any certificate

```ts
https.get({ host, rejectUnauthorized: false }, read);
process.env.NODE_TLS_REJECT_UNAUTHORIZED = "0"; // Every connection of the process
```

The connection is encrypted, but to whoever answers. For a certificate of your own, pass the certificate of its authority
as `ca`, or set `NODE_EXTRA_CA_CERTS`.

The setting is reported only where it reaches a client: `request`, `get` and `Agent` of `node:https`, `undici` 5 to 8, `pg` 8,
`ioredis` 5 and 6, `ws` 8 and `nodemailer` 6 to 11. An object that is never used, a value that is replaced before the
connection, and a server that asks its clients for certificates are fine. So is `"0"` in the environment if the next
statement takes it back, and `createTransport` of `nodemailer` with `jsonTransport: true` or `streamTransport: true` written
in its options. These only write the mail out. With `pool`, `url`, `...` or a computed value next to them, or if other code gets the
options too, it is reported.

Two more forms are fine if the file does nothing with the transport but call `sendMail`, `verify` and `close`:

- `jsonTransport: true` or `streamTransport: true` comes from a constant that is spread in the options, or from an assignment right
  before the call
- the options are a transport of your own, an object with a function `send`. nodemailer does not connect then. The function may
  not use `this`, and of the mail only `mail.message` and `mail.data`, because everything else leads back to the settings

A report does not say that somebody can attack the program. It says that this connection does not know whom it talks to. In a
test against a local server that can be what you want. There is no setting for test directories: ask for an
[exception](adopting.md#security-rules) for the line.

## Project

These can never be accepted, except COV001.

| Code | Reports |
|---|---|
| CFG001 (warning) | A setting that would weaken a rule. It is overridden |
| CFG002 | A project that cannot be verified as configured |
| CFG003 (warning) | A setting that does nothing here |
| COV001 | [Source that nothing checks](#source-that-nothing-checks). A warning, or an error with `--require-coverage` |
| EXC001 - EXC004 | An exception that is malformed, expired, unused or not approved |
| TST001 | A type test whose expected error is missing |

### Source that nothing checks

COV001 names, in the directory of the root `tsconfig.json` and below:

- TypeScript that no checked project includes
- TypeScript in an installed package that the project imports
- JavaScript that lies in a directory with checked sources, or beside a hand-written declaration. With `allowJs`,
  JavaScript that the project includes is checked like TypeScript

And wherever it is, also in a hidden directory or behind a link:

- JavaScript that a checked source imports, whether or not a hand-written declaration describes it. The declaration says
  what the code is meant to do. Nothing compares the two. Output that a build writes from a checked source is left
  out. Kest goes by its place and does not read it: **an old output, or one that something else has changed, is not noticed**.
  Build again before you run or publish it
- JavaScript, or TypeScript that no project includes, that a checked source starts by a path that is written out:

  | | |
  |---|---|
  | `require("./x")` | The `require` of Node.js, also under another name |
  | `createRequire(import.meta.url)("./x")` | Also through constants, and with `__filename` or `import.meta.filename` |
  | `new Worker(new URL("./x.js", import.meta.url))` | The `Worker` of `node:worker_threads` and of browsers. The `URL` can be in a constant |

  The path can also be a `#name` from `package.json`. Kest looks for the file as Node.js does, and compares it with everything that
  the run checked. A function or a class of your own with one of these names is not meant, nor are JSON files, installed
  packages, or a file that does not exist

To get such a file checked, turn it into TypeScript, or set `allowJs`, and add it to `include`. A worker with settings of its
own can have its own `tsconfig.json` if [`references`](https://www.typescriptlang.org/docs/handbook/project-references.html)
of the root config lead to it.

It does not name JavaScript that nothing imports in a directory of its own, in a hidden directory, in the directory of a
package (`eslint.config.js`), or beside a source of the same name, which is taken for compiled output. It knows nothing of
other languages such as `.vue`. In a project whose framework runs JavaScript files by their place, such as Next.js, turn
on `allowJs` and include them.

## Locked compiler settings

`strict` and every setting it contains, `noImplicitReturns`, `noFallthroughCasesInSwitch` and `noUncheckedIndexedAccess`
are on. `allowUnreachableCode` and `noCheck` are off. JavaScript is type-checked if the project includes it. All other
settings are the project's choice.

## Known gaps

The tool does not make TypeScript sound. It believes what code declares about itself:

- Type guards (`value is User`) and assertion functions (`asserts value is User`), whatever their body does
- Installed declaration files, and declarations in the project: `declare const`, `declare module`, `declare` on a class
  field, additions to global types
- Overloads: the listed signatures are not compared closely with the function behind them
- Methods: an object whose method takes only `Order` is accepted where one that takes `unknown` is expected

In JavaScript, `{*}` in JSDoc is `any`, and so is the result of a `@callback` without `@returns`. ANY001 names neither. What is done
with such a value is reported, but an `async` function in the place of such a callback is not: write `@returns {void}`.

A promise that is passed to a function counts as handled if the function mentions it at all, or if Kest cannot see its
body. `function log(value: unknown): void { console.log(value); }` handles nothing, and `log(save())` is not reported.

PRM004 is about `return` inside the `try`. A promise that is only started there is not reported, although the `catch` does
not see its failure: `try { result = load(new URL(text)); } catch { ... } return result;` The caller still gets the failure,
and catching only what `new URL` throws can be what is meant.

COV001 follows `import`, `export ... from`, `import("...")` and the [forms listed above](#source-that-nothing-checks), if the
path is written out where it is used. A pass with `--require-coverage` does not mean that every script that can run was
checked. COV001 does not see

- a path in a variable, or one that is put together: `import(name)`, `require("./" + name)`, `require(path.join(...))`
- a path from the directory in which the program is started: `new Worker("./x.js")`, `fork("./x.js")`
- other ways to start code: `fork`, `spawn`, `vm`, `module.require`, `require.call`, `import(new URL(...).href)`, `SharedWorker`, service
  workers, a class that extends `Worker`, and a loader that is kept in a field or an object, that is made from another place than
  the file, or that comes from `process.getBuiltinModule`
- `require("name")` for a package of the same repository
- files that run although their name is not that of JavaScript, such as `require("./x.txt")`
- what an unchecked file loads itself, and files that only a tool or `package.json` names

JavaScript in an installed package, or in another package of the repository that ships it with declarations, is taken as
published code.

A failure that is caught and dropped is not reported, as in `load().catch(() => {})`. Neither is a handler

- that can fail but need not, as in `load().catch(() => save())` or `load().catch(async () => { await save(); })`
- that throws only under a condition
- that is a method passed without its object, as in `load().catch(this.log.add)`. If `add` uses `this`, which is `undefined`
  here, the handler fails. **Look for this in review**, and write `(error) => { this.log.add(error); }`. Kest cannot tell
  these from the ones that work: the method may check `this` first, a constructor, a decorator or other code may have bound
  it, and a subclass or a test may have put another function there
- of a promise that is awaited or returned, since its failure still reaches the caller

PRM003 is about variables of one function. It says nothing about a promise

- in a property, a class field, a variable outside of the function, or one that an inner function uses
- that was passed to a function which mentions it, or whose body is not known
- in a variable that can also be empty, such as `let orders: Promise<Order[]> | undefined`
- in a list, except one that `.map(...)` returns, one that is written out (`[a(), b()]`), and one that the function fills
  with `push`. A list counts as looked at once anything else uses it
- of a type that only behaves like a promise, such as `PromiseLike` or the queries of some database libraries
- made by `new Promise(...)`, or by a function of the project, that does not show how it can fail
- that is lost because a call between its start and its `await` throws an error

It remembers the conditions that it sees. A property counts as unchanged until the function itself assigns one with that
name, so a way that only a change from outside opens is missed.

A call of an [approved function](adopting.md#4-name-functions-that-handle-their-own-failures) can still lose a failure if:

- the project replaces a function of the library's object, as in `client.refetchQueries = mine`
- the library hands back an object of the project that it got earlier, as `useQueryClient()` does with the `client` of
  `QueryClientProvider`
- the library was set up to fail, or fails because of plain text, a number or the value of an approved option

SEC001 does not see input that

- was checked in a way that Kest [cannot work out](#sec001-input-that-reaches-a-shell): in a library, a middleware or a guard, with
  `new RegExp(...)`, a `switch`, `finally`, a loop over the characters, or only `if (strict)`. **Look for this in review**
- was cleaned with `replace`, however badly, such as `replace(/"/g, '\\"')`, which leaves `$(id)` in place
- is in quotes, and was checked for some of the characters that matter but not for all. In quotes, Kest only tries texts that
  contain `$`, `&`, `'` and `"`
- goes through `slice`, `split` or `toUpperCase` after a weak check, or is a `request.url` with a weak check
- comes from an MCP resource, Fastify, Hono, Next.js, `node:net`, a queue, a file, the environment or the command line
- goes through more than two functions of the project, a library, `replace(...)`, or a class that replaces a method of another
- reaches a handler through a wrapper that is a method of a class or comes from a package, that is chosen at run time, or that
  is not one of at most three around each other
- reaches a wrapped handler, if the wrapper, or anything that may run before it for the same path, does something with the
  request that Kest cannot work out. For example, it puts the request into an object, or hands it to a function of a library
- reaches a handler in a list, as in `app.get("/", [check, show])`, or one that is registered with a path from a parameter
- is handed on from one handler to the next in `response.locals` or in a field of the request
- reaches a wrapped handler that another handler calls, or a function that declares `this` as a parameter, as in
  `function (this: unknown, request, response)`
- arrives in a NestJS DTO whose class has decorators, or in a project with global guards, pipes or interceptors of its own
- is read by a function that is passed on, from a variable that gets another value further down
- reaches a program that starts a shell by itself, or that takes it for an option, such as `git` or `tar`
- is in JavaScript that sets its handlers on `module.exports`

SEC001 and SEC002 do not see a library, or an option for it, that

- the file replaces with a function of its own while **another** file puts the real one back
- another file of the project exports, if JavaScript loads that file with `const { run } = require("./shell")`. With
  `import { run } from "./shell.js"`, a function or an object of that file is followed. **Look for this in review of
  CommonJS projects**: a command in a helper file is found only if the input is in the same file
- TypeScript loads with `const express = require("express")`. The compiler does not look for that package, and all that
  comes from it is `any`. Write `import express = require("express")`, or `import`
- is loaded under a name that is put together, with `module.require`, by a `require` that is passed on as an argument or that the
  project declares itself, as in `declare const require: any`, or, unless it is a module of Node.js, by a `createRequire` for
  another place than `import.meta.url` or `__filename`
- gets into its variable on more than one way: `isPlain ? http : https`, `try` with another library in `catch`,
  `({ exec } = require("child_process"))`, `{ exec = own } = ...`, or `...rest`
- has the same name as another one in the same function, in a second block. The compiler knows only the first of them in JavaScript,
  and reports a duplicate name

SEC002 does not see

- `tls.connect`, and libraries that are not in the list
- a setting that is computed, such as `rejectUnauthorized: !isLocal`, or that comes from a file or the environment
- `Object.assign(process.env, { ... })`, `https.globalAgent.options`, and the variable set outside of the program
- `checkServerIdentity: () => undefined`, which accepts a valid certificate of another server
- a setting that the code tests before it connects, or that it hands to a function that may look at it, as in
  `Object.assign(options, { port })`, or a connection whose certificate the code looks at itself
- an object of a class of the project that extends one of the library, as in `class Database extends Client`

These are reported although they are fine:

- SEC001 for a text that is made safe with `"'" + text.split("'").join("'\\''") + "'"`. Use `execFile`, which needs no quotes
- SEC001 and SEC002 for a function of a library that is replaced where Kest cannot be sure of it: in **another** file, by a mocking
  library, as in `sinon.stub(child_process, "exec")` or `jest.mock("child_process")`, or in a prototype other than that of
  `Client` of `pg`. The same goes for one that is replaced later, by a middleware, or with a `Proxy`. The function may have been put back, and one file must not switch the rule off for all others. If you
  need such a test, accept [the single line](adopting.md#security-rules)
- SEC001 for a named import, as in `import { execSync } from "node:child_process"`, after the file replaced the function on the
  default import and called `syncBuiltinESMExports()`
- SEC002 for a `Pool` of `pg` whose `Client.prototype.connect` is replaced. Only `new Client(...)` is recognized
- SEC002 for `createTransport` of `nodemailer` that never connects, if the file [does not show it](#sec002-connections-that-accept-any-certificate),
  for example because a parameter decides or the transport is exported
- A handler that throws only after waiting for a promise that never settles, as in `await new Promise(() => {})`. Kest
  sees this only if the type is `Promise<never>`

These are reported by design, and come up in many projects:

- Fields without a value in classes that a framework fills, such as NestJS DTOs and TypeORM entities (NUL001, or NUL003 with
  `!`). Kest cannot see that they are filled. See [NestJS](adopting.md#nestjs).
- `expect.any(...)` and similar matchers, whose type is `any` (ANY003)
- An `async` function passed to `removeEventListener`, which never calls it (PRM002)
- Middleware that returns a promise, passed to Express 4 by name, such as that of `express-jwt` (PRM002). Kest cannot see
  whether it can fail, and it is a value, so it cannot be approved as a function. Accept the lines
- `describe` and `it` of `node:test`, which return a promise (PRM001). Write `await it(...)`, or accept the line
