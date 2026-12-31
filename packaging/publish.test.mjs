// Tries publish.mjs with the real npm client against a registry on this machine that fails in the ways npm can. Nothing
// leaves the machine. The packages hold stand-ins for the programs, so no build is needed.
//
//   node packaging/publish.test.mjs [part of the name of a case]
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { registry } from "./registry.mjs";

const root = mkdtempSync(join(tmpdir(), "kest-publish-"));
const pack = (version) => {
  const out = join(root, version), { status, stderr } = spawnSync(process.execPath, [join(import.meta.dirname, "pack.mjs"), join(root, "no-programs"), out, "--partial", "--version", version], { encoding: "utf8" });
  if (status !== 0) throw new Error(stderr);
  return out;
};
const dist = pack("1.2.3"), candidate = pack("1.2.3-rc.1");
const all = [...Object.keys(JSON.parse(readFileSync(join(import.meta.dirname, "platforms.json"), "utf8"))), "cli"].map((name) => `@kest-sh/${name}`);
const [platforms, cli] = [all.slice(0, -1), all.at(-1)];
const same = (what, found, wanted, out) => { if (!isDeepStrictEqual(found, wanted)) throw new Error(`${what}: ${JSON.stringify(found)} instead of ${JSON.stringify(wanted)}\n${out}`); };
const isFile = (path, name) => path.startsWith("tarballs/") && path.includes(`${name.split("/")[1]}-1.2.3`);

const servers = [];
let number = 0;
/** One release: `there` is on npm before, `change` alters it, `files` alters the directory that is published. */
async function release({ from = dist, there = [], change, files, intercept } = {}) {
  const home = join(root, `case-${(number += 1)}`), directory = join(home, "dist"), server = await registry({ intercept });
  servers.push(server);
  mkdirSync(home);
  cpSync(from, directory, { recursive: true });
  files?.(directory);
  const before = join(home, "before");
  mkdirSync(before);
  for (const name of there) cpSync(join(dist, `kest-sh-${name.split("/")[1]}-1.2.3.tgz`), join(before, `${name.split("/")[1]}-1.2.3.tgz`));
  server.add(before);
  change?.(server.packages);
  writeFileSync(join(home, "npmrc"), `${server.url.slice(5)}:_authToken=for-this-test-only\n`);
  const env = { ...process.env, npm_config_userconfig: join(home, "npmrc"), npm_config_cache: join(home, "cache"), npm_config_update_notifier: "false", npm_config_fetch_retries: "0", npm_config_provenance: "false" };
  const run = () => new Promise((done) => {
    const child = spawn(process.execPath, [join(import.meta.dirname, "publish.mjs"), directory, "--test-registry", server.url], { env, cwd: home });
    let out = "";
    for (const stream of [child.stdout, child.stderr]) stream.on("data", (text) => { out += text; });
    child.on("close", (code) => done({ code, out }));
  });
  return { ...server, run };
}
const passes = (how, wanted) => async () => {
  const it = await release(how), { code, out } = await it.run();
  same("exit code", code, 0, out);
  same("published", it.published, wanted, out);
  same("says so", out.includes("PASSED"), true, out);
  return it;
};
const stops = (how, why, wanted = []) => async () => {
  const it = await release(how), { code, out } = await it.run();
  same("exit code", code, 1, out);
  same("published", it.published, wanted, out);
  same(`says ${JSON.stringify(why)}`, out.includes(why), true, out);
};
/** Answers the first `times` requests that `match`, then no more. */
const first = (times, match, answer) => (request, path) => (match(request, path) && times-- > 0 ? answer : undefined);
const reads = (request) => request.method === "GET";
const other = (name) => (packages) => { packages.get(name).versions["1.2.3"].dist.integrity = "sha512-b3RoZXI="; };

