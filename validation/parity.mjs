// Compares this tool with the reference implementations: diagnostics and emitted files with Microsoft's `tsc`, the
// type-aware rules with tsgolint. Fails on any difference that is not explained below or recorded in known.json, where
// `compensated` lists what crates/backend-tsrs/src/gaps.rs makes up for, and `accepted` single findings by range.
//
//   node validation/parity.mjs [fixtures] [hono] [typescript] [rule-cases] [project ...]     (default: all but projects)
//
// Replaces a project's tsconfig.json while it runs, so do not compare two projects of one checkout at the same time.
//
// Needs `npm ci --ignore-scripts --prefix validation`, `node validation/fetch.mjs hono typescript tsgolint` and a release build.
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const platform = `${process.platform}-${process.arch}`;
const exe = process.platform === "win32" ? ".exe" : "";
const ours = resolve(here, `../target/release/kest${exe}`);
const tsc = join(here, `node_modules/@typescript/typescript-${platform}/lib/tsc${exe}`);
const tsgolint = join(here, `node_modules/@oxlint-tsgolint/${platform}/tsgolint${exe}`);
const fixtures = resolve(here, "../fixtures");
const work = join(here, "work/parity");
const { compilerOptions: locked } = readJson(join(here, "locked.json"));
const known = readJson(join(here, "known.json"));

// As in crates/core/src/backend.rs.
const LONGEST_MESSAGE = 4000;

function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8").replace(/^\s*\/\/.*$/gm, ""));
}

function run(bin, args, options = {}) {
  const { error, stdout, status, signal } = spawnSync(bin, args, { maxBuffer: 1 << 30, encoding: "utf8", ...options });
  if (error || signal) throw error ?? new Error(`${bin} ended with ${signal}`);
  return { stdout, status };
}

const slashes = (path) => path.replaceAll("\\", "/");
// One spelling for both sides: this tool prints files outside the working directory with their absolute path.
const shown = (cwd, file) => slashes(relative(cwd, resolve(cwd, file)));
const difference = (a, b) => [...a].filter((key) => !b.has(key));

function check(config, cwd) {
  const { stdout } = run(ours, ["check", "-p", config, "--format", "json"], { cwd });
  const report = JSON.parse(stdout);
  if (report.status === "error") throw new Error(`${config}: ${report.error}`);
  if (report.diagnostics.some(({ code }) => code === "CFG001")) throw new Error(`${config}: extend locked.json`);
  return report;
}

// Every compiler error: place, code and full text.
function compareDiagnostics(name, config, cwd, report) {
  const theirs = new Map();
  let last;
  for (const line of run(tsc, ["-p", config, "--noEmit", "--pretty", "false"], { cwd }).stdout.split(/\r?\n/)) {
    const match = /^(.*)\((\d+),(\d+)\): error (TS\d+): (.*)$/.exec(line) ?? /^()()()error (TS\d+): (.*)$/.exec(line);
    if (match) {
      last = `${match[1] && shown(cwd, match[1])}:${match[2]}:${match[3]} ${match[4]} ${match[5]}`;
      theirs.set(last, match[4]);
    } else if (last && /^\s+\S/.test(line)) {
      theirs.delete(last);
      last += `\n${line}`;
      theirs.set(last, / (TS\d+) /.exec(last)[1]);
    }
  }
  // This tool cuts messages that print very large types.
  for (const [key, code] of [...theirs]) {
    const start = key.indexOf(` ${code} `) + code.length + 2;
    const message = [...key.slice(start)];
    if (message.length > LONGEST_MESSAGE) {
      theirs.delete(key);
      theirs.set(`${key.slice(0, start)}${message.slice(0, LONGEST_MESSAGE).join("")}...`, code);
    }
  }
  const mine = new Set();
  const directives = new Map();
  for (const { code, compilerCode, location, message } of report.diagnostics) {
    if (code === "SUP001" || code === "SUP002") {
      const file = shown(cwd, location.file);
      const lines = directives.get(file) ?? [];
      directives.set(file, [...lines, code === "SUP002" ? 0 : location.end.line]);
    }
    if (compilerCode) {
      const at = location ? `${shown(cwd, location.file)}:${location.start.line}:${location.start.column}` : "::";
      mine.add(`${at} ${compilerCode} ${message}`);
    }
  }
  // Explained: `tsc` honors suppression directives and this tool does not. An error below a directive is only ours, and
  // the complaint that a directive is unused (TS2578) is only theirs. `@ts-nocheck` (line 0) covers its file.
  const suppressed = (key) => {
    const [, file, line] = /^(.*?):(\d+):/.exec(key) ?? [];
    if (!directives.has(file)) return false;
    const text = readFileSync(resolve(cwd, file), "utf8").split(/\r\n|\n|\r/);
    return directives.get(file).some((directive) => {
      if (directive === 0) return true;
      let next = directive;
      while (next < text.length && /^\s*($|\/\/)/.test(text[next])) next++;
      return next + 1 === Number(line);
    });
  };
  const missing = difference(theirs.keys(), mine).filter((key) => theirs.get(key) !== "TS2578");
  const extra = difference(mine, new Set(theirs.keys()));
  const unexplained = extra.filter((key) => !suppressed(key));
  const revealed = extra.length - unexplained.length;
  settle(name, "diagnostics", theirs.size, missing, unexplained, revealed ? `${revealed} more under directives` : "");
}

