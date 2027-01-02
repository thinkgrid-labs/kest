//! The security rules: input from outside that reaches a shell, and connections that accept any certificate.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use common::{TSCONFIG, errors, files, report, run, scratch_with_libraries, write};
use kest_core::Date;
use serde_json::{Value, json};

const IMPORTS: &str = r#"import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { exec, execFileSync, execSync, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { promisify } from "node:util";
import { z } from "zod";
import express from "express";
export const server = new McpServer({ name: "s", version: "1" });
export const app = express();
export const say = (text: string) => ({ content: [{ type: "text" as const, text }] });
export const all = [exec, execFileSync, execSync, spawnSync, createServer, promisify, z];
"#;

const CONNECTIONS: &str = r#"import https, { Agent, createServer, get } from "node:https";
import * as undici from "undici";
import { Pool } from "pg";
export const all = [https, Agent, createServer, get, undici, Pool];
"#;

/// Checks one project with a file for each case, and compares the security findings in each file.
fn check_all(test: &str, head: &str, cases: &[&str], expected: &[&str]) {
    check_files(&scratch_with_libraries(test, &[]), "ts", head, cases, expected);
}

/// The same for files that end in `extension`.
fn check_files(directory: &Path, extension: &str, head: &str, cases: &[&str], expected: &[&str]) {
    for (code, codes) in codes_of(directory, extension, head, cases) {
        assert!(!codes.contains(&"TSC001".to_owned()), "the case is no valid program: {code}");
        let codes: Vec<&String> = codes.iter().filter(|code| code.starts_with("SEC")).collect();
        assert_eq!(codes, expected, "{code}");
    }
}

/// The codes that each case gets.
fn codes_of<'a>(directory: &Path, extension: &str, head: &str, cases: &[&'a str]) -> Vec<(&'a str, Vec<String>)> {
    for (index, code) in cases.iter().enumerate() {
        write(directory, &format!("src/case{index}.{extension}"), &format!("{head}{code}\n"));
    }
    let (_, found) = report(directory, &["check"]);
    assert_eq!(found["error"], Value::Null, "{found:#}");
    let mut codes: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for one in found["diagnostics"].as_array().unwrap() {
        let file = one["location"]["file"].as_str().unwrap_or_default();
        codes.entry(file).or_default().push(one["code"].as_str().unwrap().to_owned());
    }
    let mut take = |index| codes.remove(format!("src/case{index}.{extension}").as_str()).unwrap_or_default();
    cases.iter().enumerate().map(|(index, &code)| (code, take(index))).collect()
}

/// A project of `CommonJS` and ES modules in JavaScript and TypeScript.
fn scratch_with_javascript(test: &str) -> std::path::PathBuf {
    let config = r#"{ "compilerOptions": { "target": "es2022", "module": "nodenext", "lib": ["es2022"], "types": ["node"],
        "allowJs": true, "noEmit": true }, "include": ["src"] }"#;
    let own = "exports.request = (options) => options;\nexports.execSync = (text) => text;\n";
    scratch_with_libraries(test, &[("tsconfig.json", config), ("package.json", "{}"), ("src/own.js", own)])
}

const LOOSE: &str = "{ host: \"a\", rejectUnauthorized: false }";

#[test]
fn input_that_reaches_a_shell_is_reported() {
    check_all(
        "security-shell",
        IMPORTS,
        &[
            "server.tool(\"x\", { h: z.string() }, async ({ h }) => say(execSync(`ping ${h}`)));",
            "server.registerTool(\"x\", { inputSchema: { h: z.string().min(1) } }, async (a) => say(execSync(\"ping \" + a.h)));",
            "const go = promisify(exec);\nserver.tool(\"x\", { h: z.string() }, async ({ h }) => say((await go(`ping ${h}`)).stdout));",
            "createServer((req, res) => { res.end(execSync(`ls ${req.headers[\"x-dir\"]}`)); });",
            "createServer((req, res) => { const { searchParams } = new URL(req.url ?? \"/\", \"http://a\"); res.end(execSync(`ls ${searchParams.get(\"d\")}`)); });",
            "app.get(\"/x\", (req, res) => { res.send(execSync(`ls ${req.query[\"d\"]}`)); });",
            // The other ways to start a shell.
            "app.get(\"/x\", (req, res) => { res.send(spawnSync(\"ls\", [String(req.query[\"d\"])], { shell: true }).stdout); });",
            "app.get(\"/x\", (req, res) => { res.send(execFileSync(\"sh\", [\"-c\", `ls ${req.params[\"d\"]}`])); });",
            // Followed through functions, variables, lists and objects of the project.
            "const low = (c: string) => execSync(c);\nconst high = (d: string) => low(`ls ${d}`);\napp.get(\"/x\", (req, res) => { res.send(high(String(req.query[\"d\"]))); });",
            "app.get(\"/x\", (req, res) => { let c = \"ls\"; if (req.query[\"d\"]) { c += ` ${req.query[\"d\"]}`; } res.send(execSync(c)); });",
            "app.get(\"/x\", (req, res) => { const parts = [\"ls\"]; parts.push(String(req.query[\"d\"])); res.send(execSync(parts.join(\" \"))); });",
            // Nothing that is only said makes a value safe.
            "app.get(\"/x\", (req, res) => { const d = req.query[\"d\"] as \"a\" | \"b\"; res.send(execSync(`ls ${d}`)); });",
            "import { execSync as harmless } from \"node:child_process\";\napp.get(\"/x\", (req, res) => { res.send(harmless(`ls ${req.query[\"d\"]}`)); });",
            "import * as tools from \"child_process\";\nconst { execSync: start } = tools;\napp.get(\"/x\", (req, res) => { res.send(start(`ls ${req.query[\"d\"]}`)); });",
            "app.get(\"/x\", (req, res) => { const d: any = req.query[\"d\"]; res.send(execSync(`ls ${d}`)); });",
            "app.get(\"/x\", (req: any, res: any) => { res.send(execSync(`ls ${req.query.d}`)); });",
            "const sanitize = (text: string): string => text.trim();\napp.get(\"/x\", (req, res) => { res.send(execSync(`ls ${sanitize(String(req.query[\"d\"]))}`)); });",
            "app.get(\"/x\", (req, res) => { /* kest-ignore: checked above */ res.send(execSync(`ls ${req.query[\"d\"]}`)); });",
            // A check of something else, after the use, on another way, or of a value that is replaced.
            "app.get(\"/x\", (req, res) => { if (!/^a$/.test(String(req.query[\"other\"]))) return; res.send(execSync(`ls ${req.query[\"d\"]}`)); });",
            "app.get(\"/x\", (req, res) => { const d = String(req.query[\"d\"]); const out = execSync(`ls ${d}`); if (/^a$/.test(d)) res.send(out); });",
            "app.get(\"/x\", (req, res) => { const d = String(req.query[\"d\"]); if (req.query[\"dry\"]) { if (/^a$/.test(d)) res.send(d); return; } res.send(execSync(`ls ${d}`)); });",
            "app.get(\"/x\", (req, res) => { let d = \"a\"; if (!/^a$/.test(d)) return; d = String(req.query[\"d\"]); res.send(execSync(`ls ${d}`)); });",
        ],
        &["SEC001"],
    );
}

#[test]
fn a_shell_without_input_and_input_without_a_shell_are_fine() {
    check_all(
        "security-shell-fine",
        IMPORTS,
        &[
            "server.tool(\"x\", { h: z.string() }, async ({ h }) => say(execFileSync(\"ping\", [\"--\", h])));",
            "server.tool(\"x\", { h: z.number() }, async ({ h }) => say(execSync(`ping ${h}`)));",
            "server.tool(\"x\", { h: z.enum([\"a\", \"b\"]) }, async ({ h }) => say(execSync(`ping ${h}`)));",
            "server.tool(\"x\", { h: z.string().regex(/^\\w+$/) }, async ({ h }) => say(execSync(`ping ${h}`)));",
            "server.tool(\"x\", { h: z.string().refine((h) => h === \"a\") }, async ({ h }) => say(execSync(`ping ${h}`)));",
            "server.tool(\"x\", { h: z.string() }, async () => say(execSync(\"ping host\")));",
            "app.get(\"/x\", (req, res) => { res.send(execSync(`sleep ${Number(req.query[\"d\"])}`)); });",
            "app.get(\"/x\", (req, res) => { res.send(execSync(req.query[\"all\"] ? \"ls -a\" : \"ls\")); });",
            "const known = new Set([\"a\"]);\napp.get(\"/x\", (req, res) => { const d = String(req.query[\"d\"]); if (!known.has(d)) return; res.send(execSync(`ls ${d}`)); });",
            "const check = (d: string): void => { if (d !== \"a\") throw new Error(\"no\"); };\napp.get(\"/x\", (req, res) => { const d = String(req.query[\"d\"]); check(d); res.send(execSync(`ls ${d}`)); });",
            "app.get(\"/x\", (req, res) => { const d = req.query[\"d\"]; if (typeof d !== \"number\") return; res.send(execSync(`ls ${d}`)); });",
            "app.get(\"/x\", (req, res) => { res.send(spawnSync(\"ls\", [String(req.query[\"d\"])], { shell: false }).stdout); });",
            // The input is an argument of a script that is fixed.
            "app.get(\"/x\", (req, res) => { res.send(execFileSync(\"sh\", [\"-c\", \"ls \\\"$1\\\"\", \"sh\", String(req.query[\"d\"])])); });",
            // Only the name is the same.
            "const own = { execSync: (text: string) => text };\napp.get(\"/x\", (req, res) => { res.send(own.execSync(`ls ${req.query[\"d\"]}`)); });",
            "app.get(\"/x\", (req, res) => { const execSync = (text: string) => text; res.send(execSync(`ls ${req.query[\"d\"]}`)); });",
            // A parameter that nobody is seen to fill, whatever its type is called.
            "export const list = (directory: string) => execSync(`ls ${directory}`);",
            "export const handle = (req: express.Request) => execSync(`ls ${req.query[\"d\"]}`);",
            // What runs first can check anything.
            "app.use((req, res, next) => { if (/^a$/.test(String(req.query[\"d\"]))) next(); else res.send(\"no\"); });\napp.get(\"/x\", (req, res) => { res.send(execSync(`ls ${req.query[\"d\"]}`)); });",
        ],
        &[],
    );
}

