//! The JSON report and the explanations, as a program or an agent uses them.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeSet;
use std::fs;

use common::{TSCONFIG, copy, errors, fixtures, json, names, project, report, run, scratch, write};
use kest_core::Rule;
use serde_json::Value;

/// Checks `value` against the subset of JSON Schema that `schema/report.schema.json` uses. Unlike JSON Schema, it
/// refuses fields the schema does not describe, so that a new field cannot be left undocumented.
fn validate(value: &Value, schema: &Value, root: &Value, at: &str) {
    if let Some(name) = schema["$ref"].as_str() {
        return validate(value, root.pointer(name.trim_start_matches('#')).unwrap(), root, at);
    }
    if let Some(options) = schema["oneOf"].as_array() {
        // Only used for "nothing or this".
        if !value.is_null() {
            validate(value, &options[1], root, at);
        }
        return;
    }
    if let Some(expected) = schema.get("const") {
        assert_eq!(value, expected, "{at}");
    }
    if let Some(allowed) = schema["enum"].as_array() {
        assert!(allowed.contains(value), "{at}: {value}");
    }
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    match &schema["type"] {
        Value::Null => {}
        Value::Array(allowed) => assert!(allowed.contains(&kind.into()), "{at}: {value}"),
        one => assert_eq!(one, kind, "{at}: {value}"),
    }
    if let Value::Array(items) = value {
        for item in items {
            validate(item, &schema["items"], root, &format!("{at}[]"));
        }
    }
    if let Value::Object(fields) = value {
        let described: BTreeSet<&String> = schema["properties"].as_object().unwrap().keys().collect();
        assert_eq!(fields.keys().collect::<BTreeSet<_>>(), described, "{at}");
        assert_eq!(schema["required"].as_array().unwrap().len(), described.len(), "{at}: every field is always there");
        for (name, field) in fields {
            validate(field, &schema["properties"][name], root, &format!("{at}.{name}"));
        }
    }
}

#[test]
fn every_report_matches_the_schema() {
    let schema = fs::read_to_string(fixtures().join("../schema/report.schema.json")).unwrap();
    let schema: Value = serde_json::from_str(&schema).unwrap();
    for fixture in names("invalid").iter().chain(&names("valid")) {
        let directory = project(fixture, "schema");
        validate(&report(&directory, &["build"]).1, &schema, &schema, fixture);
    }
    for args in [&["check", "-p", "missing"][..], &["nonsense"], &["check", "--memory", "64"], &["explain", "nope"]] {
        validate(&report(&project("valid/promises", "schema-error"), args).1, &schema, &schema, "error");
    }
    // One with an entry in every list that says what was accepted.
    let library = r#"{ "name": "lib", "version": "1.0.0", "types": "index.d.ts" }"#;
    let code = "import { warm } from \"lib\";\nwarm();\nexport const a: any = 1;\n";
    let directory = scratch("schema-accepted", &[("src/index.ts", code), ("node_modules/lib/package.json", library)]);
    write(&directory, "node_modules/lib/index.d.ts", "export declare function warm(): Promise<void>;\n");
    let (_, before) = report(&directory, &["check"]);
    validate(&before, &schema, &schema, "with a function to approve");
    let any = &before["diagnostics"].as_array().unwrap().iter().find(|one| one["code"] == "ANY001").unwrap();
    let terms = serde_json::json!({ "reason": "tests the report", "owner": "o", "expires": kest_core::Date::today() });
    let with = |mut entry: Value| {
        entry.as_object_mut().unwrap().extend(terms.as_object().unwrap().clone());
        entry
    };
    let any = with(
        serde_json::json!({ "rule": "ANY001", "file": "src/index.ts", "count": 1, "fingerprint": any["fingerprint"] }),
    );
    let warm = with(serde_json::json!({ "package": "lib", "version": "1", "function": "warm" }));
    let file = serde_json::json!({ "version": 1, "exceptions": [any], "handledPromises": [warm] });
    write(&directory, "strict-exceptions.json", &file.to_string());
    let (code, accepted) = report(&directory, &["check"]);
    assert_eq!((code, &accepted["summary"]["excepted"]), (0, &2.into()), "{accepted:#}");
    validate(&accepted, &schema, &schema, "with accepted violations");
}

