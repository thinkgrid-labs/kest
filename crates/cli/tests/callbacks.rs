//! `async` callbacks where nobody waits: accepted only if the function deals with every failure itself.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use common::{TSCONFIG, errors, report, scratch, write};

/// A router whose handlers return nothing, like the one in Express 4.
const HEAD: &str = r"
export interface Response { json(body: unknown): Response; status(code: number): Response }
type Next = (error?: unknown) => void;
type Handler = (id: string, response: Response, next: Next) => void;
export interface Hooks { onClose?: () => void; onOpen: () => void }
export declare function get(path: string, handler: Handler): void;
export declare function on(run: () => void): void;
export declare function open(hooks?: Hooks): void;
export declare function load(id?: string): Promise<string>;
export declare function report(error: unknown): void;
export declare function clean(): void;
export declare const items: AsyncIterable<string>;
";

fn check_all(test: &str, cases: &[&str], expected: &[&str]) {
    // The latest target, for `using`.
    let config = TSCONFIG.replacen("es2022", "esnext", 1);
    let directory = scratch(test, &[("tsconfig.json", &config)]);
    for code in cases {
        write(&directory, "src/index.ts", &format!("{HEAD}{code}\n"));
        let (exit, found) = report(&directory, &["check"]);
        assert_eq!(errors(&found), expected, "{code}: {found:#}");
        assert_eq!(exit, i32::from(!expected.is_empty()), "{code}");
    }
}

#[test]
fn a_callback_that_handles_its_failures_is_accepted() {
    check_all(
        "callbacks-handled",
        &[
            "get(\"/\", async (id, response, next) => { try { response.json(await load(id)); } catch (error) { next(error); } });",
            "get(\"/\", async function (id, response, next) { try { response.json(await load(id)); } catch (e) { next(e); } });",
            "on(async () => { try { await load(); } catch { clean(); } finally { clean(); } });",
            "on((async () => { try { await load(); } catch (error) { report(error); } }));",
            // What is returned is no promise, or has been waited for.
            "get(\"/\", async (id, response) => { try { return response.json(await load(id)); } catch { return response.status(500); } });",
            "on(async () => { try { return await load(); } catch (error) { report(error); return; } });",
            // Whatever happens inside the `try` is caught.
            "on(async () => { try { for await (const one of items) { clean(); if (one === \"\") throw new Error(one); } } catch (error) { report(error); } });",
            "on(async () => { try { try { await load(); } finally { await load(); } } catch (error) { report(error); } });",
            // A function inside `catch` runs on its own.
            "on(async () => { try { await load(); } catch { on(() => { throw new Error(\"later\"); }); } });",
            // Every other place that expects a function without a result.
            "export const run: () => void = async () => { try { await load(); } catch (error) { report(error); } };",
            "open({ onOpen: async () => { try { await load(); } catch (error) { report(error); } } });",
            "open({ async onOpen() { try { await load(); } catch (error) { report(error); } } });",
            "open({ onOpen: clean, async onClose() { try { await load(); } catch (error) { report(error); } } });",
            "export const make = (): (() => void) => { return async () => { try { await load(); } catch (e) { report(e); } }; };",
        ],
        &[],
    );
}

#[test]
fn a_callback_that_can_still_fail_is_reported() {
    check_all(
        "callbacks-open",
        &[
            "on(async () => { await load(); });",
            "on(async () => { try { await load(); } finally { clean(); } });",
            // Outside the `try`.
            "on(async () => { clean(); try { await load(); } catch (error) { report(error); } });",
            "on(async () => { try { await load(); } catch (error) { report(error); } await load(); });",
            "get(\"/\", async (id, response, next = clean) => { try { await load(id); } catch { next(); } });",
            "get(\"/\", async (id, { json }) => { try { json(await load(id)); } catch { clean(); } });",
            "on(async () => { if (items) { try { await load(); } catch (error) { report(error); } } });",
            // Dropped, not handled.
            "on(async () => { try { await load(); } catch {} });",
            // `catch` and `finally` fail themselves.
            "on(async () => { try { await load(); } catch (error) { throw error; } });",
            "on(async () => { try { await load(); } catch (error) { if (items) { clean(); throw error; } } });",
            "on(async () => { try { await load(); } catch { await load(); } });",
            "on(async () => { try { await load(); } catch { for await (const one of items) { report(one); } } });",
            "on(async () => { try { await load(); } catch (error) { report(error); } finally { await load(); } });",
            "on(async () => { try { await load(); } catch (error) { report(error); } finally { throw new Error(\"x\"); } });",
            "declare const file: { [Symbol.dispose](): void };\non(async () => { try { await load(); } catch { using it = file; report(it); } });",
            // The function takes over a promise that nobody waited for.
            "on(async () => { try { return load(); } catch (error) { report(error); return \"\"; } });",
            "on(async () => { try { return await load(); } catch { return load(); } });",
            "declare const what: unknown;\non(async () => { try { await load(); return what; } catch (error) { report(error); return; } });",
            "export const go = <T>(it: T): void => { on(async () => { try { await load(); return it; } catch { clean(); return; } }); };",
            // Someone else wrote it, or it is not an `async` function.
            "const run = async () => { try { await load(); } catch (error) { report(error); } };\non(run);",
            "on(() => { try { return load(); } catch (error) { report(error); return; } });",
            "open({ onOpen: clean, async onClose() { await load(); } });",
        ],
        &["PRM002"],
    );
}

/// Only a callback can handle its own failure. A promise as a condition is a mistake all the same.
#[test]
fn a_condition_is_reported_whatever_the_function_does() {
    check_all(
        "callbacks-condition",
        &[
            "const run = async () => { try { return await load(); } catch (e) { report(e); return \"\"; } };\nif (items) { [1].filter(async () => { try { return await load(); } catch (e) { report(e); return \"\"; } }); }\nrun().catch(report);",
        ],
        &["PRM002"],
    );
}

/// Taking the error apart can fail as well. It takes an `any` to write that.
#[test]
fn taking_the_error_apart_is_not_handling_it() {
    let code = "on(async () => { try { await load(); } catch ({ message }: any) { report(message); } });";
    let directory = scratch("callbacks-pattern", &[("src/index.ts", &format!("{HEAD}{code}\n"))]);
    let (_, found) = report(&directory, &["check"]);
    assert!(errors(&found).contains(&"PRM002"), "{found:#}");
}
