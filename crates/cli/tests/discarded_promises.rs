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
        ],
        &["PRM001"],
    );
}

#[test]
fn a_method_without_its_object_is_reported() {
    let class = |rest: &str| format!("class Log {{ n = 0; {rest} }}\nconst log = new Log();\nload().catch(log.add);");
    let bad = [
        class("add(error: unknown): void { this.n += 1; use(error); }"),
        class("add(error: unknown): void { const next = (): void => { this.n += 1; }; next(); use(error); }"),
        class("m = 1; constructor() { this.m = 2; } add(): void { this.n = this.m; }"),
        "class Log { n = 0; add(): void { this.n += 1; } }
export class Service { private readonly log = new Log(); run(): void { load().catch(this.log.add); } }"
            .to_owned(),
        "export class Service { n = 0; fail(): void { this.n += 1; } run(): void { load().then(use, this.fail); } }"
            .to_owned(),
    ];
    check_all("discarded-unbound", &bad.iter().map(String::as_str).collect::<Vec<_>>(), &["PRM001"]);
    let good = [
        class("add(error: unknown): void { use(error); }"),
        class("add = (error: unknown): void => { this.n += 1; use(error); };"),
        class("constructor() { this.add = this.add.bind(this); } add(): void { this.n += 1; }"),
        class(
            "constructor() { for (const key of [\"add\"] as const) { this[key] = this[key].bind(this); } } add(): void { this.n += 1; }",
        ),
        class("constructor() { bindAll(this); } add(): void { this.n += 1; }")
            + "\nfunction bindAll(object: Log): void { object.add = object.add.bind(object); }",
        class("add(): void { function inner(this: { x: number }): number { return this.x; } use(inner); }"),
        // Another class may bind it.
        "class Base { constructor() { use(this); } }
class Log extends Base { n = 0; add(): void { this.n += 1; } }
load().catch(new Log().add);"
            .to_owned(),
        // Not known what stands behind an interface.
        "interface Log { error(value: unknown): void }
export class Service { constructor(private readonly log: Log) {} run(): void { load().catch(this.log.error); } }"
            .to_owned(),
        "load().catch(console.error);".to_owned(),
        "class Log { n = 0; add(): void { this.n += 1; } }
const log = new Log();
load().catch(log.add.bind(log));
load().catch(() => { log.add(); });"
            .to_owned(),
    ];
    let good: Vec<String> = good.iter().map(|code| code.replace("load()", "load(1)")).collect();
    let head = "interface Console { error(value: unknown): void }\ndeclare const console: Console;\n";
    let good: Vec<String> = good.iter().map(|code| format!("{head}{code}")).collect();
    check_all("discarded-bound", &good.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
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
            "class Log { n = 0; add(): void { this.n += 1; } }\nconst add = new Log().add;\nload().catch(add);",
        ],
        &[],
    );
}

#[test]
fn the_message_tells_what_is_wrong_and_an_exception_accepts_it() {
    let code = "class Log { n = 0; add(): void { this.n += 1; } }\nconst log = new Log();\n\
                function ignore(_promise: Promise<unknown>): void {}\nload(1).catch(log.add);\n\
                load(2).catch(() => { throw new Error(\"no\"); });\nignore(load(3));\n";
    let directory = scratch("discarded-messages", &[("src/index.ts", &format!("{HEAD}{code}"))]);
    let (exit, found) = report(&directory, &["build"]);
    assert_eq!((exit, errors(&found)), (1, vec!["PRM001"; 3]), "{found:#}");
    assert!(!directory.join("dist").exists());
    let messages: Vec<&str> =
        found["diagnostics"].as_array().unwrap().iter().map(|one| one["message"].as_str().unwrap()).collect();
    for (message, part) in messages.iter().zip([
        "`add` uses `this` and is called without its object here, so this handler fails itself",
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
    let mut large = "class Log { n = 0; add(): void { this.n += 1; }\n".to_owned();
    for n in 0..2000 {
        writeln!(large, "  m{n}(): number {{ return this.n + {n}; }}").unwrap();
    }
    large.push_str("}\nconst log = new Log();\n");
    large.push_str(&"load().catch(log.add);\n".repeat(2000));
    let chain = format!("load().catch(() => {{ throw new Error(\"no\"); }}){};", ".finally(() => {})".repeat(300));
    let source = format!("{HEAD}{large}{chain}\n");
    let directory = scratch("discarded-large", &[("src/index.ts", &source)]);
    let (_, found) = report(&directory, &["check"]);
    let summary = &found["summary"];
    assert_eq!((&found["status"], &summary["errors"]), (&"failed".into(), &2001.into()), "{summary:#}");
}