/// A handler of Express that gets `d` from outside.
fn handlers(bodies: &[&str]) -> Vec<String> {
    let wrap = |body: &&str| {
        let (before, body) = body.split_once(" ## ").unwrap_or(("", body));
        format!("{before}\napp.get(\"/x\", async (req, res) => {{ const d = String(req.query[\"d\"]); {body} }});")
    };
    bodies.iter().map(wrap).collect()
}

/// Each of these lets a text through that starts a command. All were attacked at run time.
#[test]
fn a_check_that_lets_a_command_through_does_not_count() {
    let cases = handlers(&[
        "if (!/[a-z]+/.test(d)) return; res.send(execSync(`ls ${d}`));",
        "if (!/^https?:\\/\\//.test(d)) return; res.send(execSync(`curl ${d}`));",
        "if (!d.match(/^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$/)) return; res.send(execSync(`mail ${d}`));",
        "if (d.length > 200 || d.includes(\"..\")) return; res.send(execSync(`ls '${d}'`));",
        "if (!d.startsWith(\"/tmp/\") || !d.endsWith(\".txt\")) return; res.send(execSync(`ls ${d}`));",
        "const NAMES = [\"ls\", \"git\"]; ## const [first] = d.split(\" \"); if (!first || !NAMES.includes(first)) return; res.send(execSync(d));",
        "const BAD = [\"rm\", \"sudo\"]; ## if (BAD.some((bad) => d.includes(bad))) return; res.send(execSync(`ls ${d}`));",
        "const BAD = [\"rm\", \"sudo\"]; ## for (const bad of BAD) { if (d.includes(bad)) return; } res.send(execSync(`ls ${d}`));",
        "import path from \"node:path\"; const root = path.resolve(\"data\"); ## const file = path.join(root, d); if (!file.startsWith(root)) return; res.send(execSync(`cat ${file}`));",
        "const isName = async (text: string) => /^\\w+$/.test(text); ## if (!isName(d)) return; res.send(execSync(`ls ${d}`));",
        "const isName = (text: string) => { if (text.length > 99) return false; return /\\w/.test(text); }; ## const ok = isName(d); if (!ok) return; res.send(execSync(`ls ${d}`));",
        "const check = (text: string) => { if (!text.trim()) throw new Error(\"empty\"); if (text.length > 99) throw new Error(\"long\"); return text; }; ## res.send(execSync(`ls ${check(d)}`));",
        "const ok = /^\\w+$/.test(d); if (!ok) console.error(\"odd name\"); res.send(execSync(`ls ${d}`));",
        "if (!/^\\w+$/.test(d) && d.length > 99) return; res.send(execSync(`ls ${d}`));",
        "const line = `ls ${d}`; if (d.length > 99) return; res.send(execSync(line));",
        "res.send(d.length < 99 ? execSync(`ls ${d}`) : \"no\");",
        // Nothing keeps a new line out, or `;` where nothing is in quotes.
        "if (/[;&|`$<>]/.test(d)) return; res.send(execSync(`ls ${d}`));",
        "if (!/^[a-z0-9+-_.]+$/.test(d)) return; res.send(execSync(`ls ${d}`));",
        "if (!/^[\\w.-]+$/m.test(d)) return; res.send(execSync(`ls ${d}`));",
        "const words = d.trim().split(/\\s+/); const [first = \"\"] = words; if (first !== \"ls\" || !words.every((one) => /^[\\w./-]+$/.test(one))) return; res.send(execSync(d));",
        // The number is good, but the text around it goes to the shell.
        "const port = Number.parseInt(d, 10); if (Number.isNaN(port) || port > 65535) return; res.send(execSync(`ls ${d}`));",
        // The check fails, and the code goes on.
        "if (!/^\\w+$/.test(d)) res.status(400).send(\"no\"); execSync(`ls ${d}`);",
        "const check = async (text: string) => { if (!/^\\w+$/.test(text)) throw new Error(\"no\"); }; ## check(d); res.send(execSync(`ls ${d}`));",
        "const check = async (text: string) => { if (!/^\\w+$/.test(text)) throw new Error(\"no\"); }; ## check(d).catch((error) => console.error(error)); res.send(execSync(`ls ${d}`));",
        "try { if (!/^\\w+$/.test(d)) throw new Error(\"no\"); } catch (error) { console.error(error); } res.send(execSync(`ls ${d}`));",
        // Only one of the branches has a check.
        "let file: string; if (d.startsWith(\"/\")) { if (!/^\\/tmp\\/\\w+$/.test(d)) return; file = d; } else { file = `/tmp/${d}`; } res.send(execSync(`ls ${file}`));",
    ]);
    let schemas = [
        "server.tool(\"x\", { h: z.string().regex(/\\w+/) }, async ({ h }) => say(execSync(`ping ${h}`)));",
        "server.tool(\"x\", { h: z.string().max(24) }, async ({ h }) => say(execSync(`ping ${h}`)));",
        "server.tool(\"x\", { h: z.string().startsWith(\"https://\") }, async ({ h }) => say(execSync(`curl ${h}`)));",
        "server.tool(\"x\", { h: z.string().refine((h) => !h.includes(\"..\")) }, async ({ h }) => say(execSync(`ls ${h}`)));",
    ];
    let cases: Vec<&str> = cases.iter().map(String::as_str).chain(schemas).collect();
    check_all("security-weak", IMPORTS, &cases, &["SEC001"]);
}

/// A check can stand between the line that builds a command and the one that runs it.
#[test]
fn a_check_that_keeps_commands_out_counts_until_the_shell_starts() {
    let cases = handlers(&[
        "const line = `ls ${d}`; if (!/^[a-z]+$/.test(d)) return; res.send(execSync(line));",
        "const line = `ls ${d}`; if (d !== \"a\") throw new Error(\"no\"); res.send(execSync(line));",
        "const line = `ls ${d}`; if (/^[a-z]+$/.test(d)) res.send(execSync(line));",
        "const line = `ls ${d}`; res.send(execSync(/^[a-z]+$/.test(d) ? line : \"ls\"));",
        "const parts = [\"ls\", d]; if (!/^[a-z]+$/.test(d)) return; res.send(execSync(parts.join(\" \")));",
        "const run = (line: string) => execSync(line); ## const line = `ls ${d}`; if (!/^[a-z]+$/.test(d)) return; res.send(run(line));",
        "const run = (text: string) => { const line = `ls ${text}`; if (!/^[a-z]+$/.test(text)) return \"\"; return execSync(line); }; ## res.send(run(d));",
        // One good check among weak ones.
        "if (d.length > 99) return; if (!/^[a-z]+$/.test(d)) return; res.send(execSync(`ls ${d}`));",
        "const isName = async (text: string) => /^\\w+$/.test(text); ## if (!(await isName(d))) return; res.send(execSync(`ls ${d}`));",
        // Neither keeps all out, but both together do.
        "if (/[$`]/.test(d)) return; if (/[&;|\\n\\r]/.test(d)) return; res.send(execSync(`ls ${d}`));",
        // The answer is noted somewhere, and asked for later.
        "let ok = false; if (/^[a-z]+$/.test(d)) ok = true; if (!ok) return; res.send(execSync(`ls ${d}`));",
        "const good = new Set<string>(); if (/^[a-z]+$/.test(d)) good.add(d); if (good.size === 0) return; res.send(execSync(`ls ${d}`));",
        // What cannot be tried counts as a check.
        "const shape = new RegExp(\"^[a-z]+$\"); ## if (!shape.test(d)) return; res.send(execSync(`ls ${d}`));",
        "const BAD = [\"rm\"]; BAD.push(\"$\", \"`\", \"&\", \";\", \"|\", \"\\n\"); ## if (BAD.some((bad) => d.includes(bad))) return; res.send(execSync(`ls ${d}`));",
        "const ports: Record<string, { port: number }> = { a: { port: 1 } }; ## console.log(ports[d]!.port); res.send(execSync(`ls ${d}`));",
        // For this shell it was not tried what gets through.
        "if (d.length > 99) return; res.send(execSync(`dir ${d}`, { shell: \"powershell.exe\" }));",
        "if (d.length > 99) return; res.send(execFileSync(\"powershell\", [\"-c\", `dir ${d}`]));",
        "if (d.length > 1) return; res.send(execSync(`ls ${d}`));",
        // The text around the input: in quotes, `;` and a new line start nothing, and nothing at all in a comment or in a
        // text for another program.
        "if (/[&|`$'\"]/.test(d)) return; res.send(execSync(`ls \"${d}\"`));",
        "if (d.includes(\"\\n\")) return; res.send(execSync(`ls # ${d}`));",
        "if (d.includes(\"\\n\") || d === \"END\") return; res.send(execSync(`cat <<'END'\\n${d}\\nEND\\n`));",
        // Something notices the failed check in time.
        "let ok = true; try { if (!/^\\w+$/.test(d)) throw new Error(\"no\"); } catch { ok = false; } if (!ok) return; res.send(execSync(`ls ${d}`));",
        "const check = async (text: string) => { if (!/^\\w+$/.test(text)) throw new Error(\"no\"); }; ## check(d); await Promise.resolve(); res.send(execSync(`ls ${d}`));",
        "const check = async (text: string) => { if (!/^\\w+$/.test(text)) throw new Error(\"no\"); }; declare const process: { exit(code: number): never }; ## check(d).catch(() => process.exit(1)); res.send(execSync(`ls ${d}`));",
        "if (!/^\\w+$/.test(d)) res.status(400).send(\"no\"); if (res.headersSent) return; res.send(execSync(`ls ${d}`));",
        // The function runs after the check that is written below it.
        "declare function setTimeout(run: () => void, after: number): void; ## let bad = false; setTimeout(() => { if (!bad) execSync(`ls ${d}`); }, 0); if (!/^\\w+$/.test(d)) bad = true;",
        "next: for (const one of d) { for (const good of [\"abc\", \"xyz\"]) { if (good.includes(one)) continue next; } return; } res.send(execSync(`ls ${d}`));",
    ]);
    let schemas = [
        "server.tool(\"x\", { h: z.string().regex(/\\w/).regex(/^[a-z]+$/) }, async ({ h }) => say(execSync(`ping ${h}`)));",
        "server.tool(\"x\", { h: z.string().max(1) }, async ({ h }) => say(execSync(`ping ${h}`)));",
        "server.tool(\"x\", { h: z.string().regex(/\\w/) }, async ({ h }) => { if (!/^[a-z]+$/.test(h)) throw new Error(\"no\"); return say(execSync(`ping ${h}`)); });",
    ];
    let cases: Vec<&str> = cases.iter().map(String::as_str).chain(schemas).collect();
    check_all("security-strong", IMPORTS, &cases, &[]);
}

