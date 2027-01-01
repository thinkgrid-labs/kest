// Runs the tool on public projects as a team adopting it would, and measures it. Prints Markdown tables.
//
//   node validation/real-world.mjs findings [project ...]          what is reported, and whether a baseline works
//   node validation/real-world.mjs cost <rounds> [project ...]     wall time, CPU time and peak memory, medians
//
// Needs `npm ci --ignore-scripts --prefix validation`, `node validation/fetch.mjs <corpus ...>` and a release build.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { cpus } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const { devDependencies: pinned } = JSON.parse(readFileSync(join(here, "package.json"), "utf8"));
const platform = `${process.platform}-${process.arch}`;
const ours = resolve(here, "../target/release/kest");
const tsc = join(here, `node_modules/@typescript/typescript-${platform}/lib/tsc`);
const tsrs = join(here, `node_modules/@tsrs/${platform}/tsrs`);
const oxlint = join(here, "node_modules/.bin/oxlint");

// `replaced` holds what TypeScript 7 no longer accepts, or wants stated. `base` is a config of ours. `references` are built by `tsc -b`.
const projects = {
  "json-server": { kind: "Node.js", path: "json-server", replaced: { rootDir: "./src" } },
  "zustand": { kind: "React library", path: "zustand" },
  "react-vite": { kind: "React, Vite", path: "bulletproof-react/apps/react-vite", replaced: { baseUrl: null } },
  "nextjs-app": { kind: "Next.js", path: "bulletproof-react/apps/nextjs-app", replaced: { moduleResolution: "bundler" } },
  "query-core": { kind: "library", path: "query/packages/query-core" },
  "react-query": { kind: "pnpm workspace package", path: "query/packages/react-query" },
  "hono": { kind: "library", path: "hono/src", base: "hono.json" },
  "typescript": { kind: "one very large project", path: "typescript/src/compiler", base: "typescript.json" },
  "typescript-eslint": { kind: "monorepo, project references", path: "typescript-eslint", references: true },
  "saas-starter": { kind: "Next.js", path: "saas-starter", replaced: { baseUrl: null } },
  "excalidraw": { kind: "React, Vite, pnpm monorepo", path: "excalidraw", replaced: { baseUrl: null } },
  "express-typescript": { kind: "Express", path: "express-typescript",
    base: "express-typescript.json", replaced: { paths: { "@/*": ["./src/*"] } } },
  "express-realworld": { kind: "Express", path: "express-realworld", config: "tsconfig.app.json",
    replaced: { baseUrl: null, module: "nodenext", moduleResolution: "nodenext" } },
  "nestjs-boilerplate": { kind: "NestJS", path: "nestjs-boilerplate" },
  "immich-server": { kind: "NestJS, pnpm monorepo", path: "immich/server" },
  "apollo-server": { kind: "npm monorepo, project references", path: "apollo-server", references: true },
  "ky": { kind: "library", path: "ky", replaced: { rootDir: "./source" } },
};

const run = (bin, args, cwd) => {
  const { error, status, stdout, stderr } = spawnSync(bin, args, { cwd, encoding: "utf8", maxBuffer: 1 << 30 });
  if (error) throw error;
  return { status, stdout, stderr };
};

function prepare(name) {
  const { path, replaced, base, config: own = "tsconfig.json" } = projects[name];
  const cwd = join(here, "work", path);
  if (!existsSync(cwd)) throw new Error(`run \`node validation/fetch.mjs ${path.split("/")[0]}\` first`);
  let config = own;
  if (replaced || base) {
    config = "tsconfig.strict.json";
    const extended = base ? join(here, base) : `./${own}`;
    writeFileSync(join(cwd, config), JSON.stringify({ extends: extended, compilerOptions: replaced }));
  }
  rmSync(join(cwd, "strict-baseline.json"), { force: true });
  return { cwd, config };
}

const ownErrors = (name, cwd, config) => {
  const args = projects[name].references ? ["-b", config, "--pretty", "false"] : ["-p", config, "--noEmit", "--pretty", "false"];
  return [...run(tsc, args, cwd).stdout.matchAll(/error TS\d+:/g)].length;
};

function check(cwd, config, ...args) {
  const { status, stdout } = run(ours, ["check", "-p", config, "--format", "json", ...args], cwd);
  return { status, text: stdout, report: JSON.parse(stdout) };
}

