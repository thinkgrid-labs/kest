// Installs a release from npm as a user would, with npm, pnpm and Yarn, and tries what nobody may get wrong: a violation, a
// check that does not finish, another policy, a linked output directory, and no network. Runs after publishing, on every platform.
//
//   node packaging/smoke.mjs <directory of pack.mjs> [--local] [--with npm,pnpm,yarn] [--offline]
//
// The directory says what is right: what npm serves has to be the same. `--local` takes the packages from a registry on this
// machine instead of npm, to try the test itself. `--offline` cuts the network off. It needs `unshare` without root on Linux
// and an administrator with the firewall switched on on Windows, and fails if that does not work.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { registry as local } from "./registry.mjs";
import { manifest, read } from "./tarball.mjs";

const { values, positionals } = parseArgs({ allowPositionals: true, options: { local: { type: "boolean" }, offline: { type: "boolean" }, with: { type: "string", default: "npm,pnpm,yarn" } } });
if (positionals.length !== 1) throw new Error("usage: smoke.mjs <directory of pack.mjs> [--local] [--with npm,pnpm,yarn] [--offline]");
const directory = resolve(positionals[0]);
const windows = process.platform === "win32", platform = `${process.platform}-${process.arch}`, exe = windows ? "kest.exe" : "kest";

const packages = {};
for (const file of readdirSync(directory).filter((name) => name.endsWith(".tgz"))) {
  const data = readFileSync(join(directory, file)), { name, version } = manifest(data);
  packages[name] = { version, integrity: `sha512-${createHash("sha512").update(data).digest("base64")}`, data };
}
const { version } = packages["@kest-sh/cli"], program = read(packages[`@kest-sh/${platform}`].data, `bin/${exe}`);

const server = values.local ? await local() : undefined;
server?.add(directory);
const registry = server?.url ?? "https://registry.npmjs.org/";
// `native` also turns a short name of Windows, such as RUNNER~1, into the long one. The firewall does not know short names.
const root = realpathSync.native(mkdtempSync(join(tmpdir(), "kest-smoke-")));
writeFileSync(join(root, "user.npmrc"), `registry=${registry}\n`);
const environment = { ...process.env, npm_config_userconfig: join(root, "user.npmrc"), npm_config_registry: registry, YARN_REGISTRY: registry, npm_config_update_notifier: "false", npm_config_audit: "false", npm_config_fund: "false" };

const run = (cwd, env, command, ...args) => new Promise((done, failed) => {
  // The package managers are batch files on Windows, which need a shell.
  const child = spawn(command, args, { cwd, env, shell: windows && !command.endsWith(".exe") });
  let stdout = "", stderr = "";
  child.stdout.setEncoding("utf8").on("data", (text) => { stdout += text; });
  child.stderr.setEncoding("utf8").on("data", (text) => { stderr += text; });
  child.on("error", failed).on("close", (code) => done({ code, stdout, stderr }));
});
const start = { npm: ["npx", "--no-install", "kest"], pnpm: ["pnpm", "exec", "kest"], yarn: ["yarn", "--silent", "kest"] };