/// The message says which text gets through. A weak check is no part of what an exception is for.
#[test]
fn a_weak_check_is_named_with_a_text_that_passes_it() {
    let code = |check: &str| {
        format!(
            "{IMPORTS}app.get(\"/x\", (req, res) => {{ const d = String(req.query[\"d\"]);\n{check}\nres.send(execSync(`ls ${{d}}`)); }});\n"
        )
    };
    let directory =
        scratch_with_libraries("security-example", &[("src/a.ts", &code("if (!d.startsWith(\"git \")) return;"))]);
    let (status, weak) = report(&directory, &["check"]);
    assert_eq!((status, errors(&weak)), (1, vec!["SEC001"]), "{weak:#}");
    let message = weak["diagnostics"][0]["message"].as_str().unwrap();
    let expected = "input `query.d` of the request to `/x` becomes part of a shell command that `execSync` runs; \
                    the checks before it let `git $(id)'$(id)'&id&\"&id&\"` through";
    assert_eq!(message, expected);
    write(&directory, "src/a.ts", &code(""));
    let (_, open) = report(&directory, &["check"]);
    assert_eq!(errors(&open), ["SEC001"], "{open:#}");
    assert!(!open["diagnostics"][0]["message"].as_str().unwrap().contains("let `"), "{open:#}");
    assert_eq!(open["diagnostics"][0]["fingerprint"], weak["diagnostics"][0]["fingerprint"]);
}

/// A function that is handed on runs at some time. Which value it sees then is not known if there is another one.
#[test]
fn a_value_that_changes_after_the_function_is_not_known() {
    let handler = |body: &str| format!("app.get(\"/x\", (req, res) => {{ {body} res.send(1); }});");
    let later = "declare function later(run: () => unknown): void;\n";
    let found = [
        handler("let c = String(req.query[\"d\"]); later(() => execSync(c));"),
        // These run before the next line does.
        handler("let c = String(req.query[\"d\"]); (() => execSync(c))(); c = \"ls\"; console.log(c);"),
        handler("let c = String(req.query[\"d\"]); [1].forEach(() => { execSync(c); }); c = \"ls\"; console.log(c);"),
    ];
    let fine = [
        handler("let c = String(req.query[\"d\"]); later(() => execSync(c)); c = \"ls\"; console.log(c);"),
        handler("let c = \"ls\"; later(() => execSync(c)); c = String(req.query[\"d\"]); console.log(c);"),
        handler("let c = \"ls\"; [1].forEach(() => { execSync(c); }); c = String(req.query[\"d\"]); console.log(c);"),
        handler("const l = [\"ls\"]; later(() => execSync(l.join())); l.push(String(req.query[\"d\"]));"),
    ];
    let head = format!("{IMPORTS}{later}");
    check_all("security-later", &head, &found.each_ref().map(String::as_str), &["SEC001"]);
    check_all("security-later-fine", &head, &fine.each_ref().map(String::as_str), &[]);
}

/// What stands before one handler says nothing about another.
#[test]
fn only_what_runs_first_can_check() {
    let check = "const check: express.Handler = (req, res, next) => { if (/^a$/.test(String(req.query[\"d\"]))) next(); else res.send(\"no\"); };\n";
    let use_it = "app.get(\"/x\", (req, res) => { res.send(execSync(`ls ${req.query[\"d\"]}`)); });\n";
    check_all(
        "security-middleware",
        IMPORTS,
        &[
            &format!("{check}{use_it}app.use(check);"),
            &format!("{check}app.get(\"/y\", check, (_, res) => {{ res.send(1); }});\n{use_it}"),
            &format!("{check}const other = express.Router();\nother.use(check);\n{use_it}"),
            &format!("app.use((req, res, next) => {{ console.log(req.headers[\"host\"]); next(); }});\n{use_it}"),
        ],
        &["SEC001"],
    );
}

/// How a wrapper hands the request on, written in ways that real projects use.
const WRAPPERS: [&str; 7] = [
    "const wrap = (run: Run): express.Handler => (req, res, next) => { run(req, res, next).catch(next); };\n",
    "const wrap = (run: Run): express.Handler => async (q, s, next) => { try { await run(q, s, next); } catch (e) { next(e); } };\n",
    "const wrap = (run: Run): express.Handler => (...args) => { Promise.resolve(run(...args)).catch(args[args.length - 1] as express.Next); };\n",
    "const wrap = (run: Run): express.Handler => { return function (...args) { run.apply(undefined, args).catch(args[2]); }; };\n",
    "const inner = (run: Run): express.Handler => (req, res, next) => { run(req, res, next).catch(next); };\nconst wrap = (run: Run) => inner(run);\n",
    "function wrap(run: Run): express.Handler { return (req, res, next) => { if (!req.headers[\"x\"]) { res.send(\"no\"); return; } run(req, res, next).catch(next); }; }\n",
    "const wrap = (run: Run): express.Handler => (req, res, next) => { run({ query: req.query } as express.Request, res, next).catch(next); };\n",
];
const RUN: &str = "type Run = (req: express.Request, res: express.Response, next: express.Next) => Promise<void>;\n";
const SHOW: &str = "async (req, res) => { res.send(execSync(`ls ${req.query[\"d\"]}`)); }";
const CHECK: &str = "if (!/^[a-z]+$/.test(String(req.query[\"d\"]))) { res.send(\"no\"); return; }";

#[test]
fn a_handler_gets_what_its_wrapper_passes_on() {
    let mut routes = Vec::new();
    for wrapper in WRAPPERS {
        routes.push(format!("{RUN}{wrapper}app.get(\"/x\", wrap({SHOW}));"));
        // What another route does with the same wrapper says nothing about this one.
        routes.push(format!(
            "{RUN}{wrapper}app.get(\"/a\", wrap(async (req, res) => {{ {CHECK} res.send(1); }}));\nconst show = wrap({SHOW});\napp.get(\"/x\", show);"
        ));
        // A middleware that gets another object may check that, so nothing is said about what comes after it.
        if !wrapper.contains("{ query") {
            routes.push(format!(
                "{RUN}{wrapper}app.use(wrap(async (_req, _res, next) => {{ next(); }}));\napp.get(\"/x\", wrap({SHOW}));"
            ));
        }
    }
    let plain = WRAPPERS[0];
    // A header says nothing about the rest, and an answer without `return` stops nothing.
    routes.push(format!(
        "{RUN}{plain}app.use((req, res, next) => {{ if (req.get(\"x-role\") === \"user\") next(); else res.send(\"no\"); }});\napp.get(\"/x\", wrap({SHOW}));"
    ));
    let answers = CHECK.replace(" return;", "");
    routes.push(format!(
        "{RUN}{plain}app.get(\"/x\", wrap(async (req, res) => {{ {answers} res.send(execSync(`ls ${{req.query[\"d\"]}}`)); }}));"
    ));
    let routes: Vec<&str> = routes.iter().map(String::as_str).collect();
    check_all("security-wrapped", IMPORTS, &routes, &["SEC001"]);

    let directory = scratch_with_javascript("security-wrapped-files");
    let wrap =
        "export const wrap = (run) => (req, res, next) => { Promise.resolve(run(req, res, next)).catch(next); };\n";
    write(&directory, "src/wrap.mjs", wrap);
    let head = "import express from \"express\";\nimport { execSync } from \"node:child_process\";\nimport { wrap } from \"./wrap.mjs\";\nexport const app = express();\n";
    check_files(&directory, "mjs", head, &[&format!("app.get(\"/x\", wrap({SHOW}));")], &["SEC001"]);
}

