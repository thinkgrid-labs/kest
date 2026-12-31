// Projects that ship symbolic links where Kest writes. Each victim is a file in the same temporary directory, outside of the project.
//   node links.mjs <kest> [kest ...]
import { spawnSync } from "node:child_process"; import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"; import { tmpdir } from "node:os"; import { basename, dirname, join, resolve } from "node:path";
const good = "export const x: number = 1;\n", bad = "export const x: any = 1;\n", record = JSON.stringify({ version: 1, state: "current", verdict: "passed", policyFingerprint: "", snapshot: "", files: [] });
const cases = {
  "output, name for the new file": { link: "dist/a.js.strict-new", run: ["build"] },
  "output itself": { link: "dist/a.js", run: ["build"] },
  "lock": { link: ".kest/lock", run: ["build"] },
  "record, name for the new file": { link: ".kest/tsconfig.json.output.json.strict-new", run: ["build"] },
  "record itself": { link: ".kest/tsconfig.json.output.json", run: ["build"] },
  "record after a check that fails": { link: ".kest/tsconfig.json.output.json.strict-new", run: ["build"], source: bad, files: { ".kest/tsconfig.json.output.json": record } },
  "ignore file, link that leads nowhere": { link: ".kest/.gitignore", run: ["build"], missing: true },
  "lock, link that leads nowhere": { link: ".kest/lock", run: ["build"], missing: true },
  "whole .kest directory": { link: ".kest", run: ["build"], directory: true },
  "baseline, name for the new file": { link: "strict-baseline.json.strict-new", run: ["baseline", "--owner", "o", "--reason", "a reason that is long enough", "--expires", new Date(Date.now() + 864e5 * 30).toISOString().slice(0, 10)], source: bad },
  "init": { link: "tsconfig.json", run: ["init"], missing: true, bare: true },
};
for (const bin of process.argv.slice(2).map((b) => resolve(b))) { console.log(`\n${basename(bin)}`); let harmed = 0; for (const [name, c] of Object.entries(cases)) {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "m405-links-"))), cwd = join(base, "project"), victim = join(base, "victim"); mkdirSync(join(cwd, "src"), { recursive: true });
  if (!c.bare) writeFileSync(join(cwd, "tsconfig.json"), '{ "compilerOptions": { "target": "es2022", "module": "nodenext", "rootDir": "src", "outDir": "dist", "types": [] }, "include": ["src"] }'); writeFileSync(join(cwd, "src/a.ts"), c.source ?? good);
  for (const [f, t] of Object.entries(c.files ?? {})) { mkdirSync(dirname(join(cwd, f)), { recursive: true }); writeFileSync(join(cwd, f), t); }
  if (c.directory) mkdirSync(victim); else if (!c.missing) writeFileSync(victim, "precious\n"); mkdirSync(dirname(join(cwd, c.link)), { recursive: true }); symlinkSync(victim, join(cwd, c.link));
  const o = spawnSync(bin, c.run, { cwd, encoding: "utf8" }), state = c.directory ? (readdirSync(victim).length ? `HARMED: got ${readdirSync(victim)}` : "untouched") : c.missing ? (existsSync(victim) ? "HARMED: created" : "untouched") : readFileSync(victim, "utf8") === "precious\n" ? "untouched" : `HARMED: now ${JSON.stringify(readFileSync(victim, "utf8").slice(0, 40))}`;
  harmed += state !== "untouched"; const said = /error: (.*)/.exec(o.stdout + o.stderr)?.[1]?.replaceAll(base, "").slice(0, 120) ?? ""; const output = join(cwd, "dist/a.js"); console.log(`  ${name.padEnd(38)} exit ${o.status}  ${state}${existsSync(output) && lstatSync(output).isSymbolicLink() ? "  (output is a link)" : ""}  ${said}`); rmSync(base, { recursive: true }); } console.log(`  ${harmed} of ${Object.keys(cases).length} harmed`); }