const CODES = {
  "no-floating-promises": "PRM001", "no-misused-promises": "PRM002", "no-unsafe-type-assertion": "CST001",
  "no-unsafe-argument": "ANY003", "no-unsafe-assignment": "ANY003", "no-unsafe-call": "ANY003",
  "no-unsafe-member-access": "ANY003", "no-unsafe-return": "ANY003",
};

// Every finding of the type-aware rules: code and range. `cwd` must hold the tsconfig.json tsgolint is to use.
function compareRules(name, config, cwd, report) {
  const files = run(tsc, ["-p", config, "--listFilesOnly"], { cwd }).stdout.split(/\r?\n/).filter((file) => file &&
    !file.includes("/node_modules/") && !file.includes("\\node_modules\\") && !/\.(json|css|svg)$/.test(file));
  const rules = Object.keys(CODES).map((rule) =>
    rule === "no-floating-promises" ? { name: rule, options: { ignoreVoid: false } } : { name: rule });
  const input = Buffer.from(JSON.stringify({ version: 2, configs: [{ file_paths: files.map((file) => resolve(cwd, file)), rules }] }));
  const { stdout, status } = run(tsgolint, ["headless"], { cwd, input, encoding: "buffer" });
  if (status !== 0) throw new Error(`${name}: tsgolint ended with ${status}: ${stdout.toString().slice(0, 1000)}`);
  // Looser on purpose: an async callback that is one `try` with a `catch` handles its failure itself. Only its place is
  // looked at here; crates/cli/tests/callbacks.rs has the conditions.
  const texts = new Map();
  const textOf = (file) => texts.get(file) ?? texts.set(file, readFileSync(resolve(cwd, file))).get(file);
  const isLooser = (key) => {
    const [, file, end] = /^PRM002 (.*):\d+-(\d+)$/.exec(key) ?? [];
    return file && /^\s*(=>)?\s*\{\s*try\s*\{/.test(textOf(file).subarray(Number(end)).toString("utf8"));
  };
  const theirs = new Set();
  // Frames: length (4 bytes, little endian), kind (1 = finding), JSON.
  for (let at = 0; at < stdout.length;) {
    const length = stdout.readUInt32LE(at);
    const kind = stdout[at + 4];
    const text = stdout.toString("utf8", at + 5, at + 5 + length);
    at += 5 + length;
    if (kind !== 1) throw new Error(`${name}: tsgolint: ${text}`);
    const { rule, range, message, file_path: file } = JSON.parse(text);
    if (!CODES[rule]) throw new Error(`${name}: tsgolint: ${text}`);
    // Reported where `any` is written, as ANY001.
    if (message.id === "unsafeToAnyTypeAssertion") continue;
    theirs.add(`${CODES[rule]} ${shown(cwd, file)}:${range.pos}-${range.end}`);
  }
  // Stricter on purpose: tsgolint accepts a discarded promise in `return void save()` and a base class of type `any`.
  const isStricter = ({ code, message, location: { file, start } }) => {
    if (code === "ANY003") return message.endsWith("as a base class");
    return code === "PRM001" && /\bvoid[\s(]*$/.test(textOf(file).subarray(0, start.offset).toString("utf8"));
  };
  const mine = new Set();
  let stricter = 0;
  for (const diagnostic of report.diagnostics.filter(({ code }) => Object.values(CODES).includes(code))) {
    const { code, location: { file, start, end } } = diagnostic;
    const key = `${code} ${shown(cwd, file)}:${start.offset}-${end.offset}`;
    if (!theirs.has(key) && isStricter(diagnostic)) stricter++;
    else mine.add(key);
  }
  const missing = difference(theirs, mine);
  const unexplained = missing.filter((key) => !isLooser(key));
  const notes = [[stricter, "stricter on purpose"], [missing.length - unexplained.length, "callbacks that handle their failure"]];
  const note = notes.filter(([count]) => count > 0).map((parts) => parts.join(" ")).join(", ");
  settle(name, "rules", theirs.size, unexplained, difference(mine, theirs), note);
}

function listing(directory, found = new Map(), root = directory) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory() && ![".kest", "node_modules"].includes(entry.name)) listing(path, found, root);
    // `.tsbuildinfo` files are never written here; see CFG003.
    else if (entry.isFile() && !path.endsWith(".tsbuildinfo")) {
      found.set(slashes(relative(root, path)), readFileSync(path, "utf8"));
    }
  }
  return found;
}