#[test]
fn a_wrapper_that_checks_or_keeps_the_request_is_fine() {
    let plain = WRAPPERS[0];
    let mut routes = vec![
        // Another function gets the handler, or nothing does, or something else comes instead of the request.
        format!(
            "{RUN}const wrap = (run: Run): express.Handler => (_req, res, next) => {{ run({{ query: {{ d: \"a\" }} }} as unknown as express.Request, res, next).catch(next); }};\napp.get(\"/x\", wrap({SHOW}));"
        ),
        format!(
            "{RUN}const wrap = (_run: Run): express.Handler => (_req, res) => {{ res.send(1); }};\napp.get(\"/x\", wrap({SHOW}));"
        ),
        format!("{RUN}const wrap = (run: Run) => [run];\nexport const list = wrap({SHOW});"),
        format!(
            "{RUN}const wrap = (run: Run): express.Handler => (req, res, next) => {{ {CHECK} run(req, res, next).catch(next); }};\napp.get(\"/x\", wrap({SHOW}));"
        ),
        format!(
            "{RUN}const wrap = (run: Run): express.Handler => (...args) => {{ const [req, res] = args; {CHECK} run(...args).catch(args[2]); }};\napp.get(\"/x\", wrap({SHOW}));"
        ),
        format!(
            "{RUN}let wrap = (run: Run): express.Handler => (req, res, next) => {{ run(req, res, next).catch(next); }};\nwrap = (_run) => (_req, res) => {{ res.send(1); }};\napp.get(\"/x\", wrap({SHOW}));"
        ),
        format!(
            "{RUN}{plain}{{ const wrap = (_run: Run): express.Handler => (_req, res) => {{ res.send(1); }}; app.get(\"/x\", wrap({SHOW})); }}\nexport const outer = wrap;"
        ),
    ];
    for wrapper in WRAPPERS {
        routes.push(format!("{RUN}{wrapper}app.get(\"/x\", wrap(async (req, res) => {{ {CHECK} res.send(execSync(`ls ${{req.query[\"d\"]}}`)); }}));"));
        let check = format!("async (req, res, next) => {{ {CHECK} next(); }}");
        routes.push(format!("{RUN}{wrapper}app.use(wrap({check}));\napp.get(\"/x\", wrap({SHOW}));"));
        routes.push(format!("{RUN}{wrapper}app.get(\"/x\", wrap({check}), wrap({SHOW}));"));
    }
    let strict = "(req) => /^[a-z]+$/.test(String(req.query[\"d\"]))";
    let needs = format!(
        "{RUN}type Good = (req: express.Request) => boolean;\n\
         const need = (good: Good) => (run: Run): express.Handler => (req, res, next) => {{ if (!good(req)) {{ res.send(\"no\"); return; }} run(req, res, next).catch(next); }};\n\
         app.get(\"/a\", need(() => true)(async (_req, res) => {{ res.send(1); }}));\n"
    );
    let gate = format!("async (req, res, next) => {{ {CHECK} next(); }}");
    routes.extend([
        // The check of this call, and not that of the first one.
        format!("{needs}app.get(\"/x\", need({strict})({SHOW}));"),
        // Two layers of the same wrapper are two functions.
        format!("{RUN}{plain}app.use(wrap(wrap({gate}) as unknown as Run));\napp.get(\"/x\", wrap({SHOW}));"),
        // The answer of the check goes to the handler, or the handler gives back what runs later.
        format!("{RUN}const wrap = (run: (req: express.Request, res: express.Response, good: boolean) => void): express.Handler => (req, res) => {{ run(req, res, /^[a-z]+$/.test(String(req.query[\"d\"]))); }};\napp.get(\"/x\", wrap((req, res, good) => {{ if (!good) return; res.send(execSync(`ls ${{req.query[\"d\"]}}`)); }}));"),
        format!("const wrap = (make: (req: express.Request, res: express.Response) => () => void): express.Handler => (req, res) => {{ const run = make(req, res); {CHECK} run(); }};\napp.get(\"/x\", wrap((req, res) => () => {{ res.send(execSync(`ls ${{req.query[\"d\"]}}`)); }}));"),
        // An answer of the project itself can stop the handler.
        format!("{RUN}const wrap = (run: Run): express.Handler => (req, res, next) => {{ const own = {{ send: (text: unknown) => {{ res.send(text); throw new Error(\"sent\"); }} }} as unknown as express.Response; run(req, own, next).catch(() => undefined); }};\napp.get(\"/x\", wrap(async (req, res) => {{ {} res.send(execSync(`ls ${{req.query[\"d\"]}}`)); }}));", CHECK.replace(" return;", "")),
        // Other functions see all arguments.
        format!("{RUN}const check: express.Handler = (req, res) => {{ {CHECK} }};\nconst wrap = (run: Run): express.Handler => (...args) => {{ check(...args); run(...args).catch(args[2]); }};\napp.get(\"/x\", wrap({SHOW}));"),
    ]);
    let routes: Vec<&str> = routes.iter().map(String::as_str).collect();
    check_all("security-wrapped-fine", IMPORTS, &routes, &[]);
}

/// For a wrapped handler, whatever may run before it counts. One without a wrapper is judged as before.
#[test]
fn a_check_before_a_wrapped_handler_counts_wherever_it_is_registered() {
    let head = format!(
        "{IMPORTS}{RUN}{}const check: express.Handler = (req, res, next) => {{ {CHECK} next(); }};\n",
        WRAPPERS[0]
    );
    let route = format!("app.get(\"/x\", wrap({SHOW}));");
    check_all(
        "security-before",
        &head,
        &[
            &format!("app.use(check);\n{route}"),
            &format!("app.get(\"/x\", check);\n{route}"),
            &format!("app.get(\"/X/\", check);\n{route}"),
            &format!("app.get(\"/:any\", check);\n{route}"),
            &format!("guard(app);\n{route}\nfunction guard(to: express.Router) {{ to.use(check); }}"),
            &format!("const guards = express.Router();\nguards.use(check);\napp.use(guards);\n{route}"),
            &format!(
                "app.use((req, res, next) => {{ if (/^.x.d=[a-z]+$/.test(req.url)) next(); else res.send(\"no\"); }});\n{route}"
            ),
            &format!("app.use((req, _res, next) => {{ req.query = {{ d: \"a\" }}; next(); }});\n{route}"),
        ],
        &[],
    );
    check_all(
        "security-before-open",
        &head,
        &[
            &format!("{route}\napp.use(check);"),
            &format!("app.get(\"/y\", check);\n{route}"),
            &format!(
                "app.use((req, res, next) => {{ console.log(req.url); if (req.headers[\"host\"]) next(); else res.send(\"no\"); }});\n{route}"
            ),
            // What a function adds to another router says nothing about this one.
            &format!("const guard = (to: express.Router) => {{ to.use(check); }};\nguard(express.Router());\n{route}"),
        ],
        &["SEC001"],
    );
}

/// Pipes and guards apply to a whole project, so each case is one.
#[test]
fn a_nest_route_passes_what_it_gets_unless_something_checks_it() {
    let head = "import { Controller, Get, ParseIntPipe, Query, UseGuards } from \"@nestjs/common\";\n\
                import { execSync } from \"node:child_process\";\nexport const all = [ParseIntPipe, UseGuards];\n";
    let class = |name: &str, decorators: &str, parameter: &str| {
        format!(
            "{head}@Controller()\nexport class {name} {{ {decorators} @Get() list({parameter}) {{ return execSync(`ls ${{d}}`); }} }}"
        )
    };
    let service = |inject: &str, name: &str| {
        format!(
            "{head}import {{ Inject, Injectable }} from \"@nestjs/common\";\nexport const more = Inject;\n\
             @Injectable()\nexport class Service {{ run(d: string) {{ return execSync(`ls ${{d}}`); }} }}\n\
             @Controller()\nexport class Main {{ constructor({inject}private readonly service: {name}) {{}}\n\
             @Get() list(@Query(\"d\") d: string) {{ return this.service.run(d); }} }}"
        )
    };
    for (index, (code, expected)) in [
        (class("A", "", "@Query(\"d\") d: string"), &["SEC001"][..]),
        (class("B", "", "@Query(\"d\") d: number"), &["SEC001"]),
        (class("C", "", "@Query(\"d\", ParseIntPipe) d: number"), &[]),
        (class("D", "@UseGuards({})", "@Query(\"d\") d: string"), &[]),
        (class("E", "", "d: string"), &[]),
        (service("", "Service"), &["SEC001"]),
        (service("@Inject(Service) ", "Service"), &["SEC001"]),
        (service("@Inject(\"other\") ", "Service"), &[]),
    ]
    .iter()
    .enumerate()
    {
        check_all(&format!("security-nest-{index}"), "", &[code], expected);
    }
}

#[test]
fn a_connection_that_accepts_any_certificate_is_reported() {
    check_all(
        "security-tls",
        CONNECTIONS,
        &[
            "https.request({ host: \"a\", rejectUnauthorized: false }).end();",
            "get(\"https://a\", { rejectUnauthorized: false });",
            "export const agent = new Agent({ keepAlive: true, rejectUnauthorized: false });",
            "export const agent = new undici.Agent({ connect: { rejectUnauthorized: false } });",
            "export const pool = new Pool({ host: \"a\", ssl: { rejectUnauthorized: false } });",
            "const base = { rejectUnauthorized: false };\nhttps.get({ host: \"a\", ...base });",
            "const options: https.RequestOptions = { host: \"a\" };\noptions.rejectUnauthorized = false;\nhttps.get(options);",
            "https.get({ host: \"a\", ...(process.env[\"LOCAL\"] ? { rejectUnauthorized: false } : {}) });",
            "const connect = (extra: https.RequestOptions) => https.get({ host: \"a\", ...extra });\nconnect({ rejectUnauthorized: false });",
            "https.get({ host: \"a\", rejectUnauthorized: false as boolean });",
            "process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";",
            "process.env[\"NODE_TLS_REJECT_UNAUTHORIZED\"] = \"0\";",
        ],
        &["SEC002"],
    );
}