function findings(names) {
  const expires = new Date(Date.now() + 30 * 86_400_000).toISOString().slice(0, 10);
  const terms = ["--owner", "validation", "--reason", "measuring adoption", "--expires", expires];
  console.log("| Project | Kind | Files | Own errors (tsc) | Reported | Per file | By rule | Uncovered | Same in 3 runs | Baseline |");
  console.log("|---|---|---|---|---|---|---|---|---|---|");
  for (const name of names) {
    const { cwd, config } = prepare(name);
    const own = ownErrors(name, cwd, config);
    const first = check(cwd, config);
    const same = [1, 2].every(() => check(cwd, config).text === first.text);
    const { report } = first;
    const files = report.projects.reduce((total, project) => total + project.files, 0);
    const counts = {};
    for (const { code, severity } of report.diagnostics) if (severity === "error") counts[code] = (counts[code] ?? 0) + 1;
    const rules = Object.entries(counts).sort((a, b) => b[1] - a[1]).map(([code, count]) => `${code} ${count}`).join(", ");
    const created = JSON.parse(run(ours, ["baseline", "-p", config, "--format", "json", ...terms], cwd).stdout);
    const applied = check(cwd, config, "--migration").report;
    const baseline = `${created.summary.baselined} accepted, ${created.summary.errors} refused, then ${applied.status}`;
    rmSync(join(cwd, "strict-baseline.json"), { force: true });
    const cells = [name, projects[name].kind, files, own, report.error ?? report.summary.errors,
      (report.summary.errors / files).toFixed(1), rules, report.uncovered.length, same ? "yes" : "NO", baseline];
    console.log(`| ${cells.join(" | ")} |`);
  }
}

// `time` reports the peak of the largest process, so tools that run several at once are understated. This tool runs
// one compiler process after another, next to a small one that waits.
function measure(bin, args, cwd) {
  const linux = process.platform === "linux";
  const command = linux ? ["-f", "%e real %U user %S sys %M rss", bin, ...args] : ["-l", bin, ...args];
  const { stderr } = run("/usr/bin/time", command, cwd);
  const read = (pattern) => Number(pattern.exec(stderr)?.[1]);
  const rss = linux ? read(/(\d+) rss/) * 1024 : read(/(\d+)\s+maximum resident/);
  return { wall: read(/([\d.]+) real/), cpu: read(/([\d.]+) user/) + read(/([\d.]+) sys/), rss: rss / 1e6 };
}

function cost(rounds, names) {
  console.log(`${cpus()[0].model}, ${cpus().length} threads, ${platform}, ${rounds} rounds after one to warm up\n`);
  console.log("| Project | Tool | Work | Wall s (min-max) | CPU s | Peak MB |");
  console.log("|---|---|---|---|---|---|");
  for (const name of names) {
    const { cwd, config } = prepare(name);
    // Without the results of an earlier run, which kest never uses either.
    const cold = ["--noEmit", "--incremental", "false", "--composite", "false"];
    const mode = projects[name].references ? ["-b", config, "--force"] : ["-p", config, ...cold];
    const tools = {
      [`tsc ${pinned.typescript}`]: ["types", tsc, mode],
      [`tsrs ${pinned.tsrs}`]: ["types", tsrs, mode],
      kest: ["types and policy", ours, ["check", "-p", config]],
    };
    // Needs one tsconfig.json per directory, so it cannot take the adapted projects.
    if (!projects[name].references && config === "tsconfig.json") {
      tools["oxlint + tsgolint"] = ["types and policy", oxlint, ["-c", join(here, "oxlintrc.json"), "--type-aware", "--type-check", "."]];
    }
    const samples = Object.fromEntries(Object.keys(tools).map((tool) => [tool, []]));
    // Interleaved, so that a slow moment on the machine affects every tool.
    for (let round = 0; round <= rounds; round++) {
      for (const [tool, [, bin, args]] of Object.entries(tools)) {
        const sample = measure(bin, args, cwd);
        if (round > 0) samples[tool].push(sample);
      }
    }
    for (const [tool, [work]] of Object.entries(tools)) {
      const sorted = (key) => samples[tool].map((sample) => sample[key]).sort((a, b) => a - b);
      const median = (key) => sorted(key)[Math.floor(rounds / 2)];
      const wall = sorted("wall");
      console.log(`| ${name} | ${tool} | ${work} | ${median("wall").toFixed(2)} (${wall[0].toFixed(2)}-${wall.at(-1).toFixed(2)}) | ${median("cpu").toFixed(2)} | ${median("rss").toFixed(0)} |`);
    }
  }
}

process.env.OXLINT_TSGOLINT_PATH = join(here, `node_modules/@oxlint-tsgolint/${platform}/tsgolint`);
const [mode, ...rest] = process.argv.slice(2);
if (mode === "findings") findings(rest.length ? rest : Object.keys(projects));
else if (mode === "cost" && Number(rest[0]) > 0) cost(Number(rest[0]), rest.length > 1 ? rest.slice(1) : Object.keys(projects));
else throw new Error(`usage: ${basename(process.argv[1])} findings [project ...] | cost <rounds> [project ...]`);
