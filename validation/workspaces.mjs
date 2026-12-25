// Installs one small workspace with npm, pnpm and Yarn, and checks and builds it through each one's node_modules layout.
// Needs no network: the packages depend only on each other.
//
//   node validation/workspaces.mjs
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const windows = process.platform === "win32";
const ours = resolve(here, `../target/release/kest${windows ? ".exe" : ""}`);
const root = join(here, "work/workspaces");

const options = {
  target: "es2022", module: "nodenext", types: [], composite: true, declaration: true, rootDir: "src", outDir: "dist",
};
const library = {
  "package.json": { name: "@demo/library", version: "1.0.0", type: "module", exports: { types: "./dist/index.d.ts", default: "./dist/index.js" } },
  "tsconfig.json": { compilerOptions: options, include: ["src"] },
  "src/index.ts": "export const double = (value: number): number => value * 2;\n",
};
const application = (range) => ({
  "package.json": { name: "@demo/application", version: "1.0.0", type: "module", dependencies: { "@demo/library": range } },
  "tsconfig.json": { compilerOptions: options, include: ["src"], references: [{ path: "../library" }] },
  "src/index.ts": 'import { double } from "@demo/library";\n\nexport const four: number = double(2);\n',
});

const layouts = {
  npm: { range: "*", install: ["npm", "install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund"] },
  pnpm: { range: "workspace:*", install: ["pnpm", "install", "--offline", "--ignore-scripts"], extra: { "pnpm-workspace.yaml": 'packages: ["packages/*"]\n' } },
  yarn: { range: "*", install: ["yarn", "install", "--offline", "--ignore-scripts"] },
};

function write(directory, files) {
  for (const [path, content] of Object.entries(files)) {
    const target = join(directory, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, typeof content === "string" ? content : JSON.stringify(content));
  }
}

function run(bin, args, cwd) {
  const { error, status, stdout, stderr } = spawnSync(bin, args, { cwd, encoding: "utf8", shell: windows && bin !== ours });
  if (error) throw error;
  return { status, output: stdout + stderr };
}

const expect = (what, actual, wanted, output) => {
  if (actual !== wanted) throw new Error(`${what}: ${actual} instead of ${wanted}\n${output}`);
};

for (const [name, { range, install, extra = {} }] of Object.entries(layouts)) {
  const cwd = join(root, name);
  rmSync(cwd, { recursive: true, force: true });
  write(cwd, { "package.json": { name: "demo", private: true, workspaces: ["packages/*"] }, ...extra });
  write(join(cwd, "packages/library"), library);
  write(join(cwd, "packages/application"), application(range));
  const [bin, ...args] = install;
  const installed = run(bin, args, cwd);
  expect(`${name}: install`, installed.status, 0, installed.output);

  const project = ["-p", "packages/application"];
  // Nothing was built before, so the import has to be resolved to what the library is about to produce.
  const built = run(ours, ["build", ...project], cwd);
  expect(`${name}: build`, built.status, 0, built.output);
  const four = run("node", ["-e", 'import("./packages/application/dist/index.js").then(({ four }) => console.log(four))'], cwd);
  expect(`${name}: run`, four.output.trim(), "4", four.output);

  // A violation in the library fails the application's build, and leaves the output of both as it was.
  rmSync(join(cwd, "packages/application/dist"), { recursive: true });
  writeFileSync(join(cwd, "packages/library/src/index.ts"), "export const double = (value: any): number => value * 2;\n");
  const failed = run(ours, ["build", ...project], cwd);
  expect(`${name}: failing build`, failed.status, 1, failed.output);
  expect(`${name}: partial output`, existsSync(join(cwd, "packages/application/dist")), false, failed.output);
  console.log(`ok ${name} ${run(bin, ["--version"], cwd).output.trim()}`);
}
