# Adopting on existing code

Most existing projects fail at first. You do not have to fix everything at once.

## 1. Look

```bash
kest check
```

TypeScript 7 itself rejects some older settings, such as `baseUrl` and `moduleResolution: "node"`. Fix those first. No
baseline covers them.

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
run lists the exceptions it used. An entry that is expired or matches nothing fails the build.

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