async function use(manager, log) {
  const cwd = join(root, manager), home = join(root, `${manager}-home`), victim = join(root, `${manager}-victim`);
  const env = { ...environment, npm_config_cache: join(home, "npm"), npm_config_store_dir: join(home, "pnpm"), YARN_CACHE_FOLDER: join(home, "yarn") };
  const put = (path, text) => { mkdirSync(dirname(path), { recursive: true }); writeFileSync(path, text); };
  const same = (what, found, wanted, done) => {
    if (found !== wanted) throw new Error(`${what}: ${JSON.stringify(found)} instead of ${JSON.stringify(wanted)}\n${done ? done.stdout + done.stderr : ""}`);
    log(`ok  ${manager}: ${what}`);
  };
  put(join(cwd, "package.json"), '{ "name": "smoke", "version": "1.0.0", "private": true, "type": "module" }\n');

  // The servers of npm do not all have a new version at the same moment.
  let installed;
  for (let turn = 1; turn <= 6; turn += 1) {
    installed = await run(cwd, env, manager, manager === "npm" ? "install" : "add", "-D", `@kest-sh/cli@${version}`);
    if (installed.code === 0 || values.local) break;
    log(`--  ${manager}: installing failed, turn ${turn} of 6`);
    await new Promise((done) => setTimeout(done, 30_000));
  }
  same("install", installed.code, 0, installed);
  same("no TypeScript beside it", ["typescript", "tsrs"].some((name) => existsSync(join(cwd, "node_modules", name))), false);
  const cli = realpathSync(join(cwd, "node_modules/@kest-sh/cli"));
  const native = join(cli, "..", platform, "bin", exe);
  same("the program is the one of this release", readFileSync(native).equals(program), true);
  if (manager === "npm") {
    const lock = JSON.parse(readFileSync(join(cwd, "package-lock.json"), "utf8")).packages;
    for (const [name, { integrity }] of Object.entries(packages)) same(`contents of ${name}`, lock[`node_modules/${name}`]?.integrity, integrity);
  }

  // Yarn and pnpm can turn every failure into 1. The exact code is read from the program itself.
  const kest = (...args) => run(cwd, env, ...start[manager], ...args), direct = (...args) => run(cwd, env, native, ...args);
  const good = async (what, ...args) => { const done = await kest(...args); same(what, done.code, 0, done); return done; };
  const shown = await good("--version", "--version"), fingerprint = /^policy fingerprint ([0-9a-f]{64})$/m.exec(shown.stdout)?.[1];
  same("version", shown.stdout.includes(`kest ${version.split("-")[0]} (policy `) && fingerprint !== undefined, true, shown);
  await good("--help", "--help");
  await good("init", "init");
  put(join(cwd, "src/a.ts"), "export const a: number = 1;\n");
  await good("check, with the right policy", "check", "--expect-policy", fingerprint);
  await good("build", "build");
  same("output", existsSync(join(cwd, "dist/a.js")), true);

  if (values.offline) await offline(manager, cwd, env, cli, native, same);

  const wrong = fingerprint.slice(0, -1) + (fingerprint.endsWith("0") ? "1" : "0");
  let done = await direct("check", "--expect-policy", wrong);
  same("another policy: no verdict", done.code, 3, done);
  done = await kest("check", "--expect-policy", wrong);
  same(`another policy, through ${manager}: not passed`, done.code !== 0, true, done);

  rmSync(join(cwd, "dist"), { recursive: true });
  put(join(cwd, "src/b.ts"), "export const b: any = 1;\n");
  done = await direct("check", "--format", "json");
  same("a violation", done.code, 1, done);
  same("a violation: in the report", JSON.parse(done.stdout).diagnostics.some((one) => one.code === "ANY001"), true, done);
  done = await kest("build");
  same(`a violation, build through ${manager}`, done.code, 1, done);
  same("a violation: nothing is written", existsSync(join(cwd, "dist")), false);

  put(join(cwd, "src/b.ts"), "export const b: number = ;\n");
  done = await direct("check", "--format", "json");
  const report = JSON.parse(done.stdout);
  same("a check that does not finish: no verdict", done.code, 3, done);
  same("a check that does not finish: not passed in the report", report.status !== "passed" && report.incomplete.length > 0, true, done);
  done = await kest("check");
  same(`a check that does not finish, through ${manager}: not passed`, done.code !== 0, true, done);
  rmSync(join(cwd, "src/b.ts"));

  // REV-001: a build deleted a file of the user behind such a link.
  put(join(victim, "a.js.strict-new"), "precious");
  // "junction" matters only on Windows, where it needs no special right.
  symlinkSync(victim, join(cwd, "dist"), "junction");
  done = await direct("build");
  same("dist is a link: refused", done.code, 3, done);
  same("dist is a link: the files behind it", readdirSync(victim).join() === "a.js.strict-new" && readFileSync(join(victim, "a.js.strict-new"), "utf8") === "precious", true);
}

/** Works without a network. A connection that has to fail shows first that there is none. */
async function offline(manager, cwd, env, cli, native, same) {
  let before = [], node = process.execPath;
  const rules = [];
  if (process.platform === "darwin") before = ["sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"];
  if (process.platform === "linux") before = ["unshare", "--user", "--map-root-user", "--net"];
  if (windows) {
    // A copy, because the other package managers still need Node.js and its network.
    node = join(root, `${manager}-offline.exe`);
    copyFileSync(process.execPath, node);
    for (const path of [node, native]) {
      const rule = `kest-smoke-${manager}-${rules.length}`, added = await run(cwd, env, "netsh.exe", "advfirewall", "firewall", "add", "rule", `name=${rule}`, "dir=out", "action=block", `program=${path}`);
      same("firewall", added.code, 0, added);
      rules.push(rule);
    }
  }
  try {
    const cut = (...args) => run(cwd, env, ...before, node, ...args);
    let done = await cut("-e", "fetch('https://registry.npmjs.org/').then(() => process.exit(0), () => process.exit(9))");
    same("there is no network", done.code, 9, done);
    for (const command of ["check", "build"]) {
      done = await cut(join(cli, "bin/kest.js"), command);
      same(`${command} without a network`, done.code, 0, done);
    }
  } finally {
    for (const rule of rules) await run(cwd, env, "netsh.exe", "advfirewall", "firewall", "delete", "rule", `name=${rule}`);
  }
}

console.log(`${platform}, Node.js ${process.version}, ${version} from ${registry}`);
let failures = 0;
await Promise.all(values.with.split(",").map(async (manager) => {
  const lines = [];
  try {
    await use(manager, (line) => lines.push(line));
  } catch (error) {
    failures += 1;
    lines.push(`FAILED ${manager}: ${error.message}`);
  }
  console.log(lines.join("\n"));
}));
server?.close();
rmSync(root, { recursive: true, force: true, maxRetries: 5 });
console.log(failures ? `FAILED on ${platform}` : `PASSED on ${platform}`);
process.exitCode = failures ? 1 : 0;
