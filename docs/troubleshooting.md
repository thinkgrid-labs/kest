# Troubleshooting

`kest explain <code>` describes any code in a report, also TypeScript's own.

## Installing and starting

| Message | What to do |
|---|---|
| The package `@kest-sh/...` is not installed | Install without `--omit=optional` or `--no-optional`. If `node_modules` was copied from another system, such as into a container, delete it and install there |
| `@kest-sh/...` is version ..., but `@kest-sh/cli` is ... | Delete `node_modules` and install again |
| There is no program for ... | The platform is not [supported](installation.md#supported-systems) |
| No project configuration | Kest looks only in the current directory, not above it. Go to the project, name it with `-p`, or write a first one with `kest init` |
| macOS or Windows refuses to start a downloaded program | See [Without Node.js](installation.md#without-nodejs) |
| `kest: command not found` | Use a script in `package.json`, or `npx @kest-sh/cli`. Not `npx kest`, which can be [another package](installation.md#the-name-on-npm) |

## Before the first baseline

A baseline does not cover errors that your project already had. These are the usual ones after a change to TypeScript 7:

| Error | Reason | What to do |
|---|---|---|
| TS5102, TS5108 about `baseUrl`, `moduleResolution` or `target` | TypeScript 7 removed the setting | Use `"moduleResolution": "bundler"` or `"nodenext"`. Write `paths` relative to the config, as in `"@/*": ["./src/*"]` |
| TS5011 about `rootDir` | TypeScript 7 no longer guesses it | Set `rootDir`, for example to `"./src"` |
| TS2882 `Cannot find module or type declarations for side-effect import` | Nothing describes the imported file | For stylesheets, add a `.d.ts` file with `declare module "*.css";` |
| TS2307 `Cannot find module` | Packages are not installed, or a generated file is missing | Run your package manager and the step that generates it, such as `prisma generate` or `next typegen` |
| TS2307 for a package of the same repository | Its declarations are not built | Build it first, or make it a [project reference](https://www.typescriptlang.org/docs/handbook/project-references.html). Kest checks references itself |

While one of the errors about settings stands, the other checks do not run and the exit code is 3. No baseline can be written
until they are fixed.

If a config extends another one that has a removed setting, `null` takes it out: `"baseUrl": null`.

## Reports

**COV001 for JavaScript that has a declaration.** The declaration describes the file, and nothing compares the two. Turn it
into TypeScript, or set `allowJs` so that it is checked. Until then, accept it in `strict-exceptions.json`.

**COV001 for a script behind `require(...)` or `new Worker(...)`.** Since policy 0.13, Kest looks for the file. Add it to `include`, with
`allowJs` if it is JavaScript. If a worker needs other settings, give it a `tsconfig.json` of its own and name that in
`references` of the root config. Without `--require-coverage` it is a warning.

**PRM001 although there is a `.catch`.** The handler always throws, so nothing handles the rejection. That includes
a handler that logs the error and throws it again. To end the process, call `process.exit(1)`.

**Hundreds of ANY003 and a few compiler errors.** Fix the compiler errors. A type that cannot be resolved behaves as `any`
everywhere it is used.

**`tsc` accepts what Kest reports as TSC001 or NUL001.** Kest always checks with `strict`, `noImplicitReturns`,
`noFallthroughCasesInSwitch` and `noUncheckedIndexedAccess`. Set them in your `tsconfig.json`, and your editor shows the
same.

**A setting is ignored (CFG001).** It would weaken a rule. Remove it.

**SEC001 although the input is checked.** If the message ends with "the checks before it let ... through", try that text: it
passes the check and starts a command. Often `^` and `$` are missing, or only the beginning or the length is checked. Test the
whole text, as `/^[a-z0-9.-]+$/` does. Otherwise the check has to be in sight: on the same value, before the shell starts, and
on the same way through the function. Better, start the program [without a shell](rules.md#sec001-input-that-reaches-a-shell).

**SEC002 in a test.** Pass the test certificate as `ca`. If that is not possible, accept the line; see
[adopting](adopting.md#security-rules).

**COV001 for a file I do not want to check.** Delete it, move it out of the project, or accept it in
`strict-exceptions.json`. See [what is looked at](rules.md#source-that-nothing-checks).

**An approved function is still reported.** See [When a call is still reported](adopting.md#when-a-call-is-still-reported).

## Exceptions and baselines

| Code | Usual reason |
|---|---|
| EXC001 | A field is missing or too short, the path is absolute, or the date is more than a year away |
| EXC002 | The date has passed. Fix the violation, or ask the owner for a new date |
| EXC003 | The violation is fixed or its line was edited. Delete the entry; for a baseline run `kest baseline --shrink` |
| EXC004 | The approved copy does not have the entry. An owner has to add it there |

## No verdict (exit code 3)

A check did not finish, so nobody knows whether there are more violations. Those that were found are listed as usual. Each
line that starts with `incomplete:` names the project, the check and the reason.

| Message | What to do |
|---|---|
| Not run, because the errors that were found before have to be fixed first | Fix the errors in the report, then run again. After an error in the syntax or in the settings, such as TS5102, the later checks do not run |
| No project was analyzed, or the project was not loaded | Fix the references or the configuration that the report names |
| Not analyzed, because a project that it references could not be analyzed | Fix that project first |
| A file or directory cannot be read | Give Kest the right to read it, or move it out of the project |
| Cannot write `dist` or `.kest`: it is a symbolic link | Kest does not write through links, because a project can bring one that leads anywhere. Delete the link, or write in `outDir` where it leads |
| The compiler did not say that it finished this | A fault in Kest. Please open an issue |
| Time limit | Raise `--timeout`, in seconds. The default is 600 |
| A function is too large to follow its promises | Split the function that the message names. No option raises this limit |
| The file is too large or too deeply nested to follow the values in it | Split the file that the message names, or move the code that starts programs or opens connections to a file of its own. No option raises this limit |
| There are more than 50000 findings | A project reports at most 50,000: first what the security rules (SEC) found, then the others by file name. Fix the SEC ones, then the most frequent, or start with a smaller project. No baseline can be made before that. No option raises this limit. If `security` is also listed as incomplete, there can be more SEC violations than the report has |
| Memory limit | Raise `--memory`, in MiB for each project. The default is 4096. Splitting a project with references lowers it |
| The built-in policy is not the expected one | Kest was updated, or another version is installed. Compare `kest --version`, then update `--expect-policy` or install the right version |
| A file changed during the run | Something writes to the project, such as a watcher or a formatter. Run again |

Exit code 3 is never a pass. If the compiler crashes, please open an issue with the message.