// Every emitted file, byte for byte. `prepare` fills an empty directory with the project.
function compareEmit(name, prepare, args = []) {
  const [mine, theirs] = ["ours", "tsc"].map((tool) => {
    const directory = join(work, "emit", name, tool);
    rmSync(directory, { recursive: true, force: true });
    mkdirSync(directory, { recursive: true });
    prepare(directory);
    return directory;
  });
  const before = listing(theirs);
  const built = run(ours, ["build", "--format", "json", ...args], { cwd: mine });
  if (built.status !== 0) throw new Error(`${name}: ${built.stdout.slice(0, 2000)}`);
  // `-b` also builds references. It checks under the project's own settings, which are not stricter here.
  const reference = run(tsc, ["-b"], { cwd: theirs });
  if (reference.status !== 0) throw new Error(`${name}: tsc: ${reference.stdout.slice(0, 2000)}`);
  const changed = (directory) => new Set([...listing(directory)]
    .filter(([path, text]) => before.get(path) !== text).map(([path, text]) => `${path} ${text}`));
  const [a, b] = [changed(mine), changed(theirs)];
  const paths = (keys) => keys.map((key) => key.split(" ")[0]);
  settle(name, "emit", b.size, paths(difference(b, a)), paths(difference(a, b)), "");
}

let failed = false;
const used = new Set();
function settle(corpus, check, total, missing, extra, note) {
  const accept = (side) => (key) => {
    const entry = known.accepted.find((one) =>
      one.corpus === corpus && one.check === check && one.side === side && one.key === key);
    if (entry) used.add(entry);
    return !entry;
  };
  const [left, right] = [missing.filter(accept("missing")), extra.filter(accept("extra"))];
  const accepted = missing.length + extra.length - left.length - right.length;
  if (accepted > 0) note = [note, `${accepted} recorded in known.json`].filter(Boolean).join(", ");
  if (total > 0 || left.length + right.length > 0) {
    console.log(`${corpus}: ${check}: ${total} in the reference, ${left.length} missing, ${right.length} extra` +
      (note ? ` (${note})` : ""));
  }
  for (const [side, keys] of [["missing", left], ["extra", right]]) {
    for (const key of keys.slice(0, 200)) console.log(`  ${side}: ${key.slice(0, 400)}`);
  }
  failed ||= left.length + right.length > 0;
}

const STRICT_FAMILY = ["alwaysStrict", "noImplicitAny", "noImplicitThis", "strictBindCallApply",
  "strictBuiltinIteratorReturn", "strictFunctionTypes", "strictNullChecks", "strictPropertyInitialization",
  "useUnknownInCatchVariables"];

