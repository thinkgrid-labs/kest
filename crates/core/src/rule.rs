//! The mandatory rules and their stable codes.

use serde::Serialize;

use crate::diagnostic::Severity;

/// A mandatory rule. Codes and names are stable: they are never reused or renumbered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Rule {
    /// `any` written in source.
    ExplicitAny,
    /// A declaration the compiler had to type as `any`.
    ImplicitAny,
    /// An `any` value flowing into typed code.
    UnsafeAny,
    /// A value used without ruling out `null` or `undefined`.
    NullSafety,
    /// `value!`.
    NonNullAssertion,
    /// `let x!: T` or `field!: T`.
    DefiniteAssignment,
    /// `value as T` that the compiler cannot verify.
    UncheckedAssertion,
    /// `@ts-ignore` or `@ts-expect-error`.
    LineSuppression,
    /// `@ts-nocheck`.
    FileSuppression,
    /// A promise nobody handles.
    UnhandledPromise,
    /// A promise where a plain value or a synchronous callback is expected.
    MisusedPromise,
    /// A promise in a variable that gets no handler in time.
    UnguardedPromise,
    /// A promise returned past the `catch` or `finally` around it.
    EscapingPromise,
    /// Code that can never run.
    UnreachableCode,
    /// A `case` that falls into the next one.
    Fallthrough,
    /// A function that returns a value on some paths only.
    ReturnPath,
    /// Any other error from the TypeScript compiler.
    CompilerError,
    /// A project setting that tries to weaken the policy.
    WeakenedSetting,
    /// A project setting that has no effect here.
    IgnoredSetting,
    /// A project the toolchain cannot verify as configured.
    UnsupportedProject,
    /// TypeScript that no checked project includes.
    UncoveredSource,
    /// An exception or baseline that cannot be read or is not specific enough.
    MalformedException,
    /// An exception past its date.
    ExpiredException,
    /// An exception for more violations than exist.
    UnusedException,
    /// An exception that the trusted copy does not contain.
    UnauthorizedException,
    /// A type test that does not hold.
    TypeTest,
    /// Input from outside the program in a command line that a shell reads.
    ShellInjection,
    /// A connection that accepts any certificate.
    UnverifiedTls,
}

/// Which mechanism may accept a violation of a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Acceptance {
    /// None: it must be fixed.
    Never,
    /// A migration baseline only.
    BaselineOnly,
    /// A controlled exception or a migration baseline.
    Exception,
}

impl Rule {
    /// Every rule, in code order within each family.
    pub const ALL: [Self; 28] = [
        Self::ExplicitAny,
        Self::ImplicitAny,
        Self::UnsafeAny,
        Self::NullSafety,
        Self::NonNullAssertion,
        Self::DefiniteAssignment,
        Self::UncheckedAssertion,
        Self::LineSuppression,
        Self::FileSuppression,
        Self::UnhandledPromise,
        Self::MisusedPromise,
        Self::UnguardedPromise,
        Self::EscapingPromise,
        Self::UnreachableCode,
        Self::Fallthrough,
        Self::ReturnPath,
        Self::CompilerError,
        Self::WeakenedSetting,
        Self::UnsupportedProject,
        Self::IgnoredSetting,
        Self::UncoveredSource,
        Self::MalformedException,
        Self::ExpiredException,
        Self::UnusedException,
        Self::UnauthorizedException,
        Self::TypeTest,
        Self::ShellInjection,
        Self::UnverifiedTls,
    ];