const cases = {
  "platforms first, then the CLI": async () => {
    const it = await passes({}, all)();
    for (const name of all) same(`tags of ${name}`, it.packages.get(name)["dist-tags"], { latest: "1.2.3" });
  },
  "a prerelease does not become latest": async () => {
    const it = await passes({ from: candidate, there: all }, all)();
    for (const name of all) same(`tags of ${name}`, it.packages.get(name)["dist-tags"], { latest: "1.2.3", next: "1.2.3-rc.1" });
  },
  "everything is there": passes({ there: all }, []),
  "some are there": passes({ there: platforms.slice(0, 4) }, all.slice(4)),
  "a platform package has other contents": stops({ there: platforms.slice(0, 2), change: other(platforms[1]) }, "OTHER contents"),
  "the last package has other contents": stops({ there: all, change: other(cli) }, "OTHER contents"),
  "the CLI is there without a platform": stops({ there: all.slice(1) }, "a platform package is missing"),
  "the version was removed": stops({ there: platforms.slice(0, 1), change: (packages) => { delete packages.get(platforms[0]).versions["1.2.3"]; } }, "published before and removed"),
  "npm has only errors": stops({ intercept: (request, path) => (reads(request) && path === platforms[2] ? { status: 500, body: {} } : undefined) }, "npm answered 500"),
  "npm breaks every connection": stops({ intercept: (request) => (reads(request) ? "drop" : undefined) }, "npm gave no answer"),
  "npm refuses to answer": stops({ intercept: (request, path) => (path === platforms[2] ? { status: 403, body: {} } : undefined) }, "npm answered 403"),
  "npm recovers from broken connections": passes({ intercept: first(5, reads, "drop") }, all),
  "npm recovers from errors": passes({ there: platforms, intercept: first(5, reads, { status: 503, body: {} }) }, [cli]),
  "publishing fails at the fourth, then goes on": async () => {
    let puts = 0;
    const it = await release({ intercept: (request) => (request.method === "PUT" && (puts += 1) === 4 ? { status: 503, body: { error: "try later" } } : undefined) });
    const failed = await it.run();
    same("first run", [failed.code, it.published], [1, all.slice(0, 3)], failed.out);
    const { code, out } = await it.run();
    same("second run", [code, it.published], [0, all], out);
  },
  "npm lists a platform late": passes({ there: platforms.slice(0, 5), intercept: (() => { let asked = 0; return (request, path) => (reads(request) && path === platforms[5] && (asked += 1) < 6 ? { status: 404, body: {} } : undefined); })() }, all.slice(5)),
  "npm serves a file late: the CLI waits for it": async () => {
    let missing = 6, early = false;
    const it = await release({ intercept: (request, path) => {
      if (request.method === "PUT" && path === cli && missing > 0) early = true;
      return isFile(path, platforms[3]) && missing > 0 ? (missing -= 1, { status: 404, body: { error: "Not found" } }) : undefined;
    } });
    const { code, out } = await it.run();
    same("result", [code, it.published, early], [0, all, false], out);
  },
  "npm serves the file of the CLI late": passes({ intercept: first(6, (_, path) => isFile(path, cli), { status: 404, body: { error: "Not found" } }) }, all),
  "npm never serves a file": stops({ intercept: (_, path) => (isFile(path, platforms[3]) ? { status: 404, body: { error: "Not found" } } : undefined) }, "does not serve its file yet", platforms),
  "npm serves another file": stops({ intercept: (_, path) => (isFile(path, platforms[3]) ? { status: 200, body: Buffer.from("something else") } : undefined) }, "npm serves another file for @kest-sh/darwin-arm64", platforms),
  "a file was changed": stops({ files: (directory) => appendFileSync(join(directory, "kest-sh-cli-1.2.3.tgz"), "x") }, "is not the file that SHA256SUMS names"),
  "a file is missing": stops({ files: (directory) => rmSync(join(directory, "kest-sh-win32-x64-1.2.3.tgz")) }, "other files than SHA256SUMS names"),
  "a file too many": stops({ files: (directory) => writeFileSync(join(directory, "more.tgz"), "x") }, "other files than SHA256SUMS names"),
};

let failures = 0;
const chosen = Object.entries(cases).filter(([name]) => name.includes(process.argv[2] ?? "")), waiting = [...chosen];
// Only a few at once, because every one starts npm.
await Promise.all(Array.from({ length: 4 }, async () => {
  for (let next = waiting.shift(); next; next = waiting.shift()) {
    const [name, body] = next, started = Date.now();
    try {
      await body();
      console.log(`ok ${name} ${((Date.now() - started) / 1000).toFixed(1)} s`);
    } catch (error) {
      failures += 1;
      console.error(`FAILED ${name}: ${error.message}`);
    }
  }
}));
for (const server of servers) server.close();
rmSync(root, { recursive: true, force: true, maxRetries: 5 });
console.log(`${chosen.length - failures} of ${chosen.length} cases pass`);
process.exitCode = failures || chosen.length === 0 ? 1 : 0;
