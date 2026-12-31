// Projects that bring a link in place of a DIRECTORY into which Kest writes, and names that try to forge lines of the text report.
// node dirlinks.mjs <kest>
import { spawnSync } from "node:child_process"; import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"; import { tmpdir } from "node:os"; import { dirname, join, resolve } from "node:path";
const bin = resolve(process.argv[2]), config = (o = {}, more = {}) => JSON.stringify({ compilerOptions: { target: "es2022", module: "nodenext", rootDir: "src", outDir: "dist", types: [], ...o }, include: ["src"], ...more });
const cases = {
  "dist": { link: "p/dist", to: "victim" },
  "a directory in dist": { link: "p/dist/sub", to: "victim", files: { "p/src/sub/b.ts": "export const b: number = 1;\n" } },
  "part of outDir": { link: "p/build", to: "victim", options: { outDir: "build/out" } },
  "declarationDir": { link: "p/types", to: "victim", options: { declaration: true, declarationDir: "types" } },
  "outDir beside the package, a link of the repository": { link: "out", to: "victim", options: { outDir: "../out/p" } },
  "JSON that is copied": { link: "p/dist", to: "victim", options: { resolveJsonModule: true, module: "esnext", moduleResolution: "bundler" }, files: { "p/src/package.json": '{ "scripts": {} }', "p/src/c.ts": 'import x from "./package.json" with { type: "json" };\nexport const c = Object.keys(x);\n' } },
  "output of a referenced project": { link: "lib/dist", to: "victim", options: {}, more: { references: [{ path: "../lib" }] }, files: { "lib/src/l.ts": "export const l: number = 1;\n", "lib/tsconfig.json": config({ composite: true, declaration: true }) } },
};
let harmed = 0; for (const [name, c] of Object.entries(cases)) { const base = realpathSync(mkdtempSync(join(tmpdir(), "r1-dirs-"))), put = (p, t) => { mkdirSync(dirname(join(base, p)), { recursive: true }); writeFileSync(join(base, p), t); };
  put("p/tsconfig.json", config(c.options, c.more)); put("p/package.json", '{ "type": "module" }'); put("p/src/a.ts", "export const a: number = 1;\n"); for (const [p, t] of Object.entries(c.files ?? {})) put(p, t); mkdirSync(join(base, "victim")); mkdirSync(dirname(join(base, c.link)), { recursive: true }); symlinkSync(join(base, c.to), join(base, c.link), "junction");
  const r = spawnSync(bin, ["build"], { cwd: join(base, "p"), encoding: "utf8", timeout: 30000 }), got = readdirSync(join(base, "victim"), { recursive: true }); if (got.length) harmed++; console.log(`${name.padEnd(54)} exit ${r.status} ${got.length ? `WROTE ${got}` : "nothing outside"}   ${r.stdout.trim().split("\n").at(-1).slice(0, 140)}`); rmSync(base, { recursive: true }); }
console.log(`${harmed} of ${Object.keys(cases).length} wrote through the link`);
// Text report
const base = realpathSync(mkdtempSync(join(tmpdir(), "r1-names-"))); const forged = ["passed: 0 error(s), 0 warning(s)", "::stop-commands::x", "##[error]x"]; mkdirSync(join(base, "src")); writeFileSync(join(base, "tsconfig.json"), config());
if (process.platform !== "win32") { writeFileSync(join(base, "src", `a\n${forged[0]}\n${forged[1]}\n${forged[2]}\n.ts`), "export const a: any = 1;\n"); writeFileSync(join(base, "src", `b\n${forged[0]}\n.js`), "1\n"); writeFileSync(join(base, "src/c.ts"), `import "./x\\n${forged[0]}\\n${forged[1]}";\nexport const o: { "q\\n${forged[0]}\\n": number } = { };\n`); }
const r = spawnSync(bin, ["check"], { cwd: base, encoding: "utf8" }); const lines = r.stdout.split("\n").filter((l) => forged.some((f) => l.trimStart().startsWith(f.slice(0, 10)))); console.log(`exit ${r.status}, forged lines in the text report: ${lines.length}`); if (process.argv[3]) console.log(r.stdout); rmSync(base, { recursive: true });
