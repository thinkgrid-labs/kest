//! Promises kept in a variable. Each case is the body of an `async` function. Every reported one also leaves a rejection
//! unhandled when it runs in Node.js, for at least one choice of the arguments, and no other one does for any choice.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;

use common::{TSCONFIG, errors, report, scratch, write};
use serde_json::Value;

/// `load` fails after a while, `other` succeeds later than that, and `fail` fails at once.
const HEAD: &str = r#"
type Mode = "a" | "b" | "c";
export declare function load(id?: unknown): Promise<string>;
export declare function other(id?: unknown): Promise<string>;
export declare function fail(): Promise<string>;
export declare function use(value: unknown): void;
export declare function handle(promise: Promise<unknown>): void;
"#;

/// Text before this line stands in front of the function.
const BODY: &str = "//---\n";

/// Checks one project with a file for each case. Each finding is given by its rule and the roles of its places.
fn check_all(test: &str, cases: &[(&str, &str)]) {
    let config = TSCONFIG.replacen("\"types\": []", "\"types\": [], \"lib\": [\"es2024\", \"dom\"]", 1);
    let directory = scratch(test, &[("tsconfig.json", &config)]);
    for (index, (_, code)) in cases.iter().enumerate() {
        let (before, body) = code.split_once(BODY).unwrap_or(("", code));
        let run = "export async function run(flag: boolean, mode: Mode, items: string[]): Promise<unknown>";
        write(&directory, &format!("src/case{index}.ts"), &format!("{HEAD}{before}{run} {{\n{body}\nreturn 0;\n}}\n"));
    }
    let (_, found) = report(&directory, &["check"]);
    let mut by_file: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for one in found["diagnostics"].as_array().unwrap() {
        // Code after `return` cannot be avoided when the bodies have the same frame.
        if one["code"] == "FLW001" {
            continue;
        }
        let roles: Vec<&str> =
            one["related"].as_array().unwrap().iter().map(|related| related["role"].as_str().unwrap()).collect();
        let summary = format!("{} {}", one["code"].as_str().unwrap(), roles.join(" "));
        by_file.entry(one["location"]["file"].as_str().unwrap()).or_default().push(summary.trim().to_owned());
    }
    let mut wrong = Vec::new();
    for (index, (expected, code)) in cases.iter().enumerate() {
        let got = by_file.remove(format!("src/case{index}.ts").as_str()).unwrap_or_default().join(", ");
        if got != *expected {
            wrong.push(format!("expected `{expected}`, got `{got}`:\n{code}\n"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_promise_without_a_handler_in_time_is_reported() {
    check_all(
        "stored_bad",
        &[
            // Late.
            ("PRM003 waitsHere", "const p = load(); const o = await other(); return [o, await p];"),
            ("PRM003 waitsHere", "const p = load(); try { await other(); await p; } catch { use(1); }"),
            ("PRM003 waitsHere", "const a = other(); const b = load(); await a; await b;"),
            ("PRM003 waitsHere", "let p: Promise<string>; p = load(); await other(); await p;"),
            ("PRM003 waitsHere", "const p = flag ? load() : other(); await other(); await p;"),
            ("PRM003 waitsHere", "const p = load().then((x) => x + 1); await other(); await p;"),
            ("PRM003 waitsHere", "const p = Promise.all([load(), other()]); await other(); await p;"),
            ("PRM003 waitsHere", "const p = new Promise((_, no) => { setTimeout(no, 1); }); await other(); await p;"),
            ("PRM003 waitsHere", "const p = load(); if (flag) { await other(); } await p;"),
            ("PRM003 waitsHere", "const p = load(); await Promise.all([other(), other()]); await p;"),
            ("PRM003 waitsHere", "const p = load(); use(await other()); await p;"),
            ("PRM003 waitsHere", "const p = load(); for await (const x of [other()]) { use(x); } await p;"),
            ("PRM003 waitsHere", "const p = items.map((x) => load(x)); await other(); await Promise.all(p);"),
            ("PRM003 waitsHere", "const p = items.map(load); await other(); await Promise.all(p);"),
            (
                "PRM003 waitsHere",
                "const p = items.map(async (x) => { await load(x); }); await other(); await Promise.all(p);",
            ),
            // A reference handles nothing.
            ("PRM003 waitsHere", "const p = load(); console.log(p); await other(); await p;"),
            ("PRM003 waitsHere", "const p = load(); use(typeof p); await other(); await p;"),
            ("PRM003 waitsHere", "const p = load(); if (p instanceof Promise) { use(1); } await other(); await p;"),
            ("PRM003 waitsHere", "const p = load(); use(`${String(p)}`); await other(); await p;"),
            (
                "PRM003 waitsHere",
                "const p = items.map((x) => load(x)); if (p.length > 0) { await other(); } await Promise.all(p);",
            ),
            // The handler comes too late, or fails itself.
            ("PRM003 waitsHere", "const p = load(); await p.catch((await other(), () => \"\"));"),
            ("PRM003 waitsHere", "const p = load().catch(() => { throw new Error(\"no\"); }); await other(); await p;"),
            ("PRM003 waitsHere", "const p = load().catch(() => fail()); await other(); await p;"),
            ("PRM003 waitsHere", "const p = load().finally(() => { use(1); }); await other(); await p;"),
            (
                "PRM003 waitsHere",
                "const p = other().then(() => { throw new Error(\"no\"); }); await other().then(() => other()); await p;",
            ),
            // Resolving with a promise or a thenable does not settle anything.
            ("PRM003 waitsHere", "const p = Promise.resolve(load()); await other(); await p;"),
            (
                "PRM003 waitsHere",
                "const thenable: PromiseLike<string> = { then: (a, b) => load().then(a, b) };\nconst p = Promise.resolve(thenable); await other(); await p;",
            ),
            ("PRM003 waitsHere", "const p = load(); await Promise.resolve(other()); await p;"),
            ("PRM003 waitsHere", "const p = new Promise((yes) => { yes(load()); }); await other(); await p;"),
            // Under a second name.
            ("PRM003 waitsHere", "const p = load(); const q = p; await other(); await q;"),
            ("PRM003 waitsHere", "const p = load(); let q: Promise<string>; q = p; await other(); await q;"),
            ("PRM003 waitsHere", "const p = load(); const q = p; const r = q; await other(); await r;"),
            ("PRM003 droppedHere", "const p = load(); const q = p; if (flag) { await q; }"),
            (
                "PRM003 waitsHere",
                "const p = items.map((x) => load(x)); const q = p; await other(); await Promise.all(q);",
            ),
            // In a list that nobody else holds.
            ("PRM003 waitsHere", "const p = [load(1), load(2)]; await other(); await Promise.all(p);"),
            (
                "PRM003 waitsHere",
                "const p: Promise<string>[] = []; for (const x of items) { p.push(load(x)); } await other(); await Promise.all(p);",
            ),
            (
                "PRM003 waitsHere",
                "const p: Promise<string>[] = []; p.push(load(1)); await other(); p.push(other()); await Promise.all(p);",
            ),
            (
                "PRM003 droppedHere",
                "const p: Promise<string>[] = []; p.push(load()); if (flag) { await Promise.all(p); }",
            ),
            // Passed to a function that does nothing with it.
            (
                "PRM003 droppedHere",
                "function ignore(_promise: Promise<unknown>): void { use(1); }\n//---\nconst p = load(); ignore(p);",
            ),
            (
                "PRM003 waitsHere",
                "const ignore = (one: unknown, two: unknown): void => { use(one); void two; };\n//---\nconst p = load(); ignore(1, p); await other(); await p;",
            ),
            // A handler for another one.
            ("PRM003 waitsHere", "const p = load(); const q = other(); q.catch(use); await q; await p;"),
            // Replaced.
            ("PRM003 overwrittenHere", "let p = load(); p = other(); await p;"),
            ("PRM003 overwrittenHere", "let p = load(); if (flag) { p = other(); } await p;"),
            ("PRM003 overwrittenHere, PRM003 overwrittenHere", "let p = load(1); p = load(2); p = other(); await p;"),
            (
                "PRM003 overwrittenHere droppedHere",
                "let p = Promise.resolve(\"\"); for (const x of items) { p = load(x); }",
            ),
        ],
    );
}

#[test]
fn a_promise_that_is_dropped_on_one_way_is_reported() {
    check_all(
        "stored_dropped",
        &[
            ("PRM003 droppedHere", "const p = load();"),
            ("PRM003 droppedHere", "const p = load(); if (flag) { return 1; } await p;"),
            ("PRM003 droppedHere", "const p = load(); if (flag) { await p; }"),
            (
                "PRM003 droppedHere",
                "const p = load(); if (mode === \"a\") { await p; } else if (mode === \"b\") { await p; }",
            ),
            (
                "PRM003 droppedHere",
                "const p = load(); switch (mode) { case \"a\": await p; break; case \"b\": await p; }",
            ),
            ("PRM003 droppedHere", "const p = load(); for (const x of items) { use([x, await p]); }"),
            ("PRM003 droppedHere", "for (const x of items) { const p = load(x); if (flag) { continue; } await p; }"),
            ("PRM003 droppedHere", "for (const x of items) { const p = load(x); if (flag) { break; } await p; }"),
            (
                "PRM003 droppedHere",
                "outer: for (const x of items) { for (const y of items) { const p = load(x + y); if (flag) { continue outer; } await p; } }",
            ),
            ("PRM003 droppedHere", "{ const p = load(); use(1); }"),
            ("PRM003 droppedHere", "const p = load(); if (flag) { throw new Error(\"no\"); } await p;"),
            (
                "PRM003 droppedHere",
                "const p = load(); try { if (flag) { throw new Error(\"no\"); } await p; } catch { use(1); }",
            ),
            (
                "PRM003 droppedHere",
                "const p = load(); try { use(1); } finally { use(2); } if (flag) { return 1; } await p;",
            ),
            // Across the rounds of a loop.
            (
                "PRM003 waitsHere",
                "let p: Promise<string> | undefined;\nlet q = Promise.resolve(\"\"); for (const x of [1, 2]) { await other(x); q = load(x); } p = undefined; use(p); await q;",
            ),
            (
                "PRM003 waitsHere droppedHere",
                "let q: Promise<string> = Promise.resolve(\"\"); do { await other(); q = load(); } while (flag && items.pop() !== undefined);",
            ),
            (
                "PRM003 waitsHere",
                "let round = 0; let p = load(); while (round < 2) { round++; await other(); } await p;",
            ),
            // `var` is one variable, however often it is declared.
            ("PRM003 overwrittenHere", "var p = load(); var p = other(); await p;"),
            // One report for each promise.
            (
                "PRM003 waitsHere waitsHere",
                "const p = load(); if (flag) { await other(); } else { await other(); } await p;",
            ),
            (
                "PRM003 waitsHere, PRM003 waitsHere",
                "const p = load(1); const q = load(2); await other(); await p; await q;",
            ),
            // `else` without the condition that would rule it out.
            (
                "PRM003 droppedHere",
                "let done = false; const p = load(); if (!flag) { done = true; } done = !done; if (done) { await p; }",
            ),
        ],
    );
}

#[test]
fn a_promise_with_a_handler_in_time_is_not_reported() {
    check_all(
        "stored_good",
        &[
            ("", "const p = load(); try { await p; } catch { use(1); }"),
            ("", "const p = load(); await Promise.allSettled([p, other()]);"),
            ("", "const p = load(); const q = load(); await Promise.all([p, q]).catch(use);"),
            ("", "const p = load(); p.catch(use); await other(); await p.catch(use);"),
            ("", "const p = load(); p.then(use, use); await other();"),
            ("", "const p = load(); handle(p); await other(); await p.catch(use);"),
            ("", "const p = load().catch(() => \"\"); await other(); await p;"),
            ("", "const p = load().catch((e: unknown) => { console.error(e); }); await other(); await p;"),
            ("", "const p = load().then(() => 1, () => 2); await other(); await p;"),
            ("", "const p = Promise.allSettled([load(), other()]); await other(); await p;"),
            // Nothing can reject it.
            ("", "const p = Promise.resolve(1); await other(); await p;"),
            ("", "const p = Promise.resolve(); await other(); await p;"),
            ("", "const p = new Promise<void>((yes) => { setTimeout(yes, 1); }); await other(); await p;"),
            ("", "const p = new Promise<void>((yes) => setTimeout(() => { yes(); }, 1)); await other(); await p;"),
            (
                "",
                "const wait = (ms: number): Promise<void> => new Promise((yes) => { setTimeout(yes, ms); });\n//---\nconst p = wait(1); await other(); await p;",
            ),
            (
                "",
                "async function calm(): Promise<number> { await Promise.resolve(); return 1; }\n//---\nconst p = calm(); await other(); await p;",
            ),
            // Waiting for something settled lets nothing else happen.
            ("", "const p = fail(); await Promise.resolve(); await p.catch(use);"),
            ("", "const p = fail(); await null; await p.catch(use);"),
            ("", "const p = fail(); await Promise.all([1, Promise.resolve(2)]); await p.catch(use);"),
            (
                "",
                "async function calm(): Promise<number> { await Promise.resolve(); return 1; }\n//---\nconst p = fail(); await calm(); await p.catch(use);",
            ),
            // Someone else owns it.
            (
                "",
                "const kept: { p?: Promise<string> } = {};\nfunction keep(): Promise<string> { const p = load(); kept.p = p; p.catch(use); return p; }\n//---\nconst p = keep(); await other(); await p.catch(use);",
            ),
            ("", "const p = load(); const later = () => p; handle(later()); await other();"),
            ("", "let p: Promise<string>; handle((p = load())); await other(); await p.catch(use);"),
            // Handled on every way that exists.
            ("", "const p = load(); if (flag) { await p.catch(use); } else { p.catch(use); }"),
            ("", "const p = load(); if (flag) { handle(p); } if (!flag) { handle(p); }"),
            ("", "const p = flag ? load() : Promise.resolve(\"\"); if (flag) { await p.catch(use); }"),
            (
                "",
                "const p = load(); switch (mode) { case \"a\": handle(p); break; case \"b\": case \"c\": handle(p); }",
            ),
            ("", "const p = load(); switch (mode) { case \"a\": handle(p); break; default: handle(p); }"),
            (
                "",
                "if (mode === \"a\" || mode === \"b\") { const p = load(); if (mode === \"a\") { handle(p); } else if (mode === \"b\") { handle(p); } }",
            ),
            (
                "",
                "const p = load(); if (mode === \"a\") { handle(p); } else if (mode === \"b\") { handle(p); } else if (mode === \"c\") { handle(p); }",
            ),
            ("", "const p = load(); while (true) { if (flag) { handle(p); break; } flag = true; }"),
            ("", "const p = load(); for (;;) { handle(p); return 1; }"),
            ("", "const p = load(); for (let i = 0; i < 2; i++) { handle(p); }"),
            ("", "const p = load(); for (const x of [1, 2]) { use(x); handle(p); }"),
            (
                "",
                "if (items.length === 0) { return 1; } const p = load(); for (const x of items) { use(x); handle(p); }",
            ),
            ("", "const p = load(); do { handle(p); flag = !flag; } while (flag);"),
            (
                "",
                "let first = true; let p = Promise.resolve(\"\"); for (const x of items) { if (!first) { await p.catch(use); } p = load(x); first = false; handle(p); }",
            ),
            ("", "const p = load(); try { use(1); } finally { handle(p); }"),
            ("", "const p = load(); try { if (flag) { return 1; } } finally { await p.catch(use); }"),
            ("", "const p = load(); try { await p; } catch { return 2; } finally { use(1); }"),
            ("", "const p = load(); handle(p); if (flag) { throw new Error(\"no\"); }"),
            (
                "",
                "function never(): never { throw new Error(\"no\"); }\n//---\nif (flag) { never(); } const p = load(); handle(p);",
            ),
            ("", "let p = load(); p = p.catch(() => \"\"); await other(); await p;"),
            (
                "",
                "let p = Promise.resolve(\"\"); for (const x of items) { p = p.then(() => load(x)); } await p.catch(use);",
            ),
            ("", "for (const x of items) { const p = load(x); await p.catch(use); }"),
            ("", "const p = items.map((x) => load(x)); await Promise.allSettled(p);"),
        ],
    );
}

#[test]
fn a_promise_handled_through_another_place_is_not_reported() {
    check_all(
        "stored_elsewhere",
        &[
            // Handled under another name.
            ("", "const p = load(); const q = p; q.catch(use); await other(); await p.catch(use);"),
            ("", "const p = load(); const q = p; await Promise.all([p, other()]); await q.catch(use);"),
            ("", "const p = load(); const q = p; handle(q); await other();"),
            ("", "const p = load(); let q = p; q = other(); handle(q); await p.catch(use);"),
            ("", "const p = load(); { const q = p; use(typeof q); } await p.catch(use);"),
            ("", "const p = load(); if (flag) { const q = p; handle(q); } else { handle(p); }"),
            // Lists that are handled in time, or that someone else holds.
            ("", "const p: Promise<string>[] = []; p.push(load(1)); p.push(load(2)); await Promise.allSettled(p);"),
            (
                "",
                "const p: Promise<string>[] = []; const watch = (): void => { handle(Promise.all(p)); }; p.push(load()); watch(); await other();",
            ),
            (
                "",
                "const p: Promise<string>[] = []; for (const x of items) { p.push(load(x).catch(() => \"\")); } await other(); await Promise.all(p);",
            ),
            (
                "",
                "const p: Promise<string>[] = []; p.push(Promise.resolve(\"\")); await other(); await Promise.all(p);",
            ),
            // The function does something with it, or it is not known which argument it gets.
            (
                "",
                "function keep(promise: Promise<unknown>): void { promise.catch(use); }\n//---\nconst p = load(); keep(p); await other();",
            ),
            (
                "",
                "function all(...promises: Promise<unknown>[]): void { handle(Promise.all(promises)); }\n//---\nconst p = load(); all(p); await other();",
            ),
            (
                "",
                "function last(_a: unknown, b?: unknown): void { handle(Promise.resolve(b)); }\n//---\nconst p = load(); const none: [] = []; last(...none, 1, p); await other();",
            ),
        ],
    );
}

/// The rule for discarded promises has these already.
#[test]
fn a_promise_is_reported_by_one_rule() {
    check_all(
        "stored_once",
        &[
            ("PRM001", "const p = load(); void p; await other();"),
            ("PRM001", "const p = load(); p.then(use); await other();"),
            ("PRM001", "load(); await other();"),
        ],
    );
}

#[test]
fn a_promise_that_leaves_its_try_is_reported() {
    check_all(
        "escaping",
        &[
            ("PRM004 notCaughtHere", "try { return load(); } catch { return 1; }"),
            ("PRM004 notAwaitedHere", "try { return load(); } finally { use(1); }"),
            ("PRM004 notCaughtHere notAwaitedHere", "try { return load(); } catch { return 1; } finally { use(1); }"),
            ("PRM004 notAwaitedHere", "try { use(1); } catch { return load(); } finally { use(1); }"),
            ("PRM004 notCaughtHere", "try { try { use(1); } catch { return load(); } } catch { return 1; }"),
            (
                "PRM004 notAwaitedHere notCaughtHere",
                "try { try { return load(); } finally { use(1); } } catch { return 1; }",
            ),
            ("PRM004 notCaughtHere", "try { return flag ? load() : 1; } catch { return 1; }"),
            (
                "PRM004 notCaughtHere, PRM004 notCaughtHere",
                "try { return flag ? load(1) : load(2); } catch { return 1; }",
            ),
            ("PRM004 notCaughtHere", "const p = load(); try { return p; } catch { return 1; }"),
            ("", "return load();"),
            ("", "try { return await load(); } catch { return 1; }"),
            ("", "try { use(1); } catch { return load(); }"),
            ("", "try { use(1); } finally { use(2); } return load();"),
            ("", "try { return 1; } catch { return load(); }"),
            ("", "try { return handle(load()); } catch { return 1; }"),
            ("", "try { return () => load(); } catch { return 1; }"),
            // The promise cannot be rejected, and is settled already.
            ("", "try { return Promise.resolve(1); } catch { return 1; } finally { use(1); }"),
            // An `async` generator waits for what it returns.
            (
                "",
                "async function* all(): AsyncGenerator<number, unknown> { yield 1; try { return load(); } catch { return 1; } }\n//---\nfor await (const x of all()) { use(x); }",
            ),
        ],
    );
}

/// The two forms that the rule for misused promises did not see.
#[test]
fn a_returned_async_callback_is_reported() {
    let make = |rest: &str| format!("export {rest}\n{BODY}");
    let bad = [
        "const make: () => () => void = () => async () => { await load(); };",
        "const make: () => () => void = () => (async () => { await load(); });",
        "const make: () => () => void = () => load;",
        "const make = (): (() => void) => async () => { await load(); };",
        "const make = (): (() => void) => { return async () => { await load(); }; };",
        "const make = (): ((() => void)) => { return async () => { await load(); }; };",
        "const make = (): ((() => void) | null) => { return async () => { await load(); }; };",
        "function make(): (() => void) { return async () => { await load(); }; }",
        "const make = { run(): (() => void) { return async function () { await load(); }; } };",
        "const make: (flag: boolean) => () => void = (flag) => flag ? async () => { await load(); } : () => {};",
        // Seen before.
        "const make = (): () => void => { return async () => { await load(); }; };",
        "const make: () => () => void = () => { return async () => { await load(); }; };",
    ];
    let good = [
        "const make: () => () => Promise<void> = () => async () => { await load(); };",
        "const make: () => () => void | Promise<void> = () => async () => { await load(); };",
        "const make = (): (() => Promise<void>) => { return async () => { await load(); }; };",
        "const make = (): (() => unknown) => { return async () => { await load(); }; };",
        "const make = () => async () => { await load(); };",
        "const make: () => () => void = () => () => { handle(load()); };",
        "type Both = { (): void; (x: number): Promise<void> }; const make: () => Both = () => async () => { await load(); };",
        "function pick<T>(make: () => T): T { return make(); } const made = pick(() => async () => { await load(); });",
        "const make = (): (Promise<string>) => { return load(); };",
        "const make = (): (() => void) => { return () => { handle(load()); }; };",
    ];
    // `export` stands before the last declaration only in the two cases with a helper.
    let text = |code: &str| {
        let is_plain = !code.contains("; const make") && !code.contains("} const made");
        if is_plain {
            make(code)
        } else {
            format!("{code}\nexport {{ {} }};\n{BODY}", if code.contains("made") { "made" } else { "make" })
        }
    };
    let bad: Vec<String> = bad.iter().map(|code| text(code)).collect();
    let good: Vec<String> = good.iter().map(|code| text(code)).collect();
    let cases: Vec<(&str, &str)> =
        bad.iter().map(|code| ("PRM002", code.as_str())).chain(good.iter().map(|code| ("", code.as_str()))).collect();
    check_all("returned_callbacks", &cases);
}

/// Limits of the rule, so that a change of them is noticed. `docs/rules.md` lists them.
#[test]
fn what_cannot_be_followed_is_left_alone() {
    check_all(
        "stored_limits",
        &[
            // A property, an inner function.
            ("", "const box = { p: load() }; await other(); await box.p;"),
            ("", "const p = load(); const get = () => p; await other(); await get();"),
            ("", "const p = load(); const box = { p }; await other(); await box.p;"),
            ("", "const p = load(); setTimeout(() => { handle(p); }, 0);"),
            // Not a promise of the language.
            ("", "const p: PromiseLike<string> = load(); await other(); handle(Promise.resolve(p));"),
            // Started in a `try` that only guards against errors at once, and returned after it.
            ("", "let p: Promise<string>; try { p = load(new URL(mode)); } catch { return 1; } return p;"),
            // A function that only looks at the promise.
            (
                "",
                "function log(promise: unknown): void { console.log(promise); }\n//---\nconst p = load(); log(p); await other();",
            ),
            // The body of `use` is not known.
            (
                "",
                "function first({ length }: string, _p: unknown): void { use(length); use(arguments[1]); }\n//---\nconst p = load(); first(\"\", p); await other();",
            ),
            ("", "const p: Promise<string>[] = []; use(p); p.push(load()); await other(); await Promise.all(p);"),
            // Other lists.
            ("", "const p = Array.from({ length: 2 }, () => load()); await other(); await Promise.all(p);"),
            // One after the other.
            ("", "const p = items.map((x) => load(x)); for (const one of p) { await one; }"),
            // Something that may be absent.
            ("", "let p: Promise<string> | undefined; if (flag) { p = load(); } await other(); await p;"),
            // Not clear that it can fail.
            ("", "const p = new Promise((yes) => { use(yes); }); await other(); await p;"),
            ("", "const p = Promise.all([new Promise((yes) => { use(yes); }), 1]); await other(); await p;"),
            (
                "",
                "const p = Promise.all(Array.from({ length: 2 }, () => new Promise((yes) => { use(yes); }))); await other(); await p;",
            ),
            ("", "const p = new Promise((yes) => { use(yes); }).then(() => 1); await other(); await p;"),
        ],
    );
}

#[test]
fn a_report_names_the_promise_and_every_place() {
    let text = "export declare function load(): Promise<string>;\nexport async function both(flag: boolean): Promise<string> \
                {\n  const orders = load();\n  if (flag) {\n    return \"\";\n  }\n  const user = await load();\n  return user + \
                (await orders);\n}\n";
    let directory = scratch("stored_places", &[("src/a.ts", text)]);
    let (exit, found) = report(&directory, &["check"]);
    assert_eq!((exit, errors(&found)), (1, vec!["PRM003"]), "{found:#}");
    let one = &found["diagnostics"][0];
    assert!(one["message"].as_str().unwrap().contains("the promise from `load` in `orders`"), "{one:#}");
    assert_eq!((&one["location"]["start"]["line"], &one["location"]["start"]["column"]), (&3.into(), &9.into()));
    let places: Vec<(&Value, &Value, &Value)> = one["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|place| (&place["role"], &place["location"]["start"]["line"], &place["location"]["start"]["column"]))
        .collect();
    assert_eq!(places, [(&"droppedHere".into(), &5.into(), &5.into()), (&"waitsHere".into(), &7.into(), &16.into())]);
    assert_eq!(one["moreRelated"], 0);
}

/// One promise stays one report, however many ways lose it.
#[test]
fn only_the_first_places_are_kept() {
    let ways = "  if (flag) {\n    return 1;\n  }\n".repeat(7);
    let text = format!(
        "export declare function load(): Promise<string>;\nexport async function many(flag: boolean): Promise<unknown> \
         {{\n  const p = load();\n{}  return await p;\n}}\n",
        ways.replace("flag", "Math.random() > 0.5 && flag")
    );
    let directory = scratch("stored_many_places", &[("src/a.ts", &text)]);
    let (_, found) = report(&directory, &["check"]);
    assert_eq!(errors(&found), ["PRM003"], "{found:#}");
    let one = &found["diagnostics"][0];
    let lines: Vec<&Value> =
        one["related"].as_array().unwrap().iter().map(|place| &place["location"]["start"]["line"]).collect();
    assert_eq!((lines, &one["moreRelated"]), (vec![&5.into(), &8.into(), &11.into(), &14.into()], &3.into()));
}

fn lines(count: usize, line: impl Fn(usize) -> String) -> String {
    (0..count).map(line).collect::<Vec<_>>().join("\n")
}

/// The size of a function does not decide which of its promises are looked at.
#[test]
fn no_promise_is_left_out_of_a_large_function() {
    let start = |count| lines(count, |n| format!("const p{n} = load({n});"));
    let end = |count| lines(count, |n| format!("await p{n};"));
    let nested = format!(
        "{}await other();{}",
        "for (const x of items) { const p = load(x); if (x === \"a\") { continue; } await p;".repeat(30),
        "}".repeat(30)
    );
    let inner = format!(
        "{}{}",
        "const p = load(); await other(); await p; const g = async (): Promise<void> => {\n".repeat(100),
        "};\nuse(g);\n".repeat(100)
    );
    let all = |count| vec!["PRM003 waitsHere"; count].join(", ");
    check_all(
        "stored_large",
        &[
            (&all(65), &format!("{}\nawait other();\n{}", start(65), end(65))),
            // The first one is waited for at once, which the others have to wait for.
            (&all(999), &format!("{}\n{}", start(1000), end(1000))),
            ("", &format!("{}\nawait Promise.all([{}]);", start(500), lines(500, |n| format!("p{n},")))),
            ("PRM003 droppedHere", &format!("{}\n{}", start(500), lines(499, |n| format!("handle(p{n});")))),
            (&vec!["PRM003 droppedHere"; 30].join(", "), &nested),
            (&all(100), &inner),
        ],
    );
}

/// What would take too long is no verdict, the same one each time, and nothing is written.
#[test]
fn a_function_that_is_too_large_is_no_verdict() {
    // Each loop starts with what every way through the ones inside it can leave.
    let source = format!(
        "{HEAD}export async function big(items: string[]): Promise<void> {{\nlet p = other();\n{}await other();{}\n}}\n",
        "for (const x of items) { p = load(x);\n".repeat(200),
        "}".repeat(200),
    );
    let directory = scratch("stored_budget", &[("src/a.ts", "export const a = 1;\n")]);
    assert_eq!(report(&directory, &["build"]).0, 0);
    let output = std::fs::read(directory.join("dist/a.js")).unwrap();
    write(&directory, "src/big.ts", &source);
    for _ in 0..2 {
        let (exit, found) = report(&directory, &["build"]);
        assert_eq!((exit, &found["status"]), (3, &"error".into()), "{found:#}");
        let error = found["error"].as_str().unwrap();
        assert!(error.contains("`big` at src/big.ts:8 is too large to follow its promises"), "{error}");
        assert_eq!(std::fs::read(directory.join("dist/a.js")).unwrap(), output);
        assert!(!directory.join("dist/big.js").exists());
    }
}
