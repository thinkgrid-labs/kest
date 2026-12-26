//! `async` callbacks where nobody waits. Each is reported, however its body looks: a `catch` that seems to deal with the
//! failure can fail itself, and what it calls or reads does not show that.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;

use common::{TSCONFIG, errors, report, scratch, write};
use kest_core::Date;
use serde_json::{Value, json};

/// A router whose handlers return nothing, like the one in Express 4, and functions that can fail.
const HEAD: &str = r#"
export interface Response { json(body: unknown): Response; status(code: number): Response }
type Next = (error?: unknown) => void;
type Handler = (id: string, response: Response, next: Next) => void;
export interface Hooks { onClose?: () => void; onOpen: () => void }
export declare function get(path: string, handler: Handler): void;
export declare function on(run: () => void): void;
export declare function open(hooks?: Hooks): void;
export declare function wait(run: () => Promise<void>): void;
export declare function either(run: () => void | Promise<void>): void;
export declare function load(id?: string): Promise<string>;
export declare function report(error: unknown): void;
export declare function clean(): void;
export declare const items: AsyncIterable<string>;
export function fail(): void { throw new Error("reporting failed"); }
export const broken = {
  get text(): string { throw new Error("getter failed"); },
  set text(value: string) { throw new Error(value); },
  toString(): string { throw new Error("conversion failed"); },
};
export class Failing { constructor() { throw new Error("constructor failed"); } }
"#;

/// Checks one project with a file for each case, and compares the codes of the errors in each file.
fn check_all(test: &str, cases: &[&str], expected: &[&str]) {
    // The latest target, for `using`.
    let directory = scratch(test, &[("tsconfig.json", &TSCONFIG.replacen("es2022", "esnext", 1))]);
    for (index, code) in cases.iter().enumerate() {
        write(&directory, &format!("src/case{index}.ts"), &format!("{HEAD}{code}\n"));
    }
    let (exit, found) = report(&directory, &["check"]);
    assert_eq!(exit, i32::from(!expected.is_empty()), "{found:#}");
    let mut codes: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for one in found["diagnostics"].as_array().unwrap() {
        codes.entry(one["location"]["file"].as_str().unwrap()).or_default().push(one["code"].as_str().unwrap());
    }
    for (index, code) in cases.iter().enumerate() {
        let codes = codes.remove(format!("src/case{index}.ts").as_str()).unwrap_or_default();
        assert_eq!(codes, expected, "{code}: {found:#}");
    }
    assert!(codes.is_empty(), "{codes:?}");
}

/// The failure of `catch` and `finally` leaves the function, and nothing in the code there says so.
#[test]
fn a_callback_whose_handler_can_fail_is_reported() {
    check_all(
        "callbacks-handler-fails",
        &[
            // A synchronous call that throws.
            "on(async () => { try { throw new Error(\"x\"); } catch { fail(); } });",
            "on(async () => { try { await load(); } catch (error) { report(error); fail(); } });",
            "on(async () => { try { await load(); } catch { new Failing(); } });",
            "on(async () => { try { await load(); } catch { JSON.parse(\"{\"); } });",
            "on(async () => { try { await load(); } catch { [1].forEach(() => { fail(); }); } });",
            // Reading, writing or converting a property runs code as well.
            "on(async () => { try { await load(); } catch { report(broken.text); } });",
            "on(async () => { try { await load(); } catch { const { text } = broken; report(text); } });",
            "on(async () => { try { await load(); } catch { broken.text = \"x\"; } });",
            "on(async () => { try { await load(); } catch { report(`${broken}`); } });",
            // The same in `finally`, which also replaces what `catch` did.
            "on(async () => { try { await load(); } catch (error) { report(error); } finally { fail(); } });",
            "on(async () => { try { await load(); } catch (error) { report(error); } finally { report(broken.text); } });",
            // Fails openly.
            "on(async () => { try { await load(); } catch (error) { throw error; } });",
            "on(async () => { try { await load(); } catch { await load(); } });",
            "on(async () => { try { await load(); } catch { for await (const one of items) { report(one); } } });",
            "on(async () => { try { await load(); } catch (error) { report(error); } finally { throw new Error(\"x\"); } });",
            "declare const file: { [Symbol.dispose](): void };\non(async () => { try { await load(); } catch { using it = file; report(it); } });",
        ],
        &["PRM002"],
    );
}

/// No shape of the body and no place makes a difference.
#[test]
fn an_async_callback_is_reported_wherever_nobody_waits() {
    check_all(
        "callbacks-places",
        &[
            "on(async () => { await load(); });",
            "on(async () => { try { await load(); } catch (error) { report(error); } });",
            "on((async () => { try { await load(); } catch (error) { report(error); } }));",
            "on(async () => { try { await load(); } catch {} });",
            "on(async () => { try { await load(); } finally { clean(); } });",
            "on(async () => { clean(); try { await load(); } catch (error) { report(error); } });",
            "on(async () => { try { return await load(); } catch (error) { report(error); return \"\"; } });",
            "get(\"/\", async (id, response, next) => { try { response.json(await load(id)); } catch (error) { next(error); } });",
            "get(\"/\", async function (id, response, next) { try { response.json(await load(id)); } catch (e) { next(e); } });",
            "get(\"/\", async (id, response, next = clean) => { try { await load(id); } catch { next(); } });",
            "const run = async () => { try { await load(); } catch (error) { report(error); } };\non(run);",
            "on(() => { try { return load(); } catch (error) { report(error); return; } });",
            "export const run: () => void = async () => { try { await load(); } catch (error) { report(error); } };",
            "open({ onOpen: async () => { try { await load(); } catch (error) { report(error); } } });",
            "open({ async onOpen() { try { await load(); } catch (error) { report(error); } } });",
            "open({ onOpen: clean, async onClose() { try { await load(); } catch (error) { report(error); } } });",
            "export function make(): () => void { return async () => { try { await load(); } catch (e) { report(e); } }; }",
            // A promise as a condition, which is always true.
            "[1].filter(async () => { try { return await load(); } catch (e) { report(e); return \"\"; } });",
        ],
        &["PRM002"],
    );
    // Its own `catch` does not see the failure either, which is another mistake.
    check_all(
        "callbacks-places-try",
        &["on(async () => { try { return load(); } catch (error) { report(error); return \"\"; } });"],
        &["PRM002", "PRM004"],
    );
}