/// The advice is only worth something if following it works.
#[test]
fn examples_are_wrong_and_right_as_claimed() {
    let context = "import { user as save } from \"./context.js\";\nimport { data, id, names, parse, report, start, stop, \
                   text, users } from \"./context.js\";\nimport type { Config, User } from \"./context.js\";\n";
    let library = "export interface User { name: string }\nexport interface Config { port: number }\n\
        export declare const user: () => Promise<void>;\nexport const report = (error: unknown): void => { start(); };\n\
        export const start = (): void => {};\nexport const stop = (): void => {};\n\
        export const names: string[] = [];\nexport const id = \"1\";\nexport const text = \"{}\";\n\
        export const users = new Map<string, User>();\nexport const data: unknown = undefined;\n\
        export const parse = (text: string): number => text.length;\n\
        declare global { namespace JSX { interface IntrinsicElements { button: { onClick: () => void } } interface Element {} } }\n";
    let guard = "const isConfig = (value: unknown): value is Config =>\n  typeof value === \"object\" && value !== null \
                 && \"port\" in value && typeof value.port === \"number\";\n";
    let config = TSCONFIG.replacen("\"target\"", "\"jsx\": \"preserve\", \"target\"", 1);
    let security = "import { McpServer } from \"@modelcontextprotocol/sdk/server/mcp.js\";\nimport { z } from \"zod\";\n\
        import { exec, execFile } from \"node:child_process\";\nimport { promisify } from \"node:util\";\n\
        import { readFile } from \"node:fs/promises\";\nimport https from \"node:https\";\n\
        const execAsync = promisify(exec);\nconst execFileAsync = promisify(execFile);\nconst host = \"example.com\";\n\
        const read = (): void => {};\nconst server = new McpServer({ name: \"s\", version: \"1\" });\n";
    let approval = serde_json::json!({ "version": 1, "typeTests": [{ "file": "src/example.tsx", "owner": "docs",
        "reason": "shows how a type test works", "expires": kest_core::Date::today().plus_days(9) }] });
    let check = |rule: Rule| {
        let Some((wrong, right)) = rule.example() else { return };
        let (mut config, mut context) = (config.clone(), context);
        if matches!(rule, Rule::ShellInjection | Rule::UnverifiedTls) {
            config = config.replacen("\"types\": []", "\"types\": [\"node\"], \"lib\": [\"es2022\"]", 1);
            context = security;
        }
        let given = [("tsconfig.json", config.as_str()), ("src/context.ts", library)];
        let directory = scratch(&format!("examples-{}", rule.code()), &given);
        copy(&fixtures().join("libraries"), &directory.join("node_modules"));
        write(&directory, "package.json", "{ \"type\": \"module\" }");
        if rule == Rule::TypeTest {
            write(&directory, "strict-exceptions.json", &approval.to_string());
        }
        for (code, is_right) in [(wrong, false), (right, true)] {
            let code = match rule {
                Rule::Fallthrough => format!("switch (text as string) {{\n{code}\n}}"),
                Rule::UnsafeAny => format!("{guard}{code}"),
                Rule::MisusedPromise => format!("const button = {code};"),
                _ => code.to_owned(),
            };
            write(&directory, "src/example.tsx", &format!("{context}{{\n{code}\n}}\nexport {{}};\n"));
            let (_, report) = report(&directory, &["check"]);
            let found = errors(&report).into_iter().collect::<BTreeSet<_>>();
            assert_eq!(found.contains(rule.code()), !is_right, "{}: {report:#} in\n{code}", rule.code());
            assert!(!is_right || found.is_empty(), "{}: {report:#} in\n{code}", rule.code());
        }
    };
    // Each has a directory of its own, so a few can run at once.
    for rules in Rule::ALL.chunks(4) {
        std::thread::scope(|scope| {
            for rule in rules {
                scope.spawn(|| check(*rule));
            }
        });
    }
}

#[test]
fn a_code_from_the_report_can_be_explained() {
    let directory = scratch("explain", &[]);
    for code in ["PRM002", "prm002", "TS18048"] {
        let output = run(&directory, &["explain", code]);
        assert_eq!(output.status.code(), Some(0));
        assert!(String::from_utf8(output.stdout).unwrap().contains("Right:"));
    }
    let explained = json(&run(&directory, &["explain", "PRM002", "--format", "json"]));
    assert_eq!((&explained["code"], &explained["acceptedBy"]), (&"PRM002".into(), &"exception".into()));
    assert_eq!(run(&directory, &["explain", "XYZ999"]).status.code(), Some(2));
}

/// Nothing in a report depends on the machine's clock, the thread schedule or where the project is.
#[test]
fn reports_do_not_depend_on_the_directory() {
    let reports: BTreeSet<String> = ["a", "b/c"]
        .iter()
        .flat_map(|place| {
            let directory = project("invalid/unsafe-any", &format!("place/{place}"));
            [(); 2].map(|()| report(&directory, &["check"]).1.to_string())
        })
        .collect();
    assert_eq!(reports.len(), 1);
    let snapshots: BTreeSet<String> = ["a", "b/c"]
        .iter()
        .map(|place| {
            let directory = project("valid/references", &format!("place/{place}"));
            // Otherwise the compiler looks for one further up, and finds what this machine happens to have there.
            write(&directory, "package.json", "{}");
            report(&directory, &["check"]).1["snapshot"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(snapshots.len(), 1);
}
