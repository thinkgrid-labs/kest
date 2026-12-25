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
| FLW001 | Code that cannot run | Baseline |
| FLW002 | A `case` that falls through | Baseline |
| RET001 | A path that returns nothing | Baseline |
| TSC001 | Any other error of the TypeScript compiler | Baseline, only if the project did not have it before |

Errors under a removed `@ts-ignore` are reported too, so one directive can lead to two reports.

## Project

These can never be accepted, except COV001.

| Code | Reports |
|---|---|
| CFG001 (warning) | A setting that would weaken a rule. It is overridden |
| CFG002 | A project that cannot be verified as configured |
| CFG003 (warning) | A setting that does nothing here |
| COV001 | Source that no checked project includes. A warning, or an error with `--require-coverage` |
| EXC001 - EXC004 | An exception that is malformed, expired, unused or not approved |
| TST001 | A type test whose expected error is missing |

## Locked compiler settings

`strict` and every setting it contains, `noImplicitReturns`, `noFallthroughCasesInSwitch` and `noUncheckedIndexedAccess`
are on. `allowUnreachableCode` and `noCheck` are off. JavaScript is type-checked if the project includes it. All other
settings are the project's choice.

## Known gaps

The tool does not make TypeScript sound. Type guards (`value is User`) and installed declaration files are believed.

A call of an [approved function](adopting.md#4-name-functions-that-handle-their-own-failures) can still lose a failure if:

- the project replaces a function of the library's object, as in `client.refetchQueries = mine`
- the library hands back an object of the project that it got earlier, as `useQueryClient()` does with the `client` of
  `QueryClientProvider`
- the library was set up to fail, or fails because of plain text, a number or the value of an approved option

These patterns are missed because of the compiler version in use:

- `async [Symbol.dispose]()` where a synchronous one is expected
- An assignment as a condition, `if (p = load())`, where `p` is a promise
- `Set<any>` returned where an intersection of function types is expected

These are reported although they are fine:

- `(promise.catch)(handler)`, with the parentheses
- `promise[name](async () => ...)` where `name` is `"finally"`
- An async callback for a function with several overloads, one of which accepts a promise
- `any` passed to a rest parameter whose type is a union of tuples of `unknown`
- A skipped element of type `any` in `const [, second] = row`
- A spread tuple that contains a value whose type could not be resolved
- `import.defer(...)`