function compareFixtures() {
  for (const group of ["valid", "invalid"]) {
    for (const fixture of readdirSync(join(fixtures, group))) {
      const name = `${group}/${fixture}`;
      const source = join(fixtures, name);
      const config = readJson(join(source, "tsconfig.json"));
      if (group === "valid") compareEmit(name, (directory) => cpSync(source, directory, { recursive: true }));
      // Not comparable one project at a time, or refused by this tool on purpose (CFG002).
      const refused = /^error CFG002/m.test(readFileSync(join(source, "expected.txt"), "utf8"));
      if (config.references || refused) continue;
      const directory = join(work, name);
      rmSync(directory, { recursive: true, force: true });
      cpSync(source, directory, { recursive: true });
      // The same project under the locked settings, which the reference tools do not force.
      config.compilerOptions = { ...config.compilerOptions, ...locked };
      // Including what `strict` implies, because a fixture or a config it extends may turn that off.
      for (const flag of STRICT_FAMILY) config.compilerOptions[flag] = true;
      config.compilerOptions.noCheck = false;
      if (config.compilerOptions.allowJs) config.compilerOptions.checkJs = true;
      writeFileSync(join(directory, "tsconfig.json"), JSON.stringify(config));
      const report = check("tsconfig.json", directory);
      compareDiagnostics(name, "tsconfig.json", directory, report);
      // Rules need types, which are not looked at in a project that does not parse or has no files.
      if (report.projects[0].files > 0 && !report.diagnostics.some(({ compilerCode }) => /^TS1\d{3}$/.test(compilerCode))) {
        compareRules(name, "tsconfig.json", directory, report);
      }
    }
  }
}

// Every `tsconfig.json` below `directory` but its own.
function nestedConfigs(directory, found = [], root = true) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory() && !["node_modules", ".git"].includes(entry.name)) nestedConfigs(path, found, false);
    else if (!root && entry.isFile() && entry.name === "tsconfig.json") found.push(path);
  }
  return found;
}

// Compares under `config`, which takes the place of the project's own `tsconfig.json` meanwhile: tsgolint uses the
// nearest one to each file, so those further down are moved away too. The own one can be extended as
// `./tsconfig.original.json`.
function compareSources(name, cwd, config) {
  const nested = nestedConfigs(cwd);
  const [used, original] = [join(cwd, "tsconfig.json"), join(cwd, "tsconfig.original.json")];
  if (existsSync(used) && !existsSync(original)) renameSync(used, original);
  writeFileSync(used, JSON.stringify(config));
  for (const path of nested) renameSync(path, `${path}.aside`);
  try {
    const report = check("tsconfig.json", cwd);
    compareDiagnostics(name, "tsconfig.json", cwd, report);
    compareRules(name, "tsconfig.json", cwd, report);
  } finally {
    for (const path of nested) renameSync(`${path}.aside`, path);
    rmSync(used);
    if (existsSync(original)) renameSync(original, used);
  }
}

function compareCorpus(name, sources) {
  const cwd = join(here, "work", sources);
  if (!existsSync(cwd)) throw new Error(`run \`node validation/fetch.mjs ${name}\` first`);
  compareSources(name, cwd, { extends: slashes(join(here, `${name}.json`)) });
}

// A public project with its own configuration, to which only the locked settings are added.
function compareProject(name, path, replaced = {}) {
  const strict = Object.fromEntries(STRICT_FAMILY.map((flag) => [flag, true]));
  // `noEmit`, because `tsc` runs with it here and then leaves out errors about the output.
  const compilerOptions = { ...replaced, noEmit: true, ...locked, ...strict };
  compareSources(name, join(here, "work", path), { extends: "./tsconfig.original.json", compilerOptions });
}

// hono breaks the policy, so it is built as a migration.
function compareHonoEmit() {
  const expires = new Date(Date.now() + 86_400_000).toISOString().slice(0, 10);
  compareEmit("hono", (directory) => {
    cpSync(join(here, "work/hono/src"), join(directory, "src"), {
      recursive: true, filter: (path) => !/\.test\.|\/__|tsconfig\.json$/.test(slashes(path)),
    });
    // Written for TypeScript 5.9: two calls are errors under 7, which no baseline covers.
    for (const file of ["cloudflare-workers", "deno"].map((name) => join(directory, `src/adapter/${name}/websocket.ts`))) {
      writeFileSync(file, readFileSync(file, "utf8").replace(".send(source)", ".send(source as string)"));
    }
    const { compilerOptions } = readJson(join(here, "hono.json"));
    writeFileSync(join(directory, "tsconfig.json"), JSON.stringify({
      compilerOptions: { ...compilerOptions, noEmit: false, strict: true, typeRoots: [join(here, "node_modules/@types")],
        rootDir: "src", outDir: "dist", declaration: true, sourceMap: true },
      include: ["src"],
    }));
    const { status, stdout } = run(ours, ["baseline", "--owner", "parity", "--reason", "comparison of output", "--expires", expires], { cwd: directory });
    if (status !== 0) throw new Error(`hono: ${stdout.slice(-2000)}`);
  }, ["--migration"]);
}