    /// The rule with a stable code.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.code() == code)
    }

    /// Which mechanism may accept a violation. For the errors of the compiler itself a baseline is limited further:
    /// see [`crate::exceptions`].
    #[must_use]
    pub const fn acceptance(self) -> Acceptance {
        match self {
            Self::ExplicitAny
            | Self::UnsafeAny
            | Self::NonNullAssertion
            | Self::DefiniteAssignment
            | Self::UncheckedAssertion
            | Self::UnhandledPromise
            | Self::MisusedPromise
            | Self::UnguardedPromise
            | Self::EscapingPromise
            | Self::ShellInjection
            | Self::UnverifiedTls
            | Self::UncoveredSource => Acceptance::Exception,
            Self::ImplicitAny
            | Self::NullSafety
            | Self::LineSuppression
            | Self::FileSuppression
            | Self::UnreachableCode
            | Self::Fallthrough
            | Self::ReturnPath
            | Self::CompilerError => Acceptance::BaselineOnly,
            Self::WeakenedSetting
            | Self::IgnoredSetting
            | Self::UnsupportedProject
            | Self::MalformedException
            | Self::ExpiredException
            | Self::UnusedException
            | Self::UnauthorizedException
            | Self::TypeTest => Acceptance::Never,
        }
    }

    /// The stable code. It names the family, not the project, so renaming the tool changes no code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ExplicitAny => "ANY001",
            Self::ImplicitAny => "ANY002",
            Self::UnsafeAny => "ANY003",
            Self::NullSafety => "NUL001",
            Self::NonNullAssertion => "NUL002",
            Self::DefiniteAssignment => "NUL003",
            Self::UncheckedAssertion => "CST001",
            Self::LineSuppression => "SUP001",
            Self::FileSuppression => "SUP002",
            Self::UnhandledPromise => "PRM001",
            Self::MisusedPromise => "PRM002",
            Self::UnguardedPromise => "PRM003",
            Self::EscapingPromise => "PRM004",
            Self::UnreachableCode => "FLW001",
            Self::Fallthrough => "FLW002",
            Self::ReturnPath => "RET001",
            Self::CompilerError => "TSC001",
            Self::WeakenedSetting => "CFG001",
            Self::UnsupportedProject => "CFG002",
            Self::IgnoredSetting => "CFG003",
            Self::UncoveredSource => "COV001",
            Self::MalformedException => "EXC001",
            Self::ExpiredException => "EXC002",
            Self::UnusedException => "EXC003",
            Self::UnauthorizedException => "EXC004",
            Self::TypeTest => "TST001",
            Self::ShellInjection => "SEC001",
            Self::UnverifiedTls => "SEC002",
        }
    }

    /// The stable readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ExplicitAny => "explicit-any",
            Self::ImplicitAny => "implicit-any",
            Self::UnsafeAny => "unsafe-any",
            Self::NullSafety => "null-safety",
            Self::NonNullAssertion => "non-null-assertion",
            Self::DefiniteAssignment => "definite-assignment-assertion",
            Self::UncheckedAssertion => "unchecked-assertion",
            Self::LineSuppression => "line-suppression",
            Self::FileSuppression => "file-suppression",
            Self::UnhandledPromise => "unhandled-promise",
            Self::MisusedPromise => "misused-promise",
            Self::UnguardedPromise => "unguarded-promise",
            Self::EscapingPromise => "escaping-promise",
            Self::UnreachableCode => "unreachable-code",
            Self::Fallthrough => "switch-fallthrough",
            Self::ReturnPath => "return-path",
            Self::CompilerError => "compiler-error",
            Self::WeakenedSetting => "weakened-setting",
            Self::UnsupportedProject => "unsupported-project",
            Self::IgnoredSetting => "ignored-setting",
            Self::UncoveredSource => "uncovered-source",
            Self::MalformedException => "malformed-exception",
            Self::ExpiredException => "expired-exception",
            Self::UnusedException => "unused-exception",
            Self::UnauthorizedException => "unauthorized-exception",
            Self::TypeTest => "type-test",
            Self::ShellInjection => "shell-injection",
            Self::UnverifiedTls => "unverified-tls",
        }
    }

    /// Whether a violation fails the check.
    #[must_use]
    pub const fn severity(self) -> Severity {
        match self {
            // The setting has no effect, so the code is still held to the full policy.
            Self::WeakenedSetting | Self::IgnoredSetting => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// Why the rule exists.
    #[must_use]
    pub const fn explanation(self) -> &'static str {
        match self {
            Self::ExplicitAny => "`any` turns type checking off for the value and for everything computed from it.",
            Self::ImplicitAny => {
                "The compiler found no type here and fell back to `any`, so mistakes in its use go unreported."
            }
            Self::UnsafeAny => {
                "The value is `any`, often from a library or `JSON.parse`. Used without a check, it carries unverified \
                 data into code that looks typed."
            }
            Self::NullSafety => {
                "The value can be `null`, `undefined` or unassigned here, which fails at run time when it is used."
            }
            Self::NonNullAssertion => "`!` removes `null` and `undefined` from the type without checking the value.",
            Self::DefiniteAssignment => {
                "`!` on a declaration claims it is assigned before use, and the compiler stops checking that it is."
            }
            Self::UncheckedAssertion => {
                "The assertion claims a narrower type than the compiler can prove. If the claim is wrong, nothing \
                 reports it."
            }
            Self::LineSuppression => {
                "The directive hides every compiler error on the next line, including ones added later."
            }
            Self::FileSuppression => "The directive turns off type checking for the whole file.",
            Self::UnhandledPromise => {
                "If this promise rejects, the error is lost or ends the process, and later code runs before it settles."
            }
            Self::MisusedPromise => {
                "The code here expects a plain value or a callback that finishes synchronously. A promise is always \
                 truthy, and its rejection has no handler."
            }
            Self::UnguardedPromise => {
                "If the promise is rejected before anything handles it, Node.js ends the process, even if it is awaited \
                 later inside a `try`. A browser reports an unhandled rejection."
            }
            Self::EscapingPromise => {
                "`return` without `await` hands the promise to the caller. If it is rejected, the `catch` around it does \
                 not run, and `finally` runs before the work is done."
            }
            Self::UnreachableCode => "This code can never run, so the program does not do what it appears to do.",
            Self::Fallthrough => {
                "Control continues into the next `case`, which is usually a missing `break` or `return`."
            }
            Self::ReturnPath => "Some paths through the function end without returning the value callers expect.",
            Self::CompilerError => "The TypeScript compiler rejected the program.",
            Self::WeakenedSetting => {
                "Mandatory rules cannot be turned off from project configuration, so the setting was overridden."
            }
            Self::UnsupportedProject => {
                "The project cannot be verified as configured. Reporting success would be misleading."
            }
            Self::IgnoredSetting => "The setting does nothing here. Someone may rely on it by mistake.",
            Self::UncoveredSource => {
                "No checked project includes this source, so nothing is known about it, and a bundler may still ship it."
            }
            Self::MalformedException => {
                "An exception must name one violation, a reason, an owner and an end date. This one is not applied."
            }
            Self::ExpiredException => "The agreed time for fixing the violation has passed.",
            Self::UnusedException => {
                "The violation is gone or has changed. A leftover entry would let a new one in unnoticed."
            }
            Self::UnauthorizedException => {
                "The trusted copy of the file does not contain this entry, so nobody with authority has approved it."
            }
            Self::TypeTest => {
                "A type test proves that wrong code is rejected. It proves nothing when the expected error is missing."
            }
            Self::ShellInjection => {
                "Input from outside the program becomes part of a command line that a shell reads. Characters such as `;`, \
                 `|` or `$(...)` in it start other commands, with the rights of this program."
            }
            Self::UnverifiedTls => {
                "The connection accepts any certificate. It is still encrypted, but not known to reach the right server, so \
                 someone on the network can read and change what is sent."
            }
        }
    }

    /// How to fix a violation without weakening the check.
    #[must_use]
    pub const fn remediation(self) -> &'static str {
        match self {
            Self::ExplicitAny => {
                "Write the real type. If it is not known, use `unknown` and narrow it; for a generic function \
                 constraint use `(...args: never[]) => unknown`."
            }
            Self::ImplicitAny => "Add a type annotation, or install the type declarations of the untyped module.",
            Self::UnsafeAny => {
                "Assign the value to a variable declared `unknown`, then narrow it with a type guard or a schema \
                 validator before using it."
            }
            Self::NullSafety => {
                "Handle the empty case: check for it, return early, use `?.` or `??`, or assign a value first."
            }
            Self::NonNullAssertion => {
                "Check the value and handle the empty case, for example `if (value === undefined) { throw ... }`."
            }
            Self::DefiniteAssignment => {
                "Initialize it where it is declared or in the constructor, or add `undefined` to its type."
            }
            Self::UncheckedAssertion => {
                "Narrow the value with a type guard or a schema validator, or use `satisfies` to check it against the \
                 type."
            }
            Self::LineSuppression | Self::FileSuppression => {
                "Remove the directive and fix the errors reported underneath it."
            }
            Self::UnhandledPromise => {
                "`await` it, return it, or attach a rejection handler with `.catch(...)`. `void` does not handle a \
                 rejection, and neither does a handler that always fails. If the handler is a method, call it on its \
                 object, as in `(error) => { log.add(error); }`. Kest does not check that."
            }
            Self::MisusedPromise => {
                "`await` the promise before testing it. For a callback or event handler, pass a synchronous function \
                 that handles the rejection, as in `() => { save().catch(report); }`."
            }
            Self::UnguardedPromise => {
                "Wait for both together, as in `await Promise.all([a(), b()])`, or start this one only where it is \
                 awaited. If some paths do not need it, start it after they have left."
            }
            Self::EscapingPromise => {
                "Write `return await ...`. The `catch` then sees the failure for the first time, so check that it only \
                 accepts what you expect."
            }
            Self::UnreachableCode => "Delete the code, or correct the condition or early exit before it.",
            Self::Fallthrough => {
                "End the case with `break`, `return` or `throw`. To share a body, stack the empty `case` labels."
            }
            Self::ReturnPath => "Return a value, or throw, on every path.",
            Self::CompilerError => "Fix the type error at its cause. Do not cast or suppress it.",
            Self::WeakenedSetting => "Remove the setting so that editors and `tsc` report what this tool reports.",
            Self::UnsupportedProject => "Change the project as the message describes, then run the command again.",
            Self::IgnoredSetting => "Remove the setting.",
            Self::UncoveredSource => {
                "Add the file to the `include` of a checked `tsconfig.json`, reference the project it belongs to, or \
                 delete it. JavaScript also needs `allowJs`."
            }
            Self::MalformedException => "Correct the entry as the message describes.",
            Self::ExpiredException => {
                "Fix the violation and delete the entry. Extending the date needs the approval of the entry's owner."
            }
            Self::UnusedException => "Delete the entry or lower its count. For a baseline, run `baseline --shrink`.",
            Self::UnauthorizedException => {
                "Fix the violation instead, or ask the owners of the policy files to approve the entry first."
            }
            Self::TypeTest => {
                "Write the code TypeScript reports, as in `// @ts-expect-error TS2345`, directly above the wrong line, \
                 or delete the test."
            }
            Self::ShellInjection => {
                "Start the program without a shell: `execFile` or `spawn` with a list of arguments, and without the `shell` \
                 option. Put `--` before an argument that could begin with `-`. Where a shell is needed, accept only values \
                 from a fixed list, or test the whole text, as `/^[a-z0-9-]+$/` does, and leave if it fails. Checks of the \
                 beginning, the end, the length or single words let commands through, and so do quotes around the input."
            }
            Self::UnverifiedTls => {
                "Remove the setting. To reach a server with a certificate of your own, pass the certificate of its authority \
                 as `ca`, or name its file in `NODE_EXTRA_CA_CERTS`. If one connection of a test needs it, ask for an \
                 exception for that place."
            }
        }
    }

    /// Code that breaks the rule, and the same code written correctly. Absent for rules about the project.
    #[must_use]
    pub const fn example(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::ExplicitAny => (
                "function wrap<F extends (...args: any[]) => any>(run: F): F { return run; }",
                "function wrap<F extends (...args: never[]) => unknown>(run: F): F { return run; }",
            ),
            Self::ImplicitAny => ("function size(items) { return items.length; }", {
                "function size(items: readonly unknown[]): number { return items.length; }"
            }),
            Self::UnsafeAny => (
                "const port: number = JSON.parse(text).port;",
                "const data: unknown = JSON.parse(text);\nif (!isConfig(data)) { throw new Error(\"invalid config\"); }\n\
                 const port: number = data.port;",
            ),
            Self::NullSafety => {
                ("const size: number = names[0].length;", "const size: number = names[0]?.length ?? 0;")
            }
            Self::NonNullAssertion => (
                "const user = users.get(id)!;",
                "const user = users.get(id);\nif (user === undefined) { throw new Error(`no user ${id}`); }",
            ),
            Self::DefiniteAssignment => {
                ("class Page { title!: string; }", "class Page { constructor(readonly title: string) {} }")
            }
            Self::UncheckedAssertion => (
                "const user = data as User;",
                "function isUser(value: unknown): value is User {\n  return typeof value === \"object\" && value !== null \
                 && \"name\" in value && typeof value.name === \"string\";\n}\n\
                 if (!isUser(data)) { throw new Error(\"not a user\"); }\nconst user = data;",
            ),
            Self::LineSuppression => {
                ("// @ts-ignore\nconst total: number = \"3\";", "const total: number = Number(\"3\");")
            }
            Self::UnhandledPromise => ("void save();", "save().catch(report);"),
            Self::MisusedPromise => (
                "<button onClick={async () => { await save(); }} />",
                "<button onClick={() => { save().catch(report); }} />",
            ),
            Self::UnguardedPromise => (
                "async function both(): Promise<void> {\n  const first = save();\n  await save();\n  await first;\n}",
                "async function both(): Promise<void> {\n  await Promise.all([save(), save()]);\n}",
            ),
            Self::EscapingPromise => (
                "async function attempt(): Promise<void> {\n  try { return save(); } catch (error) { report(error); }\n}",
                "async function attempt(): Promise<void> {\n  try { return await save(); } catch (error) { report(error); }\n}",
            ),
            Self::Fallthrough => (
                "case \"a\":\n  start();\ncase \"b\":\n  stop();",
                "case \"a\":\n  start();\n  break;\ncase \"b\":\n  stop();\n  break;",
            ),
            Self::ReturnPath => (
                "function sign(n: number): string { if (n < 0) { return \"-\"; } }",
                "function sign(n: number): string { return n < 0 ? \"-\" : \"+\"; }",
            ),
            Self::TypeTest => {
                ("// @ts-expect-error\nparse(42);", "// @ts-expect-error TS2345: only text can be parsed\nparse(42);")
            }
            Self::ShellInjection => (
                "server.tool(\"ping\", { host: z.string() }, async ({ host }) => {\n  const { stdout } = await \
                 execAsync(`ping -c 1 ${host}`);\n  return { content: [{ type: \"text\", text: stdout }] };\n});",
                "server.tool(\"ping\", { host: z.string() }, async ({ host }) => {\n  const { stdout } = await \
                 execFileAsync(\"ping\", [\"-c\", \"1\", \"--\", host]);\n  return { content: [{ type: \"text\", text: stdout \
                 }] };\n});",
            ),
            Self::UnverifiedTls => (
                "https.get({ host, rejectUnauthorized: false }, read);",
                "https.get({ host, ca: await readFile(\"company-ca.pem\") }, read);",
            ),
            Self::FileSuppression
            | Self::UnreachableCode
            | Self::CompilerError
            | Self::WeakenedSetting
            | Self::IgnoredSetting
            | Self::UnsupportedProject
            | Self::UncoveredSource
            | Self::MalformedException
            | Self::ExpiredException
            | Self::UnusedException
            | Self::UnauthorizedException => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn codes_and_names_are_unique() {
        let codes: BTreeSet<_> = Rule::ALL.iter().map(|rule| rule.code()).collect();
        let names: BTreeSet<_> = Rule::ALL.iter().map(|rule| rule.name()).collect();
        assert_eq!((codes.len(), names.len()), (Rule::ALL.len(), Rule::ALL.len()));
    }

    #[test]
    fn only_settings_without_effect_are_not_errors() {
        let warnings: Vec<_> = Rule::ALL.into_iter().filter(|rule| rule.severity() != Severity::Error).collect();
        assert_eq!(warnings, [Rule::WeakenedSetting, Rule::IgnoredSetting]);
    }

    #[test]
    fn codes_are_found_exactly() {
        for rule in Rule::ALL {
            assert_eq!(Rule::from_code(rule.code()), Some(rule));
        }
        assert_eq!(Rule::from_code("any001"), None);
    }
}