/// The compiler calls the type of `flag ? async () => {} : () => {}` `() => void`, so each side is looked at.
#[test]
fn an_async_callback_is_reported_when_it_is_one_of_several() {
    let head = "declare const flag: boolean;\ndeclare const given: (() => void) | undefined;\n";
    let bad = [
        "on(flag ? async () => { await load(); } : () => {});",
        "on(flag ? () => {} : async () => { await load(); });",
        "on((flag ? (async () => { await load(); }) : () => {}));",
        "on(flag ? () => {} : given ? async () => { await load(); } : clean);",
        "on(given ?? (async () => { await load(); }));",
        "on(given || (async () => { await load(); }));",
        "export const make = (): (() => void) => flag ? async () => { await load(); } : () => {};",
        "export function make(): () => void { return flag ? async () => { await load(); } : () => {}; }",
        "export const run: () => void = flag ? async () => { await load(); } : () => {};",
        "open({ onOpen: flag ? async () => { await load(); } : clean });",
        "open({ onOpen: clean, onClose: flag ? async () => { await load(); } : undefined });",
        "on(flag ? load : clean);",
        // One report, although both sides are wrong.
        "on(flag ? async () => { await load(); } : load);",
    ];
    let good = [
        "on(flag ? () => { load().catch(report); } : () => {});",
        "either(flag ? async () => { await load(); } : () => {});",
        "wait(flag ? async () => { await load(); } : async () => {});",
        "export const run = flag ? async () => { await load(); } : () => {};",
        "export const run: () => unknown = flag ? async () => { await load(); } : () => {};",
        "export const run: () => void | Promise<void> = flag ? async () => { await load(); } : () => {};",
        "on(() => { const run = flag ? async () => { await load(); } : null; run?.().catch(report); });",
        "export const text: string = flag ? \"a\" : \"b\";",
    ];
    let with_head = |cases: &[&str]| cases.iter().map(|code| format!("{head}{code}")).collect::<Vec<_>>();
    let (bad, good) = (with_head(&bad), with_head(&good));
    check_all("callbacks-chosen", &bad.iter().map(String::as_str).collect::<Vec<_>>(), &["PRM002"]);
    check_all("callbacks-chosen-fine", &good.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
}

/// Each value of a deep choice is looked at once.
#[test]
fn a_deep_choice_is_no_problem() {
    let choice = format!("{}async () => {{ await load(); }}", "flag ? () => {} : ".repeat(400));
    check_all("callbacks-deep", &[&format!("declare const flag: boolean;\non({choice});")], &["PRM002"]);
}

#[test]
fn callbacks_that_finish_at_once_or_are_waited_for_are_fine() {
    check_all(
        "callbacks-fine",
        &[
            "on(() => { load().catch(report); });",
            "on(() => { load().then(clean, report); });",
            "get(\"/\", (id, response, next) => { load(id).then((it) => { response.json(it); }).catch(next); });",
            "on(() => { try { fail(); } catch (error) { report(error); } });",
            "open({ onOpen: clean, onClose() { load().catch(report); } });",
            "wait(async () => { await load(); });",
            "either(async () => { await load(); });",
        ],
        &[],
    );
}

/// The ways to accept a finding work for these callbacks as for any other, and for one of them at a time.
#[test]
fn an_exception_accepts_one_callback() {
    let callback = "on(async () => { try { await load(); } catch (error) { report(error); } });\n";
    let directory = scratch("callbacks-exception", &[("src/index.ts", &format!("{HEAD}{callback}"))]);
    let (_, found) = report(&directory, &["check"]);
    assert_eq!(errors(&found), ["PRM002"]);
    let finding = &found["diagnostics"][0];
    assert_eq!(finding["promisesFrom"], json!([]), "no library function to approve");
    let entry: Value = json!({
        "rule": "PRM002", "file": "src/index.ts", "fingerprint": finding["fingerprint"], "count": 1,
        "reason": "`report` only adds to a list", "owner": "platform team",
        "expires": Date::today().plus_days(100).to_string(),
    });
    write(&directory, "strict-exceptions.json", &json!({ "version": 1, "exceptions": [entry] }).to_string());
    let (exit, accepted) = report(&directory, &["check"]);
    assert_eq!((exit, &accepted["strict"]), (0, &json!(false)), "{accepted:#}");

    write(&directory, "src/index.ts", &format!("{HEAD}{callback}{}", callback.replace("report(error)", "fail()")));
    assert_eq!(errors(&report(&directory, &["check"]).1), ["PRM002"], "the other callback has no entry");
}
