//! Discarded promises that only look as if something took care of them. Each reported case leaves a rejection unhandled
//! when it runs in Node.js and `load` fails.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;

use common::{errors, report, scratch, write};
use kest_core::Date;
use serde_json::json;

const HEAD: &str = r"
export declare function load(id?: unknown): Promise<string>;
export declare function use(value: unknown): void;
declare const flag: boolean;
declare const process: { exit(code: number): never };
";

fn check_all(test: &str, cases: &[&str], expected: &[&str]) {
    let directory = scratch(test, &[]);
    for (index, code) in cases.iter().enumerate() {
        write(&directory, &format!("src/case{index}.ts"), &format!("{HEAD}{code}\n"));
    }
    let (_, found) = report(&directory, &["check"]);
    let mut codes: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for one in found["diagnostics"].as_array().unwrap() {
        codes.entry(one["location"]["file"].as_str().unwrap()).or_default().push(one["code"].as_str().unwrap());
    }
    let mut wrong = String::new();
    for (index, code) in cases.iter().enumerate() {
        let got = codes.remove(format!("src/case{index}.ts").as_str()).unwrap_or_default();
        if got != expected {
            writeln!(wrong, "expected {expected:?}, got {got:?}: {code}").unwrap();
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_handler_that_always_fails_is_reported() {
    check_all(
        "discarded-throws",
        &[
            "load().catch(() => { throw new Error(\"no\"); });",
            "load().catch((error: unknown) => { use(error); throw error; });",
            "load().then(use, () => { throw new Error(\"no\"); });",
            "load().catch(function () { throw new Error(\"no\"); });",
            "load().catch(async () => { await load(); throw new Error(\"no\"); });",
            "load().catch(() => Promise.reject(new Error(\"no\")));",
            "load().catch(() => { return Promise.reject(new Error(\"no\")); });",
            "load().catch(use).finally(() => { throw new Error(\"no\"); });",
            "load().catch(() => { throw new Error(\"no\"); }).finally(() => { use(1); });",
            "function fail(): never { throw new Error(\"no\"); }\nload().catch(fail);",
            "const fail = (): never => { throw new Error(\"no\"); };\nload().catch(fail);",
            "load().catch(() => { if (flag) { use(1); } throw new Error(\"no\"); });",
            "load().catch(() => { function text(): string { return \"no\"; } throw new Error(text()); });",
            "load().catch(() => { for (const one of [1, 2]) { use(one); } throw new Error(\"no\"); });",
            "load().catch(async (error: unknown) => { await load(); return Promise.reject(error); });",
            "load().then(() => { throw new Error(\"no\"); }, use);",
        ],
        &["PRM001"],
    );
}

/// Whether a method works without its object depends on what it does first, and on which method is there when the program
/// runs: one of a subclass, one that was bound, or one of an object with the same shape. Policy 0.7 judged by the text of
/// the class and reported most of the cases that work.
#[test]
fn a_method_without_its_object_is_left_alone() {
    let class = |rest: &str| format!("class Log {{ n = 0; {rest} }}\nconst log = new Log();\nload().catch(log.add);");
    let used = |rest: &str| format!("class Log {{ n = 0; add(): void {{ this.n += 1; }} }}\n{rest}");
    let cases = [
        // These work: the method does not get to `this`.
        class("add(): void { if (!this) return; this.n += 1; }"),
        class("add(): void { if (this) { this.n += 1; } }"),
        class("add(): void { use(this ? this.n : 0); }"),
        class("add(): void { try { this.n += 1; } catch { use(0); } }"),
        class("add(): void { try { this.n += 1; } finally { return; } }"),
        class("add(): void { const next = (): void => { this.n += 1; }; use(next); }"),
        class("add(): void { use(this?.n); }"),
        class("*add(): Generator<number> { yield this.n; }"),
        // These work: another function is there, or it is bound.
        used("const log = new Log();\nload().catch(log.add.bind(log));"),
        used("const log = new Log();\nload().catch(() => { log.add(); });"),
        used("const log = new Log();\nlog.add = log.add.bind(log);\nload().catch(log.add);"),
        used("const log: Log = { n: 0, add(): void { use(0); } };\nload().catch(log.add);"),
        used(
            "class Quiet extends Log { override add(): void { use(0); } }
export function run(log: Log = new Quiet()): void { load().catch(log.add); }",
        ),
        class("constructor() { this.add = this.add.bind(this); } add(): void { this.n += 1; }"),
        class("add = (error: unknown): void => { this.n += 1; use(error); };"),
        "function bound(target: typeof Log): void { use(target); }\n@bound\nclass Log { n = 0; add(): void { this.n += 1; } }
load().catch(new Log().add);"
            .to_owned(),
        "interface Log { error(value: unknown): void }
export class Service { constructor(private readonly log: Log) {} run(): void { load().catch(this.log.error); } }"
            .to_owned(),
        // These fail, and nothing reports them: a limit in `docs/rules.md`.
        class("add(): void { this.n += 1; }"),
        "export class Service { n = 0; fail(): void { this.n += 1; } run(): void { load().then(use, this.fail); } }"
            .to_owned(),
    ];
    check_all("discarded-method", &cases.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
}

#[test]
fn a_function_that_does_nothing_with_a_promise_is_reported() {
    check_all(
        "discarded-ignored",
        &[
            "function ignore(_promise: Promise<unknown>): void {}\nignore(load());",
            "function ignore(promise: unknown): void { void promise; }\nignore(load());",
            "const ignore = (_promise: Promise<unknown>): void => {};\nignore(load());",
            "function second(one: unknown, _two: unknown): void { use(one); }\nsecond(1, load());",
            "function ignore(_promise: Promise<unknown>): void {}\nignore(load().then((text) => text.length));",
            "function ignore(_promise: Promise<unknown>): void {}\nignore(new Promise((_, no) => { setTimeout(no, 1); }));\ndeclare function setTimeout(run: () => void, ms: number): void;",
        ],
        &["PRM001"],
    );
}

/// The function may do something, or it cannot be seen what it does.
#[test]
fn what_may_be_handled_is_left_alone() {
    check_all(
        "discarded-fine",
        &[
            "load().catch(use);",
            "load().catch(() => {});",
            "load().catch((error: unknown) => { if (flag) { throw error; } });",
            "load().catch((error: unknown) => { if (flag) { return; } throw error; });",
            "load().catch(() => { process.exit(1); });",
            "load().catch(() => { if (flag) { process.exit(1); } throw new Error(\"once\"); });",
            "load().catch(() => { while (flag) { use(1); } throw new Error(\"later\"); });",
            // What does not end never gets to the `throw`.
            "declare const queue: AsyncIterable<string>;\nload().catch(async () => { for await (const one of queue) { use(one); } throw new Error(\"closed\"); });",
            "declare function ids(): Iterable<number>;\nload().catch(() => { for (const id of ids()) { use(id); } throw new Error(\"no\"); });",
            "declare function end(): Promise<never>;\nload().catch(async () => { await end(); throw new Error(\"no\"); });",
            "load().catch(() => { throw process.exit(1); });",
            "load().catch(() => Promise.reject(process.exit(1)));",
            // Never called: the promise can only fail.
            "Promise.reject(new Error(\"a\")).then(() => { throw new Error(\"no\"); }, use);",
            "load().catch(() => { throw new Error(\"no\"); }).catch(use);",
            "load().catch(() => { try { throw new Error(\"no\"); } catch (error) { use(error); } });",
            "load().catch(() => () => { throw new Error(\"no\"); });",
            "Promise.resolve(1).then(use, () => { throw new Error(\"never\"); });",
            // A generator only starts when it is asked for a value.
            "load().catch(function* () { throw new Error(\"no\"); });",
            // What a property holds can change.
            "const log = { fail(): void { throw new Error(\"no\"); } };\nlog.fail = (): void => {};\nload().catch(log.fail);",
            // Not a promise.
            "declare const query: { catch(run: () => void): void };\nquery.catch(() => { throw new Error(\"no\"); });",
            // Functions that do something with the promise, or may.
            "export declare function handle(promise: Promise<unknown>): void;\nhandle(load());",
            "function handle(promise: Promise<unknown>): void { promise.catch(use); }\nhandle(load());",
            "function handle(..._all: Promise<unknown>[]): void { use(_all); }\nhandle(load());",
            "function handle(_promise: Promise<unknown>): void { use(arguments[0]); }\nhandle(load());",
            "function handle({ length }: string, two: Promise<unknown>): void { use(length); two.catch(use); }\nhandle(\"\", load());",
            "function handle(this: void, promise: Promise<unknown>): void { promise.catch(use); }\nhandle(load());",
            "function ignore(_promise: Promise<unknown>): void {}\nignore(load().catch(use));",
            "function ignore(_promise: Promise<unknown>): void {}\nignore(Promise.resolve(1));",
            "function ignore(_value: unknown): void {}\nasync function run(): Promise<void> { ignore(await load()); }\nrun().catch(use);",
        ],
        &[],
    );
}

/// Limits, so that a change of them is noticed. `docs/rules.md` lists them.
#[test]
fn what_is_not_proof_is_left_alone() {
    check_all(
        "discarded-limits",
        &[
            "load().catch(() => load());",
            "load().catch(async () => { await load(); });",
            "async function save(): Promise<void> { await load(); }\nload().catch(save);",
        ],
        &[],
    );
}

#[test]
fn the_message_tells_what_is_wrong_and_an_exception_accepts_it() {
    let code = "function ignore(_promise: Promise<unknown>): void {}\n\
                load(1).catch((error: unknown) => Promise.reject(error));\n\
                load(2).catch(() => { throw new Error(\"no\"); });\nignore(load(3));\n";
    let directory = scratch("discarded-messages", &[("src/index.ts", &format!("{HEAD}{code}"))]);
    let (exit, found) = report(&directory, &["build"]);
    assert_eq!((exit, errors(&found)), (1, vec!["PRM001"; 3]), "{found:#}");
    assert!(!directory.join("dist").exists());
    let messages: Vec<&str> =
        found["diagnostics"].as_array().unwrap().iter().map(|one| one["message"].as_str().unwrap()).collect();
    for (message, part) in messages.iter().zip([
        "this handler always fails, so nothing handles the rejection",
        "this handler always fails, so nothing handles the rejection",
        "the promise from `load` is passed to `ignore`, which does nothing with it",
    ]) {
        assert!(message.contains(part), "{message}");
    }
    let entry = json!({
        "rule": "PRM001", "file": "src/index.ts", "fingerprint": found["diagnostics"][1]["fingerprint"], "count": 1,
        "reason": "ends the process on purpose", "owner": "platform team",
        "expires": Date::today().plus_days(100).to_string(),
    });
    write(&directory, "strict-exceptions.json", &json!({ "version": 1, "exceptions": [entry] }).to_string());
    assert_eq!(errors(&report(&directory, &["check"]).1), ["PRM001", "PRM001"]);
    // An exception that the trusted copy does not have counts for nothing.
    scratch("discarded-messages-trusted", &[]);
    let (_, trusted) = report(&directory, &["check", "--trusted", "../discarded-messages-trusted"]);
    assert!(errors(&trusted).contains(&"EXC004"), "{trusted:#}");
}

/// Many uses of one large handler, and a long chain, stay cheap and complete.
#[test]
fn large_sources_are_looked_at_in_full() {
    let mut large = "function fail(): never {\n".to_owned();
    for n in 0..2000 {
        writeln!(large, "  use({n});").unwrap();
    }
    large.push_str("  throw new Error(\"no\");\n}\n");
    large.push_str(&"load().catch(fail);\n".repeat(2000));
    let chain = format!("load().catch(() => {{ throw new Error(\"no\"); }}){};", ".finally(() => {})".repeat(300));
    let source = format!("{HEAD}{large}{chain}\n");
    let directory = scratch("discarded-large", &[("src/index.ts", &source)]);
    let (_, found) = report(&directory, &["check"]);
    let summary = &found["summary"];
    assert_eq!((&found["status"], &summary["errors"]), (&"failed".into(), &2001.into()), "{summary:#}");
}