#[test]
fn a_setting_that_opens_no_connection_is_fine() {
    check_all(
        "security-tls-fine",
        CONNECTIONS,
        &[
            "https.get({ host: \"a\", rejectUnauthorized: true });",
            "https.get({ host: \"a\", ca: \"certificate\" });",
            // A server asks clients for a certificate, and says here that it is optional.
            "createServer({ requestCert: true, rejectUnauthorized: false }, (_, res) => { res.end(); });",
            "export const unused = { rejectUnauthorized: false };",
            "https.get({ host: \"a\", ...{ rejectUnauthorized: false }, rejectUnauthorized: true });",
            "const options: https.RequestOptions = { rejectUnauthorized: false };\noptions.rejectUnauthorized = true;\nhttps.get(options);",
            "const options: https.RequestOptions = { rejectUnauthorized: false };\ndelete options.rejectUnauthorized;\nhttps.get(options);",
            "const own = { get: (options: object) => options };\nown.get({ rejectUnauthorized: false });",
            "{ class Agent { constructor(readonly options: object) {} }\nconsole.log(new Agent({ rejectUnauthorized: false })); }",
            "const open = (o: https.RequestOptions) => { if (o.rejectUnauthorized === false) throw new Error(\"no\"); https.get(o); };\nopen({ rejectUnauthorized: false });",
            "export const pool = (at: { host: string } | string) => typeof at === \"string\" ? new Pool({ connectionString: at }) : new Pool(at);",
            "process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"1\";",
            "process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";\ndelete process.env.NODE_TLS_REJECT_UNAUTHORIZED;",
            "const process = { env: {} as Record<string, string> };\nprocess.env[\"NODE_TLS_REJECT_UNAUTHORIZED\"] = \"0\";",
        ],
        &[],
    );
}

/// `const name = require("library")` is an import for the compiler in JavaScript, and a variable in TypeScript.
#[test]
fn a_library_is_known_however_it_is_loaded() {
    let tls = [
        "const https = require(\"https\");\nhttps.request(LOOSE);",
        "let https = require(\"node:https\");\nhttps.request(LOOSE);",
        "var https = require(\"https\"), other = 1;\nhttps.request(LOOSE);",
        "let https;\nhttps = require(\"https\");\nhttps.request(LOOSE);",
        "const { request } = require(\"https\");\nrequest(LOOSE);",
        "let { request } = require(\"https\");\nrequest(LOOSE);",
        "var { get, request: go } = require(\"node:https\");\ngo(LOOSE);",
        "const go = require(\"https\").request;\ngo(LOOSE);",
        "require(\"https\").request(LOOSE);",
        "const https = require(\"https\");\nconst same = https;\nsame.request(LOOSE);",
        "const https = require(\"https\");\nconst { request } = https;\nrequest(LOOSE);",
        // What is taken out first stays the function of the library, and `get` does not go through `request`.
        "const https = require(\"https\");\nconst { request } = https;\nhttps.request = https.get;\nrequest(LOOSE);",
        "const https = require(\"https\");\nhttps.request = https.get;\nhttps.get(LOOSE);",
        "const { Agent } = require(\"https\");\nmodule.exports = new Agent({ rejectUnauthorized: false });",
        "module.exports = () => { const https = require(\"https\"); https.request(LOOSE); };",
        "exports.a = () => { const https = require(\"https\"); https.request(LOOSE); };\nexports.b = () => { const https = require(\"./own.js\"); return https; };",
        "const { env } = require(\"process\");\nenv.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";",
    ]
    .map(|code| code.replace("LOOSE", LOOSE));
    let tls: Vec<&str> = tls.iter().map(String::as_str).collect();
    let directory = scratch_with_javascript("security-required");
    check_files(&directory, "js", "", &tls, &["SEC002"]);
    check_files(&directory, "cjs", "", &tls, &["SEC002"]);
    // TypeScript does not resolve packages that are loaded so, but the modules of Node.js need no resolving.
    check_files(&scratch_with_javascript("security-required-ts"), "cts", "export {};\n", &tls[4..11], &["SEC002"]);
    let created = "import { createRequire } from \"node:module\";\nconst require = createRequire(import.meta.url);\n";
    check_files(&scratch_with_javascript("security-created"), "mjs", created, &tls[..9], &["SEC002"]);
    let packages = [
        "const { Pool } = require(\"pg\");\nmodule.exports = new Pool({ ssl: { rejectUnauthorized: false } });",
        "const undici = require(\"undici\");\nmodule.exports = new undici.Agent({ connect: { rejectUnauthorized: false } });",
    ];
    check_files(&scratch_with_javascript("security-required-packages"), "js", "", &packages, &["SEC002"]);
    let shell = [
        "const { execSync } = require(\"child_process\");\nconst app = require(\"express\")();\napp.get(\"/x\", (req, res) => { res.send(execSync(\"ls \" + req.query.d)); });",
        "const cp = require(\"node:child_process\"), express = require(\"express\");\nconst router = express.Router();\nrouter.get(\"/x\", (req, res) => { res.send(cp.execSync(`ls ${req.query.d}`)); });\nmodule.exports = router;",
        "const run = require(\"util\").promisify(require(\"child_process\").exec);\nconst http = require(\"http\");\nhttp.createServer((req, res) => { run(\"ls \" + req.url).then(() => res.end(), () => res.end()); });",
        "const { McpServer } = require(\"@modelcontextprotocol/sdk/server/mcp.js\");\nconst { execSync } = require(\"child_process\");\nconst { z } = require(\"zod\");\nconst server = new McpServer({ name: \"s\", version: \"1\" });\nserver.tool(\"x\", { h: z.string() }, async ({ h }) => ({ content: [{ type: \"text\", text: execSync(`ping ${h}`) }] }));",
    ];
    check_files(&scratch_with_javascript("security-required-shell"), "js", "", &shell, &["SEC001"]);
}

/// Without the types of Node.js, nothing declares `require`. It still loads libraries, unless the project defines it.
#[test]
fn require_needs_no_types() {
    let directory = scratch_with_javascript("security-untyped");
    let config = r#"{ "compilerOptions": { "module": "nodenext", "lib": ["es2022"], "types": [], "allowJs": true, "noEmit": true },
        "include": ["src"] }"#;
    write(&directory, "tsconfig.json", config);
    write(
        &directory,
        "src/https.d.ts",
        "declare module \"https\" { export function request(options: object): void }\n",
    );
    let use_it = format!("const https = require(\"https\");\nhttps.request({LOOSE});");
    let own = format!("function require(name) {{ return {{ request: () => name }}; }}\n{use_it}");
    for (code, codes) in codes_of(&directory, "cjs", "", &[&use_it, &own]) {
        assert_eq!(codes.contains(&"SEC002".to_owned()), code == use_it, "{code}: {codes:?}");
    }
}

/// `{ shell }` once stopped the whole check, and so did a method or an accessor of that name.
#[test]
fn options_can_be_written_in_every_way() {
    let directory = scratch_with_javascript("security-options");
    let options = [
        "{ shell }",
        "{ shell: shell }",
        "{ \"shell\": true }",
        "{ ...{ shell } }",
        "{ [\"shell\"]: true }",
        "{ get shell() { return true; } }",
    ];
    let calls: Vec<String> = options
        .iter()
        .map(|options| {
            format!(
                "const shell = true;\nexpress().get(\"/\", (req) => {{ spawn(`ls ${{req.query.a}}`, {options}); }});"
            )
        })
        .collect();
    let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
    for (extension, head) in [
        ("cjs", "const { spawn } = require(\"child_process\");\nconst express = require(\"express\");\n"),
        ("mts", "import { spawn } from \"node:child_process\";\nimport express from \"express\";\n"),
    ] {
        let found = codes_of(&directory, extension, head, &calls);
        let reported = |codes: &[String]| codes.contains(&"SEC001".to_owned());
        // A computed name and an accessor are not followed.
        let expected = [true, true, true, true, false, false];
        let found: Vec<bool> = found.iter().map(|(_, codes)| reported(codes)).collect();
        assert_eq!(found, expected, "{extension}");
    }
}

/// `child_process/` is the installed package of that name, and `child_process` is always the module of Node.js.
#[test]
fn a_package_with_the_name_of_a_module_is_another_library() {
    let directory = scratch_with_javascript("security-same-name");
    let package = "{ \"name\": \"https\", \"version\": \"1.0.0\", \"main\": \"index.js\" }";
    write(&directory, "node_modules/https/package.json", package);
    write(&directory, "node_modules/https/index.js", "exports.request = (options) => options;\n");
    let other = [
        format!("const {{ request }} = require(\"https/\");\nrequest({LOOSE});"),
        format!("require(\"https/index.js\").request({LOOSE});"),
        format!("import(\"https/index.js\").then((https) => {{ https.request({LOOSE}); }}, () => {{}});"),
    ];
    let other: Vec<&str> = other.iter().map(String::as_str).collect();
    check_files(&directory, "cjs", "", &other, &[]);
    let own = format!("const {{ request }} = require(\"https\");\nrequest({LOOSE});");
    check_files(&directory, "js", "", &[&own], &["SEC002"]);
    // The packages of another directory can be others. The modules of Node.js are the same everywhere.
    let elsewhere = "import { createRequire } from \"node:module\";\n\
                     const require = createRequire(\"/stubs/index.js\");\n";
    let package =
        "const { Pool } = require(\"pg\");\nexport const pool = new Pool({ ssl: { rejectUnauthorized: false } });";
    let directory = scratch_with_javascript("security-elsewhere");
    check_files(&directory, "mjs", elsewhere, &[package], &[]);
    check_files(&directory, "mjs", elsewhere, &[&own], &["SEC002"]);
    let here = elsewhere.replace("\"/stubs/index.js\"", "import.meta.url");
    check_files(&directory, "mjs", &here, &[package], &["SEC002"]);
}

