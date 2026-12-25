// Installs the packages as a user would, in new directories, and uses them. Needs no Rust, TypeScript or other tool.
//
//   node packaging/test.mjs <directory of pack.mjs> [<directory of pack.mjs --version>] [--with npm,pnpm,yarn,bun]
//
// The second directory holds the version to upgrade to.
import { spawn } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual, parseArgs } from "node:util";
import { registry } from "./registry.mjs";

const { values, positionals } = parseArgs({ allowPositionals: true, options: { with: { type: "string", default: "npm" } } });
const [packed, upgrade] = positionals.map((path) => resolve(path));
const windows = process.platform === "win32";
const platform = `${process.platform}-${process.arch}`;
const exe = windows ? "kest.exe" : "kest";
// A space and letters outside of ASCII, as in many home directories.
const root = mkdtempSync(join(tmpdir(), "kest prøject 日本 "));
const server = await registry();
server.add(packed);
const version = JSON.parse(await (await fetch(`${server.url}@kest-sh%2fcli`)).text())["dist-tags"].latest;

// Global installations do not read the .npmrc of a project.
writeFileSync(join(root, "user.npmrc"), `@kest-sh:registry=${server.url}\n`);
const environment = { ...process.env, npm_config_userconfig: join(root, "user.npmrc"), npm_config_update_notifier: "false", npm_config_fund: "false", npm_config_audit: "false", BUN_INSTALL_CACHE_DIR: join(root, "bun-cache"), npm_config_cache: join(root, "npm-cache") };
// Of the package manager that runs this script, not of a user.
for (const name of Object.keys(environment)) if (/^npm_(package|lifecycle|execpath|command)/.test(name)) delete environment[name];

const run = (cwd, command, args, { env, during } = {}) => new Promise((done, failed) => {
  // The package managers are batch files on Windows, which need a shell.
  const shell = windows && !command.endsWith(".exe") && command !== process.execPath;
  const child = spawn(shell && command.includes(" ") ? `"${command}"` : command, args, { cwd, shell, env: { ...environment, ...env } });
  let stdout = "", stderr = "";
  child.stdout.setEncoding("utf8").on("data", (text) => { stdout += text; });
  child.stderr.setEncoding("utf8").on("data", (text) => { stderr += text; });
  child.on("error", failed).on("close", (code, signal) => done({ code, signal, stdout, stderr }));
  during?.(child);
});
const same = (what, actual, wanted, context = "") => {
  if (!isDeepStrictEqual(actual, wanted)) throw new Error(`${what}: ${JSON.stringify(actual)} instead of ${JSON.stringify(wanted)}\n${typeof context === "string" ? context : JSON.stringify(context, null, 1)}`);
};
const has = (what, text, part) => { if (!text.includes(part)) throw new Error(`${what}: no ${JSON.stringify(part)} in\n${text}`); };

function project(name, files = {}) {
  const cwd = join(root, name);
  mkdirSync(join(cwd, "src"), { recursive: true });
  const all = { "package.json": '{ "name": "demo", "version": "1.0.0", "private": true, "type": "module" }\n', ".npmrc": `@kest-sh:registry=${server.url}\n`, "src/index.ts": 'export const two: number = 2;\nconsole.log("two is", two);\n', ...files };
  for (const [path, text] of Object.entries(all)) writeFileSync(join(cwd, path), text);
  return cwd;
}

/** What a user does with an installed Kest: a configuration, a check, a build, a violation. */
async function use(what, cwd, command, ...before) {
  const kest = (...args) => run(cwd, command, [...before, ...args]);
  const shown = await kest("--version");
  same(`${what}: --version`, shown.code, 0, shown);
  has(`${what}: --version`, shown.stdout, "TypeScript 7.");
  if (!existsSync(join(cwd, "tsconfig.json"))) same(`${what}: init`, (await kest("init")).code, 0);
  const checked = await kest("check", "--require-coverage");
  same(`${what}: check`, checked.code, 0, checked);
  const built = await kest("build");
  same(`${what}: build`, built.code, 0, built);
  same(`${what}: output`, (await run(cwd, process.execPath, ["dist/index.js"])).stdout, "two is 2\n");
  writeFileSync(join(cwd, "src/bad.ts"), "export const bad: any = 1;\n");
  const failed = await kest("check", "--format", "json");
  rmSync(join(cwd, "src/bad.ts"));
  // Yarn and pnpm add lines of their own around the report, and some turn every failure into 1.
  same(`${what}: violation`, failed.code, 1, failed);
  has(`${what}: violation`, failed.stdout, "ANY001");
}

