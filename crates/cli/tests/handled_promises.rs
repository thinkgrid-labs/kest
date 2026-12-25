//! Functions of installed packages that are approved to handle the failure of their own promises.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};

use common::{errors, report, run, scratch, write};
use kest_core::Date;
use serde_json::{Value, json};

const FILE: &str = "strict-exceptions.json";

/// A library in the shapes real ones have: a class, an object of functions, a function type and plain functions.
const LIBRARY: &str = "export interface Options { key?: string; retry?: number; throwOnError?: boolean }
export declare class Client {
  refetch(key?: string | Options, options?: Options): Promise<void>;
  save(): Promise<void>;
  static create(): Client;
}
export interface Query { reload: (force?: boolean) => Promise<number>; close(): Promise<void>; name: string; owner: Client }
export type Wide = (Query & { status: \"error\" }) | (Query & { status: \"ok\" });
export interface Navigate { (to: string): void | Promise<void>; (delta: number): void | Promise<void> }
export type Send = (text: string) => Promise<void>;
export declare function useQuery(): Wide;
export declare function useNavigate(): Navigate;
export declare function useSend(): Send;
export declare function prefetch(): Promise<void>;
export declare function prefetch(key: string): Promise<void>;
export interface Other { reload: () => Promise<number> }
export declare function same<T>(value: T): T;
export declare function on(name: string, listener: () => void): void;
export declare namespace tools { function warm(): Promise<void> }
export declare function run(mode: \"wait\" | \"throw\"): Promise<void>;
export declare function run(mode: 0 | 1): Promise<void>;
export declare function each(...keys: string[]): Promise<void>;
export declare function useClient(client?: Client, key?: string): Client;
export declare const shared: Client;
export interface Ref<T> { current: T; get(): T }
export declare function useRef<T>(value: T): Ref<T>;
export declare function freeze<T>(value: T): Readonly<T>;
export declare function first<T>(value: T): T | undefined;
export declare function unwrap<T>(from: { it: T }): Readonly<T>;
export declare const Unwrap: new <T>(from: { it: T }) => T;
";
const PACKAGE: &str = r#"{ "name": "@acme/query", "version": "5.90.1", "types": "index.d.ts" }"#;
const IMPORTS: &str = "import { Client, each, first, freeze, on, prefetch, run, same, shared, tools, Unwrap, unwrap, useClient, useNavigate, useQuery, useRef, useSend } from \"@acme/query\";
import type { Navigate, Options, Other, Query } from \"@acme/query\";
import * as all from \"@acme/query\";
const client = new Client();
const query = useQuery();
declare const some: boolean;
export async function local(): Promise<void> { await client.save(); }
export const used: [typeof on, typeof prefetch, typeof same, typeof tools, typeof useNavigate, typeof useQuery, typeof useSend,
  typeof all, Navigate | undefined, Query, Other | undefined, Options, unknown[]] =
  [on, prefetch, same, tools, useNavigate, useQuery, useSend, all, undefined, query, undefined, {},
    [each, first, freeze, run, shared, Unwrap, unwrap, useClient, useRef]];
";

fn soon() -> String {
    Date::today().plus_days(100).to_string()
}

fn library(directory: &Path) {
    write(directory, "node_modules/@acme/query/package.json", PACKAGE);
    write(directory, "node_modules/@acme/query/index.d.ts", LIBRARY);
}

fn approval(function: &str) -> Value {
    json!({ "package": "@acme/query", "version": "5", "function": function,
        "reason": "catches the failure and stores it", "owner": "platform team", "expires": soon() })
}

fn approval_with(function: &str, options: &[&str]) -> Value {
    let mut entry = approval(function);
    entry["options"] = json!(options);
    entry
}

fn approve(directory: &Path, entries: &[Value]) {
    write(directory, FILE, &json!({ "version": 1, "handledPromises": entries }).to_string());
}

fn project(test: &str, code: &str) -> PathBuf {
    let directory = scratch(test, &[("src/index.ts", &format!("{IMPORTS}{code}\n"))]);
    library(&directory);
    directory
}

/// The functions named by the only finding of a project with `code`.
fn origin(directory: &Path, code: &str) -> Vec<String> {
    write(directory, "src/index.ts", &format!("{IMPORTS}{code}\n"));
    let (_, report) = report(directory, &["check"]);
    let found = report["diagnostics"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{code}: {report:#}");
    assert!(found[0]["code"].as_str().unwrap().starts_with("PRM00"), "{code}: {report:#}");
    let from = found[0]["promisesFrom"].as_array().unwrap();
    from.iter()
        .map(|one| {
            assert_eq!((&one["package"], &one["version"]), (&json!("@acme/query"), &json!("5.90.1")));
            one["function"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[test]
fn an_approved_function_is_accepted_wherever_it_is_called() {
    let code = "client.refetch();\nexport const again = (): void => { void client.refetch(\"a\"); };\n\
                on(\"focus\", () => client.refetch());";
    let directory = project("handled-used", code);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["PRM001", "PRM001", "PRM002"]);
    approve(&directory, &[approval("Client.refetch")]);
    let (exit, accepted) = report(&directory, &["build"]);
    assert_eq!((exit, &accepted["status"], &accepted["strict"]), (0, &json!("passed"), &json!(false)), "{accepted:#}");
    assert_eq!((&accepted["summary"]["excepted"], &accepted["policy"]["trusted"]), (&json!(3), &json!(false)));
    let used = &accepted["handledPromises"][0];
    assert_eq!((&used["function"], &used["owner"]), (&json!("Client.refetch"), &json!("platform team")));
    assert_eq!(used["locations"].as_array().unwrap().len(), 3);
    assert_ne!(accepted["policy"]["effectiveFingerprint"], accepted["policy"]["fingerprint"]);
    let text = String::from_utf8(run(&directory, &["check"]).stdout).unwrap();
    for part in ["accepted promises of `Client.refetch` (@acme/query 5) at src/index.ts:12, ", "note: exceptions were"]
    {
        assert!(text.contains(part), "{part:?} in {text}");
    }

    // Every other function, and everything else the rules report, still stands.
    let both = format!("{IMPORTS}{code}\nclient.save();\nlocal();\nexport const a: any = 1;\n");
    write(&directory, "src/index.ts", &both);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["PRM001", "PRM001", "ANY001"]);
}

/// The approval says that the promise never rejects, or that somebody looks at its rejection. So it can wait in a
/// variable. It says nothing about when the promise ends, which is what matters when it leaves a `try`.
#[test]
fn an_approved_function_may_wait_in_a_variable_but_not_leave_a_try() {
    let late = "export const late = async (): Promise<void> => { const p = client.refetch(); await client.refetch(); \
                await p; };\n";
    let leaving = "export const leaving = async (): Promise<unknown> => { try { return client.refetch(); } finally { \
                   on(\"end\", () => undefined); } };\n";
    let directory = project("handled-stored", &format!("{late}{leaving}"));
    assert_eq!(errors(&report(&directory, &["check"]).1), ["PRM003", "PRM004"]);
    approve(&directory, &[approval("Client.refetch")]);
    let (_, found) = report(&directory, &["check"]);
    assert_eq!((errors(&found), &found["summary"]["excepted"]), (vec!["PRM004"], &json!(1)), "{found:#}");
    // A promise that is made from it is another one, so nothing uses the approval.
    let derived = late.replacen("client.refetch()", "client.refetch().then(() => local())", 1);
    write(&directory, "src/index.ts", &format!("{IMPORTS}{derived}"));
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC003", "PRM003"]);
}

#[test]
fn functions_are_named_by_what_declares_them() {
    let directory = project("handled-named", "");
    for (code, expected) in [
        ("client.refetch();", "Client.refetch"),
        ("(client).refetch();", "Client.refetch"),
        ("query.reload();", "Query.reload"),
        ("useQuery().reload();", "Query.reload"),
        ("prefetch();", "prefetch"),
        ("all.prefetch(\"a\");", "prefetch"),
        ("tools.warm();", "tools.warm"),
        ("const { reload } = useQuery();\nreload();", "Query.reload"),
        ("const { reload: again } = query;\nagain();", "Query.reload"),
        ("const navigate = useNavigate();\nnavigate(\"/\");", "Navigate"),
        ("const navigate: Navigate = useNavigate();\nnavigate(1);", "Navigate"),
        ("const send = all.useSend();\nsend(\"a\");", "Send"),
        ("some && client.refetch();", "Client.refetch"),
        ("some ? client.refetch() : undefined;", "Client.refetch"),
        ("on(\"a\", query.close);", "Query.close"),
        ("on(\"a\", () => (some ? query.reload() : undefined));", "Query.reload"),
        ("export const handlers: { run: () => void } = { run: () => query.reload() };", "Query.reload"),
        ("export const go: () => void = query.close;", "Query.close"),
        ("const { close } = query;\nexport const h: { close: () => void } = { close };", "Query.close"),
        ("export function make(): () => void { return () => query.reload(); }", "Query.reload"),
    ] {
        assert_eq!(origin(&directory, code), [expected], "{code}");
    }
    assert_eq!(origin(&directory, "some ? client.refetch() : prefetch();"), ["Client.refetch", "prefetch"]);
}

/// Each of these can lose a failure that the library knows nothing about.
#[test]
fn promises_of_unknown_origin_are_never_named() {
    let directory = project("handled-unknown", "");
    write(
        &directory,
        "node_modules/other/package.json",
        r#"{ "name": "other", "version": "5.0.0", "types": "index.d.ts" }"#,
    );
    let other = "import type { Navigate } from \"@acme/query\";\nexport declare function useRoute(): Navigate;\n";
    write(&directory, "node_modules/other/index.d.ts", other);
    for code in [
        // Code of the project, also under a type of the library.
        "local();",
        "const go: Navigate = local;\ngo(\"/\");",
        "function go(navigate: Navigate): void { navigate(\"/\"); }\ngo(local);",
        "let navigate = useNavigate();\nnavigate = local;\nnavigate(\"/\");",
        "const pick = <T>(value: T): T => value;\nconst go = pick<Navigate>(local);\ngo(\"/\");",
        "const go = same<Navigate>(local);\ngo(\"/\");",
        "const go: Navigate = same(local);\ngo(\"/\");",
        "import { useRoute } from \"other\";\nconst navigate = useRoute();\nnavigate(\"/\");",
        "const mine: Query[\"reload\"] = async () => 1;\ndeclare const part: Partial<Query>;\nconst { reload = mine } = part;\nreload();",
        // Two functions of the library that only share a name.
        "declare const either: Query | Other;\neither.reload();",
        "let { reload } = query;\nreload = async () => { await local(); return 1; };\nreload();",
        "const mine = { ...query, reload: local };\nmine.reload();",
        "class Mine extends Client { override async refetch(): Promise<void> { await local(); } }\nnew Mine().refetch();",
        "interface Mine extends Query { reload: () => Promise<number> }\ndeclare const mine: Mine;\nmine.reload();",
        "declare const mixed: Query | { reload: () => Promise<number> };\nmixed.reload();",
        "type Wrapped = { [K in keyof Query]: () => Promise<void> };\ndeclare const wrapped: Wrapped;\nwrapped.reload();",
        // More happens than the one call.
        "client.refetch().then(local);",
        "client.refetch().finally(() => undefined);",
        "some ? client.refetch() : local();",
        "some ? local() : client.refetch();",
        "client.refetch(), local();",
        "[client.refetch()];",
        "client.refetch(), [local()];",
        "on(\"a\", async () => { await client.refetch(); });",
        "on(\"a\", async () => client.refetch());",
        "on(\"a\", async () => { try { await client.refetch(); } catch { local().catch(() => undefined); } });",
        "on(\"a\", () => { return client.refetch(); });",
        "on(\"a\", some ? client.refetch : local);",
        // Not a lost failure but a mistake.
        "if (client.refetch()) { on(\"a\", () => undefined); }",
        // The caller chooses the arguments.
        "on(\"a\", client.refetch);",
        "export const go: () => void = query.reload;",
        "const { reload } = query;\nexport const h: { reload: () => void } = { reload };",
        // No plain name.
        "client[\"refetch\"]();",
    ] {
        write(&directory, "src/index.ts", &format!("{IMPORTS}{code}\n"));
        let (_, found) = report(&directory, &["check"]);
        let promises: Vec<&Value> = found["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|one| one["code"].as_str().unwrap().starts_with("PRM"))
            .collect();
        assert!(!promises.is_empty(), "{code}: {found:#}");
        for promise in promises {
            assert_eq!(promise["promisesFrom"], json!([]), "{code}: {promise:#}");
        }
    }
}

/// Checks that every line of `cases` has a promise finding that names no function, with everything approved that could
/// be named. `extra` files are added to the project.
fn stand(test: &str, extra: &[(&str, &str)], cases: &[&str]) {
    let directory = project(test, "");
    for (path, text) in extra {
        write(&directory, path, text);
    }
    approve(&directory, &[approval_with("Client.refetch", &["key", "retry"]), approval("Query.reload")]);
    for code in cases {
        write(&directory, "src/index.ts", &format!("{IMPORTS}{code}\n"));
        let (exit, found) = report(&directory, &["check"]);
        assert_eq!(exit, 1, "{code}");
        let all = found["diagnostics"].as_array().unwrap();
        assert!(!errors(&found).contains(&"TSC001"), "the case itself is wrong: {code}: {found:#}");
        let promises: Vec<_> = all.iter().filter(|one| one["code"].as_str().unwrap().starts_with("PRM")).collect();
        assert_eq!(promises.len(), 1, "{code}: {found:#}");
        assert_eq!(promises[0]["promisesFrom"], json!([]), "{code}: {found:#}");
    }
}

/// An object of the project keeps its own failures, whatever type it is declared as and however it is passed on.
#[test]
fn a_type_does_not_make_an_object_part_of_the_library() {
    let mine = "class Mine extends Client { override async refetch(): Promise<void> { await local(); } }\n\
                const reload = async (): Promise<number> => { await local(); return 1; };\n\
                const own: Query = { reload, close: local, name: \"\", owner: new Mine() };\n";
    let cases = [
        "const it: Client = new Mine();\nit.refetch();",
        "declare const it: Client;\nit.refetch();",
        "own.reload();",
        "const { reload: again } = own;\nagain();",
        "own.owner.refetch();",
        "on(\"a\", () => own.reload());",
        "on(\"a\", own.close);",
        "const it = own;\nit.reload();",
        "function go(it: Client): void { it.refetch(); }\ngo(new Mine());",
        "function go({ reload }: Query): void { reload(); }\ngo(own);",
        "for (const it of [own]) { it.reload(); }",
        "class Holder { constructor(readonly it: Client) {}\n go(): void { this.it.refetch(); } }\nnew Holder(new Mine()).go();",
        "class Next extends Client { go(): void { this.refetch(); } }\nnew Next().go();",
        "let it = new Client();\nit = new Mine();\nit.refetch();",
        // Through functions of the project.
        "const make = (): Client => new Mine();\nmake().refetch();",
        "function make(): Client { return new Mine(); }\nconst it = make();\nit.refetch();",
        "const make = (it: Client): Client => it;\nmake(new Mine()).refetch();",
        "const make = (): Client => { if (some) { return new Mine(); } return new Client(); };\nmake().refetch();",
        "const make = (): Client => (some ? new Client() : new Mine());\nmake().refetch();",
        "function make(deep: number): Client { return make(deep); }\nmake(1).refetch();",
        "const makers = { make: (): Client => new Mine() };\nmakers.make().refetch();",
        // Through functions of the library that give back what they get.
        "same<Client>(new Mine()).refetch();",
        "const it: Client = same(new Mine());\nit.refetch();",
        "const it = first<Client>(new Mine());\nit?.refetch();",
        "useClient(new Mine()).refetch();",
        "const it = useClient(own.owner);\nit.refetch();",
        "useClient(...([new Mine(), \"a\"] as const)).refetch();",
        "freeze<Client>(new Mine()).refetch();",
        "const { refetch } = freeze<Client>(new Mine());\nrefetch();",
        "useRef<Client>(new Mine()).current.refetch();",
        "useRef<Client>(new Mine()).get().refetch();",
        "const { current } = useRef<Client>(new Mine());\ncurrent.refetch();",
        "unwrap<Client>({ it: new Mine() }).refetch();",
        "new Unwrap<Client>({ it: new Mine() }).refetch();",
        // A property that the project added to the library.
        "declare module \"@acme/query\" { interface Query { mine?: Client } }\nconst { mine } = query;\nmine?.refetch();",
        // From another file.
        "import { client as it } from \"./mine.js\";\nit.refetch();",
        "import * as mine from \"./mine.js\";\nmine.client.refetch();",
    ];
    let cases: Vec<String> = cases.iter().map(|code| format!("{mine}export {{ own }};\n{code}")).collect();
    let other = "import { Client } from \"@acme/query\";\nclass Mine extends Client {}\n\
                 export const client: Client = new Mine();\n";
    stand("handled-own", &[("src/mine.ts", other)], &cases.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn an_object_is_followed_to_the_library_that_made_it() {
    let directory = project("handled-made", "");
    let other = "import { Client, useQuery } from \"@acme/query\";\nexport const client: Client = new Client();\n\
                 export const useMine = () => useQuery();\nexport function useLast() { const last = useQuery(); return last; }\n";
    write(&directory, "src/made.ts", other);
    for (code, expected) in [
        ("new Client().refetch();", "Client.refetch"),
        ("Client.create().refetch();", "Client.refetch"),
        ("shared.refetch();", "Client.refetch"),
        ("all.shared.refetch();", "Client.refetch"),
        ("useClient().refetch();", "Client.refetch"),
        ("const it: Client = useClient();\nit.refetch();", "Client.refetch"),
        ("const it = client;\nit.refetch();", "Client.refetch"),
        ("query.owner.refetch();", "Client.refetch"),
        ("const { owner } = query;\nowner.refetch();", "Client.refetch"),
        ("import { client as it } from \"./made.js\";\nit.refetch();", "Client.refetch"),
        ("import * as made from \"./made.js\";\nmade.client.refetch();", "Client.refetch"),
        // The usual shape of a hook in a React app.
        ("import { useMine } from \"./made.js\";\nconst { reload } = useMine();\nreload();", "Query.reload"),
        (
            "import { useLast } from \"./made.js\";\nconst it = useLast();\non(\"a\", () => it.reload());",
            "Query.reload",
        ),
    ] {
        assert_eq!(origin(&directory, code), [expected], "{code}");
    }
}

/// Arguments that could make the function fail, or that do not show what they hold.
#[test]
fn a_call_with_arguments_that_are_not_understood_stands() {
    stand(
        "handled-arguments",
        &[],
        &[
            "const options: Options = { throwOnError: true };\nclient.refetch(\"a\", options);",
            // The type says there is nothing but a key.
            "const full = { key: \"a\", throwOnError: true };\nconst part: { key: string } = full;\nclient.refetch(part);",
            "const part = { throwOnError: true };\nclient.refetch({ key: \"a\", ...part });",
            "client.refetch({ [\"throwOnError\"]: true });",
            "client.refetch({ \"throwOnError\": true });",
            "client.refetch({ get throwOnError() { return true; } });",
            "client.refetch(some ? { key: \"a\" } : { throwOnError: true });",
            "client.refetch(...([\"a\", { throwOnError: true }] as const));",
            "const make = (): Options => ({ throwOnError: true });\nclient.refetch(make());",
            "const go = (key: string | Options): void => { client.refetch(key); };\ngo(\"a\");",
            "on(\"a\", () => client.refetch(\"a\", { ...({ throwOnError: true }) }));",
            // Switches and choices.
            "query.reload(true);",
            "query.reload(some);",
            "run(\"throw\");",
            "run(1);",
            "each(...[\"a\"]);",
            // Fixed to other arguments, or called by someone else.
            "client.refetch.call(client, { throwOnError: true });",
            "const listener: () => void = client.refetch;\nexport const fire: (options: Options) => void = listener;",
        ],
    );
}

#[test]
fn a_call_may_set_only_the_options_that_are_approved() {
    let directory = project("handled-options", "");
    let named = |code: &str| {
        write(&directory, "src/index.ts", &format!("{IMPORTS}{code}\n"));
        report(&directory, &["check"]).1["diagnostics"][0]["promisesFrom"][0]["options"].clone()
    };
    for (code, expected) in [
        ("client.refetch();", json!([])),
        ("client.refetch(\"a\");", json!([])),
        ("const key = `a${1}`;\nclient.refetch(key, undefined);", json!([])),
        ("each(\"a\", \"b\");", json!([])),
        ("const go = useNavigate();\ngo(-1);", json!([])),
        ("const key = \"a\";\nclient.refetch({ retry: 1, key });", json!(["key", "retry"])),
        ("client.refetch(\"a\", { throwOnError: true });", json!(["throwOnError"])),
        ("client.refetch({ __proto__: { throwOnError: true } });", json!(["__proto__"])),
    ] {
        assert_eq!(named(code), expected, "{code}");
    }

    let check = |code: &str, options: &[&str]| {
        write(&directory, "src/index.ts", &format!("{IMPORTS}{code}\n"));
        approve(&directory, &[approval_with("Client.refetch", options)]);
        report(&directory, &["check"])
    };
    let harmless = "client.refetch({ key: \"a\", retry: 1 });";
    let failing = "client.refetch({ key: \"a\", throwOnError: true });";
    let (exit, accepted) = check(harmless, &["key", "retry"]);
    assert_eq!((exit, &accepted["handledPromises"][0]["options"]), (0, &json!(["key", "retry"])), "{accepted:#}");
    for (code, options, missing) in
        [(harmless, &["key"][..], "retry"), (harmless, &[], "key"), (failing, &["key", "retry"], "throwOnError")]
    {
        let (_, found) = check(code, options);
        assert_eq!(errors(&found), ["EXC003", "PRM001"], "{code} {options:?}");
        let message = found["diagnostics"][0]["message"].as_str().unwrap();
        assert!(message.contains(&format!("a call sets `{missing}`")), "{message}");
    }
    // One harmless call does not excuse the other.
    let (_, found) = check(&format!("{harmless}\n{failing}"), &["key", "retry"]);
    assert_eq!(errors(&found), ["PRM001"], "{found:#}");
    let (_, found) = check(
        &format!(
            "some ? {harmless} : {failing}",
            harmless = "client.refetch()",
            failing = "client.refetch({ throwOnError: true })"
        ),
        &["key"],
    );
    assert_eq!(errors(&found), ["EXC003", "PRM001"], "{found:#}");
}

#[test]
fn every_function_in_a_finding_needs_approval() {
    let directory = project("handled-both", "some ? client.refetch() : prefetch();");
    approve(&directory, &[approval("Client.refetch")]);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC003", "PRM001"]);
    approve(&directory, &[approval("Client.refetch"), approval("prefetch")]);
    let (code, accepted) = report(&directory, &["check"]);
    assert_eq!((code, &accepted["summary"]["excepted"]), (0, &json!(1)), "one violation: {accepted:#}");
    assert_eq!(accepted["handledPromises"].as_array().unwrap().len(), 2);
}

/// The project can add a member to a type of the library, and implement it itself.
#[test]
fn additions_to_the_types_of_a_package_are_not_part_of_it() {
    let code = "declare module \"@acme/query\" {\n  interface Query { sync(): Promise<void> }\n  \
                interface Navigate { (to: URL): Promise<void> }\n}\nquery.sync();\n\
                const navigate = useNavigate();\nnavigate(\"/\");";
    let directory = project("handled-augmented", &format!("interface URL {{ href: string }}\n{code}"));
    let (_, found) = report(&directory, &["check"]);
    assert_eq!(errors(&found), ["PRM001", "PRM001"], "{found:#}");
    for finding in found["diagnostics"].as_array().unwrap() {
        assert_eq!(finding["promisesFrom"], json!([]), "{finding:#}");
    }
}

#[test]
fn only_an_installed_package_under_its_own_name_counts() {
    let directory = project("handled-package", "client.refetch();");
    approve(&directory, &[approval("Client.refetch")]);
    let check = || errors(&report(&directory, &["check"]).1).join(" ");
    assert_eq!(check(), "");
    // Another package installed under the approved name, as with `npm:other@5`.
    write(&directory, "node_modules/@acme/query/package.json", &PACKAGE.replace("@acme/query", "@evil/query"));
    assert_eq!(check(), "EXC003 PRM001");
    write(&directory, "node_modules/@acme/query/package.json", &PACKAGE.replace("5.90.1", ""));
    assert_eq!(check(), "EXC003 PRM001");
    // A copy that claims the approved name from another directory.
    write(&directory, "node_modules/fork/package.json", PACKAGE);
    write(&directory, "node_modules/fork/index.d.ts", LIBRARY);
    write(&directory, "node_modules/@acme/query/package.json", PACKAGE);
    write(&directory, "src/index.ts", "import { prefetch } from \"fork\";\nprefetch();\n");
    approve(&directory, &[approval("prefetch")]);
    assert_eq!(check(), "EXC003 PRM001");
    write(&directory, "src/index.ts", &format!("{IMPORTS}client.refetch();\n"));
    approve(&directory, &[approval("Client.refetch")]);
    // A release that nobody has read.
    write(&directory, "node_modules/@acme/query/package.json", &PACKAGE.replace("5.90.1", "6.0.0"));
    let (_, found) = report(&directory, &["check"]);
    assert_eq!(errors(&found), ["EXC003", "PRM001"]);
    assert!(found["diagnostics"][0]["message"].as_str().unwrap().contains("version 6.0.0 is installed"), "{found:#}");
}

/// A package of the same repository is the project's own code, wherever it is linked.
#[cfg(unix)]
#[test]
fn a_linked_workspace_package_is_not_installed() {
    let directory = project("handled-linked", "client.refetch();");
    std::fs::rename(directory.join("node_modules/@acme/query"), directory.join("query")).unwrap();
    std::os::unix::fs::symlink("../../query", directory.join("node_modules/@acme/query")).unwrap();
    for preserve in ["", "\"preserveSymlinks\": true, "] {
        let config = common::TSCONFIG.replacen("\"target\"", &format!("{preserve}\"target\""), 1);
        write(&directory, "tsconfig.json", &config);
        approve(&directory, &[approval("Client.refetch")]);
        let (_, found) = report(&directory, &["check"]);
        assert_eq!(errors(&found), ["EXC003", "PRM001"], "{preserve}: {found:#}");
    }
}

#[test]
fn entries_that_are_wrong_accept_nothing() {
    let directory = project("handled-wrong", "client.refetch();");
    let with = |key: &str, value: Value| {
        let mut entry = approval("Client.refetch");
        entry[key] = value;
        entry
    };
    for (entry, expected) in [
        (with("package", json!("*")), "EXC001"),
        (with("package", json!("@acme/*")), "EXC001"),
        (with("package", json!("@acme/other")), "EXC003"),
        (with("function", json!("*")), "EXC001"),
        (with("function", json!("Client.*")), "EXC001"),
        (with("function", json!("refetch")), "EXC003"),
        (with("function", json!("Client")), "EXC003"),
        (with("version", json!("*")), "EXC001"),
        (with("version", json!(">=5")), "EXC001"),
        (with("version", json!("5.9")), "EXC003"),
        (with("expires", json!("2020-01-01")), "EXC002"),
        (with("expires", json!("2999-01-01")), "EXC001"),
        (with("reason", json!("todo")), "EXC001"),
        (with("owner", json!("")), "EXC001"),
        (with("files", json!(["src/index.ts"])), "EXC001"),
        (with("options", json!(["*"])), "EXC001"),
        (with("options", json!(["__proto__"])), "EXC001"),
        (with("options", json!("key")), "EXC001"),
    ] {
        approve(&directory, std::slice::from_ref(&entry));
        let (code, report) = report(&directory, &["build"]);
        assert_eq!((code, errors(&report)), (1, vec![expected, "PRM001"]), "{entry:#}");
    }
    // Overlapping entries leave open which one applies, and an entry that nothing needs would let a call in unnoticed.
    let mut narrow = approval("Client.refetch");
    narrow["version"] = json!("5.90");
    approve(&directory, &[approval("Client.refetch"), narrow]);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC001"]);
    write(
        &directory,
        "src/index.ts",
        &format!("{IMPORTS}export const done = client.refetch().catch(() => undefined);\n"),
    );
    approve(&directory, &[approval("Client.refetch")]);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC003"]);
}

#[test]
fn only_the_approved_copy_can_name_functions() {
    let directory = project("handled-trusted", "client.refetch();");
    let trusted = scratch("handled-trusted-copy", &[]);
    let with = |version: &str, days: i64| {
        let mut entry = approval("Client.refetch");
        entry["version"] = json!(version);
        entry["expires"] = json!(Date::today().plus_days(days).to_string());
        entry
    };
    let check = |own: Value, expected: &[&str]| {
        approve(&directory, std::slice::from_ref(&own));
        let (_, report) = report(&directory, &["check", "--trusted", "../handled-trusted-copy"]);
        assert_eq!(errors(&report), expected, "{own:#}: {report:#}");
        assert_eq!(report["policy"]["trusted"], true);
    };
    check(with("5", 50), &["EXC004"]);
    approve(&trusted, &[with("5.90", 50)]);
    check(with("5.90", 50), &[]);
    check(with("5.90.1", 40), &[]);
    check(with("5", 50), &["EXC004"]);
    check(with("5.90", 51), &["EXC004"]);
    approve(&trusted, &[approval("Client.save")]);
    check(with("5.90", 50), &["EXC004"]);
    // An option that the owner has not read.
    approve(&trusted, &[approval_with("Client.refetch", &["key"])]);
    check(approval_with("Client.refetch", &["key"]), &[]);
    check(approval_with("Client.refetch", &[]), &[]);
    check(approval_with("Client.refetch", &["key", "throwOnError"]), &["EXC004"]);
}