/// None of these calls the library that it seems to call. Some are no valid programs for the compiler, which takes
/// `let name = require(...)` for an import that nobody can assign to. Node.js runs them.
#[test]
fn what_only_looks_like_a_library_is_fine() {
    let cases = [
        // Another `require`.
        "function require(name) { return { request: () => name }; }\nconst https = require(\"https\");\nhttps.request(LOOSE);",
        "module.exports = (require) => { const https = require(\"https\"); https.request(LOOSE); };",
        "{ const require = (name) => ({ request: () => name }); const https = require(\"https\"); https.request(LOOSE); }",
        "require = (name) => ({ request: () => name });\nconst https = require(\"https\");\nhttps.request(LOOSE);",
        // Another module, or one that is not known.
        "const https = require(\"./own.js\");\nhttps.request(LOOSE);",
        "const { request } = require(\"./own.js\");\nrequest(LOOSE);",
        "const name = [\"ht\", \"tps\"].join(\"\");\nconst https = require(name);\nhttps.request(LOOSE);",
        "const https = { request: (options) => options };\nhttps.request(LOOSE);",
        // Another value for the same name.
        "let https = require(\"https\");\nhttps = { request: (options) => options };\nhttps.request(LOOSE);",
        "let https = require(\"https\");\nconst mock = () => { https = require(\"./own.js\"); };\nmock();\nhttps.request(LOOSE);",
        "let { request } = require(\"https\");\nrequest = (options) => options;\nrequest(LOOSE);",
        "var https = require(\"https\");\nvar https = require(\"./own.js\");\nhttps.request(LOOSE);",
        "var https = require(\"https\");\nvar https = { request: (options) => options };\nhttps.request(LOOSE);",
        "const { request = (options) => options } = require(\"https\");\nrequest(LOOSE);",
        // Another function in the library.
        "const https = require(\"https\");\nhttps.request = (options) => options;\nhttps.request(LOOSE);",
        "const https = require(\"https\");\nhttps.request = (options) => options;\nconst { request } = https;\nrequest(LOOSE);",
        "const https = require(\"https\");\nObject.assign(https, { request: (options) => options });\nhttps.request(LOOSE);",
        "Object.defineProperty(require(\"https\"), \"request\", { value: (options) => options });\nconst { request } = require(\"https\");\nrequest(LOOSE);",
        // The same name somewhere else. The compiler knows only one of the two in a function.
        "const https = require(\"https\");\nmodule.exports = (https) => { https.request(LOOSE); };",
        "if (process.env.A) { const https = require(\"https\"); https.get({ host: \"a\" }); } else { const https = require(\"./own.js\"); https.request(LOOSE); }",
        "const https = { request: (options) => options };\n{ const https = require(\"https\"); https.get({ host: \"a\" }); }\nhttps.request(LOOSE);",
    ]
    .map(|code| code.replace("LOOSE", LOOSE));
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    for (test, extension, head) in [("security-other-js", "js", ""), ("security-other-ts", "cts", "export {};\n")] {
        for (code, codes) in codes_of(&scratch_with_javascript(test), extension, head, &cases) {
            assert!(!codes.iter().any(|code| code.starts_with("SEC")), "{extension}: {code}: {codes:?}");
        }
    }
}

/// The programs behind these cases were attacked at run time: in the first list a command or a connection gets through.
#[test]
fn a_replacement_that_may_reach_the_library_hides_nothing() {
    const ROUTE: &str =
        "\napp.get(\"/x\", (req, res) => { cp.exec(\"ls \" + req.query.d, (error, out) => { res.send(out); }); });";
    const FAKE: &str = "(command, done) => { done(null, \"fake\"); }";
    let is_reported = |test: &str, extension: &str, head: &str, tail: &str, cases: &[&str], rule: &str| {
        let cases: Vec<String> = cases.iter().map(|code| code.replace("FAKE", FAKE) + tail).collect();
        let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
        codes_of(&scratch_with_javascript(test), extension, head, &cases)
            .into_iter()
            .map(|(code, codes)| (code.to_owned(), codes.iter().any(|one| one == rule)))
            .collect::<Vec<_>>()
    };
    let open = [
        "cp.exec = cp.exec;",
        "cp.exec = cp.exec.bind(cp);",
        "const real = cp.exec;\ncp.exec = (command, done) => real(command, done);",
        "const real = cp.exec;\ncp.exec = FAKE;\ncp.exec = real;",
        "const real = { exec: cp.exec };\ncp.exec = FAKE;\nfor (const name of [\"exec\"]) cp[name] = real[name];",
        "if (process.env.TEST) cp.exec = FAKE;",
        "process.env.TEST && (cp.exec = FAKE);",
        "const fake = () => { cp.exec = FAKE; };",
        "cp.exec ??= FAKE;",
        "cp.exec = (command, done) => { done(null, cp.execSync(command)); };",
        "cp.exec = function (command, done) { done(null, this.execSync(command)); };",
        "cp.exec = (command, done) => { done(null, require(\"child_process\").execSync(command)); };",
        "const run = cp.execSync;\nconst inner = (command) => run(command);\ncp.exec = (command, done) => { done(null, inner(command)); };",
        "Object.assign(cp, { label: \"commands\" });",
        "const real = cp.exec;\nObject.assign(cp, { exec: (command, done) => real(command, done) });",
        "const fakes = { exec: FAKE };\nfakes.exec = cp.exec;\nObject.assign(cp, fakes);",
        "Object.defineProperty(cp, \"exec\", { writable: false });",
        "Object.defineProperty(cp, \"exec\", { value: cp.exec });",
        "Reflect.set(cp, \"exec\", cp.exec);",
        "const fake = FAKE;\nObject.defineProperties(fake, Object.getOwnPropertyDescriptors(cp.exec));\ncp.exec = fake;",
        // Whoever gets the module can put the real function back.
        "const real = cp.exec;\ncp.exec = FAKE;\nconst box = { cp };\nbox.cp.exec = real;",
        "const real = cp.exec;\ncp.exec = FAKE;\nfor (const one of [cp]) one.exec = real;",
        "const real = cp.exec;\ncp.exec = FAKE;\n(function () { this.exec = real; }).call(cp);",
        "const real = cp.exec;\ncp.exec = FAKE;\nlet same;\nsame = cp;\nsame.exec = real;",
        "cp.exec = FAKE;\nrequire(\"./restore\")(cp);",
        "cp.exec = FAKE;\nrequire(\"./restore\")(require(\"child_process\"));",
    ];
    let shut = [
        "cp.exec = FAKE;",
        "{ cp.exec = FAKE; }",
        "function off(command, done) { done(null, \"off\"); }\ncp.exec = off;",
        "const calls = [];\ncp.exec = (command, done) => { calls.push(command); done(null, String(calls.length)); };",
        "const fake = (run) => (...all) => run(...all);\ncp.exec = fake(FAKE);",
        "const same = require(\"child_process\");\nsame.exec = FAKE;",
        "cp.exec = (command, done) => { process.nextTick(() => done(null, \"\")); };",
        "class Off extends Error { constructor() { super(\"off\"); this.name = \"Off\"; } }\ncp.exec = () => { throw new Off(); };",
        "Object.assign(cp, { exec: FAKE });",
        "const fakes = { exec: FAKE };\nObject.assign(cp, fakes);",
        "Object.defineProperty(cp, \"exec\", { value: FAKE });",
        "Object.defineProperty(cp, \"exec\", { get: () => FAKE });",
        "Reflect.set(cp, \"exec\", FAKE);",
        "const { execFile } = cp;\nconst same = cp;\nsame.exec = FAKE;\nsame.execSync(\"ls\");",
        "function a(command, done) { b(command, done); }\nfunction b(command, done) { command ? a(\"\", done) : done(null, \"\"); }\ncp.exec = a;",
    ];
    let required = "const app = require(\"express\")();\nconst cp = require(\"child_process\");\n";
    let imported = "import express from \"express\";\nimport cp from \"node:child_process\";\nconst app = express();\n";
    for (test, extension, head) in
        [("security-replaced", "cjs", required), ("security-replaced-import", "mjs", imported)]
    {
        // An ES module has no `require`.
        let of = |cases: &[&'static str]| -> Vec<&'static str> {
            cases.iter().copied().filter(|code| extension == "cjs" || !code.contains("require(")).collect()
        };
        for (code, found) in is_reported(test, extension, head, ROUTE, &of(&open), "SEC001") {
            assert!(found, "{extension}: {code}");
        }
        for (code, found) in is_reported(test, extension, head, ROUTE, &of(&shut), "SEC001") {
            assert!(!found, "{extension}: {code}");
        }
    }

    // A client of `pg` connects only in `connect`, which it takes from the prototype.
    let client = "\nmodule.exports = async () => { const client = new Client({ ssl: { rejectUnauthorized: false } }); await client.connect(); };";
    let head = "const { Client } = require(\"pg\");\n";
    let open = [
        "",
        "Client.prototype.query = async () => [];",
        "const real = Client.prototype.connect;\nClient.prototype.connect = function () { return real.call(this); };",
        "Client.prototype.connect = function () { return this.open(); };",
        "if (process.env.TEST) Client.prototype.connect = async () => {};",
        "Client.prototype.connect = async () => {};\nrequire(\"./restore\")(Client);",
    ];
    for (code, found) in is_reported("security-prototype", "cjs", head, client, &open, "SEC002") {
        assert!(found, "{code}");
    }
    let shut = [
        "Client.prototype.connect = async () => {};",
        "Client.prototype.connect = async function () { this.isFake = true; };",
    ];
    for (code, found) in is_reported("security-prototype-fake", "cjs", head, client, &shut, "SEC002") {
        assert!(!found, "{code}");
    }
}

/// The search for replacements must not start again for each operation: such sources took minutes.
#[test]
fn many_replacements_are_looked_at_in_full() {
    let operations =
        (0..1500).map(|i| format!("exports.o{i} = () => https.request({LOOSE});\n")).collect::<Vec<_>>().concat();
    let chain = (0..1500).map(|i| format!("const g{i} = () => g{}();\n", i + 1)).collect::<Vec<_>>().concat();
    let cases = [
        format!("{}{operations}", "https.request = () => {};\n".repeat(1500)),
        format!("{chain}const g1500 = () => {{}};\nhttps.request = g0;\n{operations}"),
        format!("https.request = () => {{}};\n{}{operations}", "https.get;\n".repeat(5000)),
        format!("https.request = () => {{}};\n{}https{}.get;\n{operations}", "(".repeat(500), ")".repeat(500)),
        format!("https.request = () => {{}};\nmodule.exports.https = https;\n{operations}"),
    ];
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let head = "const https = require(\"https\");\n";
    let found = codes_of(&scratch_with_javascript("security-many-replaced"), "cjs", head, &cases);
    // Only in the last one can somebody put the real function back.
    let reported: Vec<usize> =
        found.iter().map(|(_, codes)| codes.iter().filter(|code| *code == "SEC002").count()).collect();
    assert_eq!(reported, [0, 0, 0, 0, 1500]);
}

/// `nodemailer` asks for `url` and `pool` first. Tried with versions 6 to 11: only what is fine here never connects.
#[test]
fn a_mail_that_is_only_written_opens_no_connection() {
    const OFF: &str = "tls: { rejectUnauthorized: false }";
    let fine = [
        "createTransport({ jsonTransport: true, OFF });",
        "createTransport({ OFF, streamTransport: true });",
        "const options = { jsonTransport: true, OFF };\ncreateTransport(options);",
    ];
    let reported = [
        "createTransport({ OFF });",
        "createTransport({ pool: true, OFF });",
        "createTransport({ jsonTransport: true, pool: true, OFF });",
        "createTransport({ streamTransport: true, url: \"smtps://a\", OFF });",
        "createTransport({ jsonTransport: false, OFF });",
        "createTransport({ jsonTransport: Boolean(process.env.TEST), OFF });",
        "createTransport({ jsonTransport: true, ...{ jsonTransport: false }, OFF });",
        "createTransport(process.env.TEST ? { jsonTransport: true } : { OFF });",
        "const options = { jsonTransport: true, OFF };\noptions.jsonTransport = false;\ncreateTransport(options);",
        "const options = { jsonTransport: true, OFF };\nconst change = (it) => { it.jsonTransport = false; };\nchange(options);\ncreateTransport(options);",
        "export const options = { jsonTransport: true, OFF };\ncreateTransport(options);",
    ];
    let written = |cases: &[&str]| cases.iter().map(|code| code.replace("OFF", OFF)).collect::<Vec<_>>();
    let (fine, reported) = (written(&fine), written(&reported));
    for (test, extension, head) in [
        ("security-mail-required", "cjs", "const { createTransport } = require(\"nodemailer\");\n"),
        ("security-mail-imported", "mjs", "import { createTransport } from \"nodemailer\";\n"),
        ("security-mail-typed", "ts", "import { createTransport } from \"nodemailer\";\n"),
        (
            "security-mail-default",
            "ts",
            "import nodemailer from \"nodemailer\";\nconst { createTransport } = nodemailer;\n",
        ),
    ] {
        let has_exports = extension != "cjs";
        let of = |cases: &'_ [String]| -> Vec<String> {
            cases.iter().filter(|code| has_exports || !code.contains("export ")).cloned().collect()
        };
        for (cases, expected) in [(of(&fine), &[][..]), (of(&reported), &["SEC002"][..])] {
            let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
            for (code, codes) in codes_of(&scratch_with_javascript(test), extension, head, &cases) {
                let found: Vec<&String> = codes.iter().filter(|code| code.starts_with("SEC")).collect();
                assert_eq!(found, expected, "{test}: {code}");
            }
        }
    }
}