const installed = (cwd) => {
  const scope = join(cwd, "node_modules/@kest-sh");
  return existsSync(scope) ? readdirSync(scope).sort() : [];
};
const native = (cwd) => join(cwd, "node_modules/@kest-sh", platform, "bin", exe);
const wrapper = (cwd) => join(cwd, "node_modules/@kest-sh/cli/bin/kest.js");
const stand = (cwd, text) => { rmSync(native(cwd)); writeFileSync(native(cwd), text); chmodSync(native(cwd), 0o755); };

const cases = {
  async "npm: project"() {
    const cwd = project("npm");
    const done = await run(cwd, "npm", ["install", "-D", "@kest-sh/cli"]);
    same("install", done.code, 0, done);
    same("only the program for this platform", installed(cwd), ["cli", platform].sort());
    same("nothing else", readdirSync(join(cwd, "node_modules")).filter((name) => !name.startsWith(".")), ["@kest-sh"]);
    await use("npm", cwd, "npx", "--no-install", "kest");
    // The wrapper passes on every byte and every code.
    writeFileSync(join(cwd, "src/bad.ts"), "export const bad: any = 1;\n");
    for (const [args, code] of [[["check", "--format", "json"], 1], [["check"], 1], [["check", "--nope"], 2], [["check", "--expect-policy", "another"], 3], [["explain", "ünknown code \"x\" $HOME %PATH%"], 2], [["explain", ""], 2], [["--help"], 0]]) {
      const [direct, wrapped] = [await run(cwd, native(cwd), args), await run(cwd, process.execPath, [wrapper(cwd), ...args])];
      same(`wrapper: ${args.join(" ")}`, wrapped, direct);
      same(`exit code: ${args.join(" ")}`, wrapped.code, code, wrapped);
    }
    rmSync(join(cwd, "src/bad.ts"));
    // The lockfile names every platform, so it can be used on another one.
    const lock = JSON.parse(readFileSync(join(cwd, "package-lock.json"), "utf8")).packages;
    const wanted = lock["node_modules/@kest-sh/cli"].optionalDependencies;
    same("pinned versions", [...new Set(Object.values(wanted))], [version]);
    same("no install scripts", Object.values(lock).some((one) => one.hasInstallScript), false);
    rmSync(join(cwd, "node_modules"), { recursive: true });
    const clean = await run(cwd, "npm", ["ci"]);
    same("npm ci", clean.code, 0, clean);
    await use("npm ci", cwd, "npm", "exec", "--no", "--", "kest");
    const again = await run(cwd, "npm", ["install", "-D", "@kest-sh/cli"]);
    same("again", again.code, 0, again);
    same("again", installed(cwd), ["cli", platform].sort());
  },
  async "npm: without scripts, then missing and mixed packages"() {
    const cwd = project("npm-bare");
    const done = await run(cwd, "npm", ["install", "-D", "--ignore-scripts", "@kest-sh/cli"]);
    same("install", done.code, 0, done);
    await use("npm --ignore-scripts", cwd, "npx", "--no-install", "kest");
    const broken = async (what, part, env) => {
      const { code, stdout, stderr } = await run(cwd, process.execPath, [wrapper(cwd), "check"], { env });
      same(what, [code, stdout], [3, ""], stderr);
      has(what, stderr, part);
      has(what, stderr, "no verdict");
    };
    writeFileSync(join(cwd, "sparc.cjs"), 'Object.defineProperty(process, "arch", { value: "sparc" });\n');
    await broken("unsupported platform", "there is no program for", { NODE_OPTIONS: "--require ./sparc.cjs" });
    const manifest = join(cwd, "node_modules/@kest-sh", platform, "package.json"), text = readFileSync(manifest, "utf8");
    writeFileSync(manifest, text.replace(`"version": "${version}"`, '"version": "9.9.9"'));
    await broken("another version", "is version 9.9.9");
    writeFileSync(manifest, text);
    if (!windows) {
      chmodSync(native(cwd), 0o644);
      await broken("not executable", "cannot start");
    }
    rmSync(join(cwd, "node_modules"), { recursive: true });
    same("install", (await run(cwd, "npm", ["install", "--omit=optional"])).code, 0);
    await broken("missing package", `@kest-sh/${platform} is not installed`);
  },
  async "npm: global, and without installing"() {
    const prefix = join(root, "global"), cwd = project("no-install");
    mkdirSync(prefix);
    const done = await run(cwd, "npm", ["install", "--global", "@kest-sh/cli"], { env: { npm_config_prefix: prefix } });
    same("install", done.code, 0, done);
    await use("global", cwd, join(prefix, windows ? "kest.cmd" : "bin/kest"));
    await use("npx", cwd, "npx", "--yes", "@kest-sh/cli");
    same("nothing installed", existsSync(join(cwd, "node_modules")), false);
  },
  async "signals"() {
    if (windows) return "not on Windows";
    const cwd = project("signals");
    same("install", (await run(cwd, "npm", ["install", "@kest-sh/cli"])).code, 0);
    // Several times, because the signal has to arrive while the wrapper is still starting the program.
    for (const signal of Array(8).fill(["SIGTERM", "SIGINT", "SIGHUP"]).flat()) {
      stand(cwd, "#!/bin/sh\necho $$\nexec sleep 60\n");
      const stopped = await run(cwd, process.execPath, [wrapper(cwd), "check"], { during: (child) => child.stdout.once("data", () => child.kill(signal)) });
      same(`stopped by ${signal}`, stopped.signal, signal, stopped);
      let alive = true;
      try { process.kill(Number(stopped.stdout), 0); } catch { alive = false; }
      same("the program after its wrapper", alive, false);
    }
    stand(cwd, "#!/bin/sh\nkill -KILL $$\n");
    same("a program that was killed", (await run(cwd, process.execPath, [wrapper(cwd), "check"])).signal, "SIGKILL");
  },
  async "pnpm"() {
    const cwd = project("pnpm");
    const done = await run(cwd, "pnpm", ["add", "-D", "@kest-sh/cli"]);
    same("install", done.code, 0, done);
    await use("pnpm", cwd, "pnpm", "exec", "kest");
    rmSync(join(cwd, "node_modules"), { recursive: true });
    same("frozen", (await run(cwd, "pnpm", ["install", "--frozen-lockfile", "--ignore-scripts"])).code, 0);
    await use("pnpm --frozen-lockfile", cwd, "pnpm", "exec", "kest");
  },
  async "yarn"() {
    const cwd = project("yarn");
    const done = await run(cwd, "yarn", ["add", "-D", "@kest-sh/cli"]);
    same("install", done.code, 0, done);
    await use("yarn", cwd, "yarn", "--silent", "kest");
    rmSync(join(cwd, "node_modules"), { recursive: true });
    same("frozen", (await run(cwd, "yarn", ["install", "--frozen-lockfile", "--ignore-scripts"])).code, 0);
    await use("yarn --frozen-lockfile", cwd, "yarn", "--silent", "kest");
  },
  async "bun"() {
    const cwd = project("bun");
    const done = await run(cwd, "bun", ["add", "-d", "@kest-sh/cli"]);
    same("install", done.code, 0, done);
    await use("bunx", cwd, "bunx", "kest");
    await use("bunx without Node.js", cwd, "bunx", "--bun", "kest");
    rmSync(join(cwd, "node_modules"), { recursive: true });
    same("frozen", (await run(cwd, "bun", ["install", "--frozen-lockfile", "--ignore-scripts"])).code, 0);
    await use("bun --frozen-lockfile", cwd, "bunx", "kest");
  },
};