// Every example in tsgolint's own tests of the rules used here, as one project.
function compareRuleCases() {
  const cwd = join(work, "rule-cases");
  rmSync(cwd, { recursive: true, force: true });
  for (const rule of Object.keys(CODES)) {
    const name = rule.replaceAll("-", "_");
    const tests = readFileSync(join(here, `work/tsgolint/internal/rules/${name}/${name}_test.go`), "utf8");
    mkdirSync(join(cwd, rule), { recursive: true });
    // `Code:` starts a test, and `code:` a pattern that the test wraps in three ways.
    const examples = [...tests.matchAll(/\b([Cc])ode:\s*(?:`([^`]*)`|("(?:[^"\\\n]|\\.)*"))/g)];
    examples.forEach((match, index) => {
      const text = match[2] ?? JSON.parse(match[3]);
      const rest = tests.slice(match.index, examples[index + 1]?.index ?? tests.length);
      const variants = match[1] === "C" ? [text] : [`const ${text}`, `function foo(${text}) {}`, `(${text})`];
      variants.forEach((variant, at) => {
        const file = `${rule}/${String(index).padStart(3, "0")}${at || ""}.${/Tsx:\s*true/.test(rest) ? "tsx" : "ts"}`;
        // A module, so that examples do not see each other's names.
        writeFileSync(join(cwd, file), `${variant}\nexport {};\n`);
      });
    });
  }
  writeFileSync(join(cwd, "tsconfig.json"), JSON.stringify({
    extends: slashes(join(here, "locked.json")),
    compilerOptions: { target: "esnext", module: "esnext", moduleResolution: "bundler", jsx: "preserve", types: [],
      lib: ["esnext", "dom"], experimentalDecorators: true, noEmit: true },
    include: ["."],
  }));
  // One example that does not parse would keep the types of all others from being checked.
  const { stdout } = run(tsc, ["-p", ".", "--pretty", "false"], { cwd });
  const broken = new Set([...stdout.matchAll(/^(.+?)\(\d+,\d+\): error TS1\d{3}:/gm)].map(([, file]) => file));
  for (const file of broken) rmSync(join(cwd, file));
  const report = check("tsconfig.json", cwd);
  compareDiagnostics("rule-cases", "tsconfig.json", cwd, report);
  compareRules("rule-cases", "tsconfig.json", cwd, report);
}

const { backend } = JSON.parse(run(ours, ["--format", "json"]).stdout);
for (const { issue, backendVersion } of [...known.compensated, ...known.accepted]) {
  if (backendVersion !== backend.version) {
    console.log(`known.json: ${issue} was recorded for ${backend.name} ${backendVersion}; check it again for ${backend.version}`);
    failed = true;
  }
}
const all = {
  fixtures: compareFixtures,
  hono: () => {
    compareCorpus("hono", "hono/src");
    compareHonoEmit();
  },
  "rule-cases": compareRuleCases,
  typescript: () => compareCorpus("typescript", "typescript/src/compiler"),
};
// These are larger downloads and only run when named.
const projects = {
  "json-server": "json-server",
  "zustand": "zustand",
  "query-core": "query/packages/query-core",
  "react-query": "query/packages/react-query",
  // Options that TypeScript 7 no longer has are replaced: they would be the only errors.
  "react-vite": ["bulletproof-react/apps/react-vite", { baseUrl: null }],
  "nextjs-app": ["bulletproof-react/apps/nextjs-app", { moduleResolution: "bundler" }],
  "saas-starter": ["saas-starter", { baseUrl: null }],
  "excalidraw": ["excalidraw", { baseUrl: null, checkJs: true }],
  "nestjs-boilerplate": "nestjs-boilerplate",
  "immich-server": "immich/server",
  "ky": "ky",
};
const selected = process.argv.length > 2 ? process.argv.slice(2) : Object.keys(all);
for (const name of selected) {
  if (all[name]) all[name]();
  else if (projects[name]) compareProject(name, ...[projects[name]].flat());
  else throw new Error(`unknown comparison ${name}; use ${[...Object.keys(all), ...Object.keys(projects)].join(", ")}`);
}
for (const entry of known.accepted.filter((entry) => selected.includes(entry.corpus) && !used.has(entry))) {
  console.log(`known.json: no longer occurs, remove it: ${entry.key}`);
  failed = true;
}
console.log(failed ? "parity: differences found" : "parity: no unexplained difference");
process.exitCode = failed ? 1 : 0;