/// Options that the file puts together, and a transport of its own. Each was run against a server with a bad certificate:
/// what is fine never connects, and the rest does.
#[test]
fn mail_settings_that_certainly_open_no_connection_are_fine() {
    const HEAD: &str = "const nodemailer = require(\"nodemailer\");\nconst tls = require(\"tls\");\n";
    let fine = [
        // Spread from constants.
        "const preview = { streamTransport: true };\nMAIL({ OFF, ...preview }).sendMail({});",
        "const first = { jsonTransport: true };\nconst preview = { ...first, buffer: true };\nconst mail = MAIL({ ...preview, OFF });\nmail.sendMail({});\nmail.close();\nexports.other = { ...preview };",
        // Assigned right before.
        "const options = { OFF };\noptions.streamTransport = true;\nconst mail = MAIL(options);\nmail.sendMail({});",
        "const options = { OFF, jsonTransport: false };\noptions[\"jsonTransport\"] = true;\n{ MAIL(options).sendMail({}); }",
        // A transport of its own.
        "MAIL({ OFF, send(mail, done) { done(null, mail.message.getEnvelope()); } }).sendMail({});",
        "const memory = () => ({ OFF, send: (mail, done) => done(null, mail.data) });\nMAIL(memory()).sendMail({});",
    ];
    let reported = [
        // A spread that another one takes back, or that is not always there.
        "const preview = { jsonTransport: true };\nMAIL({ OFF, ...preview, ...{ jsonTransport: false } }).sendMail({});",
        "const preview = { jsonTransport: true };\nMAIL({ OFF, ...preview, ...{ pool: true } }).sendMail({});",
        "const preview = { jsonTransport: true };\nMAIL({ OFF, ...(process.env.TEST && preview) }).sendMail({});",
        "const preview = { jsonTransport: true };\nconst same = preview;\nsame.jsonTransport = false;\nMAIL({ OFF, ...preview }).sendMail({});",
        "const preview = { jsonTransport: true };\ndelete preview.jsonTransport;\nMAIL({ OFF, ...preview }).sendMail({});",
        "let preview = { jsonTransport: true };\npreview = {};\nMAIL({ OFF, ...preview }).sendMail({});",
        "MAIL({ OFF, ...preview }).sendMail({});\nvar preview = { jsonTransport: true };",
        "const preview = { jsonTransport: true };\nMAIL({ __proto__: { pool: true }, OFF, ...preview }).sendMail({});",
        // An assignment that may not run, that another one takes back, or that does nothing.
        "const options = { OFF };\nif (process.env.TEST) options.jsonTransport = true;\nMAIL(options).sendMail({});",
        "const options = { OFF };\nprocess.env.TEST && (options.jsonTransport = true);\nMAIL(options).sendMail({});",
        "const options = { OFF };\ntry { JSON.parse(\"{\"); options.jsonTransport = true; } catch {}\nMAIL(options).sendMail({});",
        "const options = { OFF };\nconst on = () => { options.jsonTransport = true; };\nMAIL(options).sendMail({});\non();",
        "const options = { OFF };\nMAIL(options).sendMail({});\noptions.jsonTransport = true;",
        "const options = { OFF };\nsetTimeout(() => { options.jsonTransport = false; });\noptions.jsonTransport = true;\nMAIL(options).sendMail({});",
        "const options = { OFF };\noptions.jsonTransport = true;\nfor (const _ of [1, 2]) { MAIL(options).sendMail({}); options.jsonTransport = false; }",
        "const options = { set jsonTransport(value) {}, OFF };\noptions.jsonTransport = true;\nMAIL(options).sendMail({});",
        "const options = { get host() { this.jsonTransport = false; return \"a\"; }, OFF };\noptions.jsonTransport = true;\nMAIL(options).sendMail({});",
        // The options and the transport can be read back.
        "const preview = { jsonTransport: true };\nconst mail = MAIL({ OFF, ...preview });\nmail.sendMail({});\ntls.connect(mail.options.tls);",
        "const preview = { jsonTransport: true };\nmodule.exports = MAIL({ OFF, ...preview });",
        "const mail = MAIL({ OFF, send() {} });\nmail.transporter.send = null;",
        // A transport of its own that gets hold of these settings, or that is none.
        "MAIL({ OFF, send() { tls.connect(this.tls); } }).sendMail({});",
        "MAIL({ OFF, send(mail) { tls.connect(mail.mailer.transporter.tls); } }).sendMail({});",
        "MAIL({ OFF, send({ mailer }) { tls.connect(mailer.transporter.tls); } }).sendMail({});",
        "const relay = (mail) => tls.connect(mail.mailer.transporter.tls);\nMAIL({ OFF, send(mail) { relay(mail); } }).sendMail({});",
        "MAIL({ OFF, send() { tls.connect(arguments[0].mailer.transporter.tls); } }).sendMail({});",
        "MAIL({ OFF, send: process.env.SEND }).sendMail({});",
        "MAIL({ OFF, send() {}, ...{ send: undefined } }).sendMail({});",
        "const make = () => { if (process.env.TEST) { return { OFF, send() {} }; } return { OFF }; };\nMAIL(make()).sendMail({});",
    ];
    for (cases, expected) in [(&fine[..], &[][..]), (&reported[..], &["SEC002"][..])] {
        let cases: Vec<String> = cases
            .iter()
            .map(|code| code.replace("MAIL(", "nodemailer.createTransport("))
            .map(|code| code.replace("OFF", "tls: { rejectUnauthorized: false }"))
            .collect();
        let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
        for (code, codes) in codes_of(&scratch_with_javascript("security-mail-built"), "cjs", HEAD, &cases) {
            let found: Vec<&String> = codes.iter().filter(|code| code.starts_with("SEC")).collect();
            assert_eq!(found, expected, "{code}");
        }
    }
}