const managers = values.with.split(",");
const names = Object.keys(cases).filter((name) => ["npm", "signals"].includes(name.split(":")[0]) || managers.includes(name));
const show = (name, took, note) => console.log(`ok ${name}${note ? ` (${note})` : ""} ${took} s`);
let failures = 0;
const attempt = async (name, body) => {
  const started = Date.now();
  try {
    const note = await body();
    show(name, ((Date.now() - started) / 1000).toFixed(1), note);
  } catch (error) {
    failures += 1;
    console.error(`FAILED ${name}: ${error.message}`);
  }
};
console.log(`${platform}, Node.js ${process.version}, ${version}`);
await Promise.all(names.map((name) => attempt(name, cases[name])));
if (upgrade) {
  await attempt("npm: upgrade", async () => {
    const cwd = project("upgrade");
    same("install", (await run(cwd, "npm", ["install", "-D", "@kest-sh/cli"])).code, 0);
    server.add(upgrade);
    const next = JSON.parse(await (await fetch(`${server.url}@kest-sh%2fcli`)).text())["dist-tags"].latest;
    const versions = () => ["cli", platform].map((name) => JSON.parse(readFileSync(join(cwd, "node_modules/@kest-sh", name, "package.json"), "utf8")).version);
    same("ci stays", [(await run(cwd, "npm", ["ci", "--prefer-online"])).code, versions()], [0, [version, version]]);
    same("upgrade", [(await run(cwd, "npm", ["install", "-D", "--prefer-online", "@kest-sh/cli@latest"])).code, versions()], [0, [next, next]]);
    await use("upgraded", cwd, "npx", "--no-install", "kest");
    same("back", [(await run(cwd, "npm", ["install", "-D", `@kest-sh/cli@${version}`])).code, versions()], [0, [version, version]]);
  });
}
server.close();
rmSync(root, { recursive: true, force: true, maxRetries: 5 });
process.exitCode = failures ? 1 : 0;
