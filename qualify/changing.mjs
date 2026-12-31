// A source file changes all the time while `kest build` runs. Never may a build pass and write the bad version, or say "passed" for text
// that was never checked. node changing.mjs <kest> [runs]
import { spawn } from "node:child_process"; import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"; import { tmpdir } from "node:os"; import { join, resolve } from "node:path";
const bin = resolve(process.argv[2]), runs = Number(process.argv[3] ?? 40), base = mkdtempSync(join(tmpdir(), "m405-changing-")), count = {}; let wrong = 0;
const config = (more = {}) => JSON.stringify({ compilerOptions: { target: "es2022", module: "nodenext", rootDir: "src", outDir: "dist", types: [], ...more.options }, include: ["src"], references: more.references }), good = 'export const x: number = 1;\n', bad = 'export const x: any = "BAD";\n';
const filler = Array.from({ length: 1500 }, (_, i) => `export const f${i} = (a: number): number => { const b = a + ${i}; return b * 2; };`).join("\n");
for (const kind of ["one project", "a referenced project"]) for (const every of [1, 7, 40]) for (let r = 0; r < runs / 6; r++) {
  const cwd = join(base, `${kind.length}-${every}-${r}`), lib = kind === "one project" ? cwd : join(cwd, "lib"), app = kind === "one project" ? cwd : join(cwd, "app");
  for (const d of new Set([lib, app])) mkdirSync(join(d, "src"), { recursive: true });
  writeFileSync(join(lib, "src/a.ts"), good); writeFileSync(join(lib, "src/big.ts"), filler); writeFileSync(join(lib, "tsconfig.json"), config(lib === app ? {} : { options: { composite: true, declaration: true } }));
  if (lib !== app) { writeFileSync(join(app, "src/b.ts"), 'import { x } from "../../lib/src/a.js";\nexport const y: number = x;\n'); writeFileSync(join(app, "tsconfig.json"), config({ references: [{ path: "../lib" }] })); }
  let n = 0, ended = false; const child = spawn(bin, ["build", "--format", "json"], { cwd: app }); let out = ""; child.stdout.on("data", (d) => (out += d)); const done = new Promise((ok) => child.on("close", ok));
  const flip = async () => { while (!ended) { writeFileSync(join(lib, "a.tmp"), n++ % 2 ? good : bad); renameSync(join(lib, "a.tmp"), join(lib, "src/a.ts")); await new Promise((ok) => setTimeout(ok, every)); } }; const flipping = flip(); const code = await done; ended = true; await flipping;
  const report = JSON.parse(out), why = (report.incomplete ?? []).map((i) => i.reason).join() + (report.error ?? ""), written = existsSync(join(lib, "dist/a.js")) ? readFileSync(join(lib, "dist/a.js"), "utf8") : "", isBad = written.includes("BAD"), found = report.diagnostics.some((d) => d.code === "ANY001");
  if (isBad || (code === 0 && (!written || found)) || (code !== 0 && written)) { wrong++; console.log("WRONG", kind, every, code, { isBad, found }, why.slice(0, 200)); }
  const label = `${kind}: exit ${code}${/changed/.test(JSON.stringify(report)) ? ", a file changed" : found ? ", ANY001" : ""}`; count[label] = (count[label] ?? 0) + 1; }
rmSync(base, { recursive: true }); console.log(count); console.log(`${wrong} wrong`);