const HELPER: &str =
    "import { execSync } from \"node:child_process\";\nexport const run = (command: string) => execSync(command);\n";

/// A project with one operation in `src/run.ts`, and the tools in `src/index.ts` that reach it.
fn tools(test: &str, tools: &[(&str, &str)]) -> std::path::PathBuf {
    let directory = scratch_with_libraries(test, &[("src/run.ts", HELPER)]);
    write_tools(&directory, tools);
    directory
}

fn write_tools(directory: &Path, tools: &[(&str, &str)]) {
    let mut text =
        "import { McpServer } from \"@modelcontextprotocol/sdk/server/mcp.js\";\nimport { z } from \"zod\";\n\
                    import { run } from \"./run.js\";\nconst server = new McpServer({ name: \"s\", version: \"1\" });\n"
            .to_owned();
    for (tool, field) in tools {
        writeln!(
            text,
            "server.tool(\"{tool}\", {{ {field}: z.string() }}, async (a) => ({{ content: [{{ type: \"text\", text: run(`ls ${{a.{field}}}`) }}] }}));"
        )
        .unwrap();
    }
    write(directory, "src/index.ts", &text);
}

fn accept(directory: &Path, violations: &[&Value]) {
    let entries: Vec<Value> = violations
        .iter()
        .map(|one| {
            json!({
                "rule": one["code"], "file": one["location"]["file"], "fingerprint": one["fingerprint"], "count": 1,
                "reason": "only our own team can call it", "owner": "platform team",
                "expires": Date::today().plus_days(30).to_string(),
            })
        })
        .collect();
    write(directory, "strict-exceptions.json", &json!({ "version": 1, "exceptions": entries }).to_string());
}

/// The line of the operation stays the same in all of these. Who can reach it does not.
#[test]
fn an_exception_is_for_one_origin() {
    let directory = tools("security-origin", &[("list", "path")]);
    let (code, first) = report(&directory, &["check"]);
    assert_eq!((code, errors(&first)), (1, vec!["SEC001"]), "{first:#}");
    let violation = first["diagnostics"][0].clone();
    assert_eq!(violation["location"]["file"], "src/run.ts");
    let roles: Vec<&str> =
        violation["related"].as_array().unwrap().iter().map(|one| one["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["comesFromHere", "passesHere"], "{violation:#}");
    assert!(violation["message"].as_str().unwrap().contains("input `path` of the MCP tool `list`"), "{violation:#}");
    accept(&directory, &[&violation]);
    assert_eq!(report(&directory, &["check"]).0, 0);

    // Lines above it, in either file, change nothing.
    write(&directory, "src/run.ts", &format!("// a comment\n\n{HELPER}"));
    assert_eq!(report(&directory, &["check"]).0, 0);
    // Another tool, another field, or a second one that joins.
    for changed in [&[("show", "path")][..], &[("list", "name")], &[("list", "path"), ("show", "path")]] {
        write_tools(&directory, changed);
        let (code, found) = report(&directory, &["build"]);
        assert_eq!((code, errors(&found)), (1, vec!["EXC003", "SEC001"]), "{changed:?}: {found:#}");
        assert!(!directory.join("dist").exists());
    }
    write_tools(&directory, &[("list", "path")]);
    assert_eq!(report(&directory, &["check"]).0, 0);
}

/// The same line twice needs a decision for both.
#[test]
fn each_operation_is_counted() {
    let one = "createServer((req, res) => { execSync(`ls ${req.url}`); res.end(); });\n";
    let head = "import { execSync } from \"node:child_process\";\nimport { createServer } from \"node:http\";\n";
    let directory = scratch_with_libraries("security-twice", &[("src/index.ts", &format!("{head}{one}"))]);
    let (_, first) = report(&directory, &["check"]);
    assert_eq!(errors(&first), ["SEC001"], "{first:#}");
    accept(&directory, &[&first["diagnostics"][0]]);
    assert_eq!(report(&directory, &["check"]).0, 0);
    write(&directory, "src/index.ts", &format!("{head}{one}{one}"));
    assert_eq!(errors(&report(&directory, &["check"]).1), ["SEC001"]);
}

/// A migration baseline records security findings like others, and does not grow with a new origin.
#[test]
fn a_baseline_does_not_cover_a_new_origin() {
    let directory = tools("security-baseline", &[("list", "path")]);
    let day = Date::today().plus_days(30).to_string();
    let write_baseline = ["baseline", "--owner", "platform team", "--reason", "adopting the rules", "--expires", &day];
    assert_eq!(run(&directory, &write_baseline).status.code(), Some(0));
    let (code, found) = report(&directory, &["check", "--migration"]);
    assert_eq!((code, &found["strict"]), (0, &json!(false)), "{found:#}");
    assert_eq!(report(&directory, &["check"]).0, 1, "a baseline is never a strict pass");
    write_tools(&directory, &[("show", "path")]);
    let (code, found) = report(&directory, &["check", "--migration"]);
    assert!(code == 1 && errors(&found).contains(&"SEC001"), "{found:#}");
}

/// What a branch adds to the exceptions counts for nothing until the approved copy has it.
#[test]
fn a_security_exception_needs_approval() {
    let directory = tools("security-trusted", &[("list", "path")]);
    let (_, first) = report(&directory, &["check"]);
    write(&directory, "approved/README", "nothing is approved here\n");
    accept(&directory, &[&first["diagnostics"][0]]);
    let (code, found) = report(&directory, &["check", "--trusted", "approved"]);
    assert!(code == 1, "{found:#}");
}

#[test]
fn settings_do_not_switch_the_security_rules_off() {
    let bad = "process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";\nexport {};\n";
    for options in
        ["\"strict\": false", "\"noCheck\": true", "\"skipLibCheck\": true", "\"plugins\": [{ \"name\": \"x\" }]"]
    {
        let config = TSCONFIG.replacen("\"target\"", &format!("{options}, \"target\""), 1).replacen(
            "[]",
            "[\"node\"], \"lib\": [\"es2022\"]",
            1,
        );
        let directory =
            scratch_with_libraries("security-settings", &[("tsconfig.json", &config), ("src/index.ts", bad)]);
        let (code, found) = report(&directory, &["build"]);
        assert!(code == 1 && errors(&found).contains(&"SEC002"), "{options}: {found:#}");
        assert!(!directory.join("dist").exists());
    }
}

/// Too much to follow is no pass and no finding. Nothing is written, and the file is named.
#[test]
fn an_incomplete_check_is_no_verdict() {
    let sum = vec!["h"; 6000].join(" + ");
    let many = "  execSync(c);\n".repeat(5000);
    let writes = (0..200).fold(String::new(), |mut text, index| {
        writeln!(text, "  c += h + \"{index}\";").unwrap();
        text
    });
    let head = "import { execSync } from \"node:child_process\";\nimport { createServer } from \"node:http\";\n\
                createServer((req, res) => {\n  const h = String(req.url);\n  let c = \"\";\n";
    for (name, body) in [("sum", format!("  execSync({sum});\n  c = h;\n")), ("many", format!("{writes}{many}"))] {
        let text = format!("{head}{body}  res.end(c);\n}});\n");
        let directory = scratch_with_libraries(&format!("security-budget-{name}"), &[("src/index.ts", &text)]);
        let before = files(&directory);
        let (code, found) = report(&directory, &["build"]);
        assert_eq!((code, &found["status"]), (3, &json!("error")), "{found:#}");
        let reason = "`src/index.ts` is too large or too deeply nested to follow the values in it";
        assert!(found["error"].as_str().unwrap().ends_with(&format!(": {reason}")), "{found:#}");
        assert_eq!(files(&directory), before);
    }
}

/// The order of threads, files and hashes does not show.
#[test]
fn the_same_project_gets_the_same_report() {
    let directory = tools("security-same", &[("list", "path"), ("show", "path"), ("find", "name"), ("tree", "root")]);
    for index in 0..12 {
        write(
            &directory,
            &format!("src/more{index}.ts"),
            &format!(
                "{IMPORTS}app.get(\"/{index}\", (req, res) => {{ let c = \"\"; if (req.query[\"a\"]) c = String(req.query[\"b\"]); else c = String(req.params[\"d\"]); res.send(execSync(c + req.headers[\"x\"])); }});\n"
            ),
        );
    }
    let first = run(&directory, &["check", "--format", "json"]);
    assert_eq!(first.status.code(), Some(1));
    for _ in 0..5 {
        assert_eq!(run(&directory, &["check", "--format", "json"]).stdout, first.stdout);
    }
}
