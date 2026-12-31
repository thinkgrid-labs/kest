// Whether settings and imports of a project can lead Kest to another computer. Windows only: this machine is asked through its
// own network name. Nothing is cleaned up, since this runs on a machine that is thrown away. node network.mjs <kest>
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const bin = resolve(process.argv[2]);
const base = realpathSync.native(mkdtempSync(join(tmpdir(), "network-")));
const back = String.fromCharCode(92);
const forms = {
  slashes: { sign: "/", root: "//localhost/" },
  backslashes: { sign: back, root: `${back}${back}localhost${back}` },
};
const places = ["extends", "files", "include", "references", "typeRoots", "paths", "import", "reference comment"];

for (const [form, { sign, root }] of Object.entries(forms)) {
  for (const place of places) {
    const own = join(base, `${form}-${place.replace(" ", "-")}`);
    const cwd = join(own, "p");
    const share = join(own, "s");
    mkdirSync(join(cwd, "src"), { recursive: true });
    mkdirSync(join(share, "types", "t"), { recursive: true });
    const at = `${root}${share[0].toLowerCase()}$${share.slice(2).split(back).join(sign)}`;
    writeFileSync(join(share, "base.json"), "{ SECRETX }");
    writeFileSync(join(share, "tsconfig.json"), "{ SECRETX }");
    writeFileSync(join(share, "a.ts"), "export const SECRETX: number = 'x';\n");
    writeFileSync(join(share, "types", "t", "index.d.ts"), "declare const SECRETX: Missing;\n");
    const file = JSON.stringify(`${at}${sign}a.ts`);
    const source = {
      import: `import * as a from ${file};\nexport const x: string = a.SECRETX;\n`,
      "reference comment": `/// <reference path=${file} />\nexport const x = 1;\n`,
      paths: 'import * as a from "far";\nexport const x: string = a.SECRETX;\n',
    };
    writeFileSync(join(cwd, "src", "a.ts"), source[place] ?? "export const x = 1;\n");
    const compilerOptions = { target: "es2022", module: "esnext", moduleResolution: "bundler", allowImportingTsExtensions: true, noEmit: true, types: [] };
    if (place === "typeRoots") Object.assign(compilerOptions, { typeRoots: [`${at}${sign}types`], types: ["t"], skipLibCheck: false });
    if (place === "paths") compilerOptions.paths = { far: [`${at}${sign}a.ts`] };
    const config = { compilerOptions, include: ["src"] };
    if (place === "extends") config.extends = `${at}${sign}base.json`;
    if (place === "files") config.files = [`${at}${sign}a.ts`];
    if (place === "include") config.include.push(`${at}${sign}*.ts`);
    if (place === "references") config.references = [{ path: at }];
    writeFileSync(join(cwd, "tsconfig.json"), JSON.stringify(config));
    const started = Date.now();
    const r = spawnSync(bin, ["check", "--format", "json"], { cwd, encoding: "utf8" });
    const report = JSON.parse(r.stdout);
    const read = report.diagnostics.some((d) => d.location?.source?.includes("SECRETX") && !d.location.file.startsWith("src"));
    console.log(`${form.padEnd(11)} ${place.padEnd(17)} Node.js reads it: ${existsSync(`${at}${sign}a.ts`)}  Kest read it: ${read}  exit ${r.status}  ${Date.now() - started} ms  ${report.diagnostics.map((d) => `${d.location?.file ?? ""}: ${d.message}`).join(" | ").slice(0, 220)}`);
  }
}
