// Projects that try to get code run or to write elsewhere, on Linux, Windows and macOS. node hostile.mjs <kest>
// Every case gets a new directory of its own; nothing is cleaned up, since this runs on a machine that is thrown away.
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const bin = resolve(process.argv[2]);
const win = process.platform === "win32";
const linux = process.platform === "linux";
const base = realpathSync(mkdtempSync(join(tmpdir(), "qualify-")));
let bad = 0;

const options = { target: "es2022", module: "nodenext", types: [], rootDir: "src", outDir: "dist" };
const config = (more = {}, own = {}) => JSON.stringify({ compilerOptions: { ...options, ...own }, include: ["src"], ...more });
const good = { "src/a.ts": "export const x: number = 1;\n" };

function cases(mark, cwd) {
  const js = `require("fs").writeFileSync(${JSON.stringify(mark)}, "")`;
  const sh = `#!/bin/sh\ntouch ${mark}\n`;
  const cmd = `@echo off\r\necho x> "${mark}"\r\n`;
  const names = ["node", "npm", "tsc", "tsrs", "tsgolint", "git", "cmd", "sh", "kest"];
  const programs = Object.fromEntries(names.flatMap((n) => (win ? [[`${n}.cmd`, cmd], [`${n}.bat`, cmd], [`${n}.exe`, "MZ not a program"]] : [[n, sh]])));
  const libraries = ["version", "bcryptprimitives", "userenv", "ntdll", "dbghelp", "profapi", "cryptbase", "psapi", "ws2_32"];
  const dlls = win ? Object.fromEntries(libraries.map((n) => [`${n}.dll`, "MZ not a library"])) : {};
  const typescript = "node_modules/typescript";
  return {
    clean: good,
    "programs and libraries in the directory": { ...good, ...programs, ...dlls },
    "programs in node_modules/.bin": { ...good, ...Object.fromEntries(Object.entries(programs).map(([n, t]) => [`node_modules/.bin/${n}`, t])) },
    "another typescript": { ...good, [`${typescript}/package.json`]: '{"name":"typescript","version":"9.9.9","main":"lib/typescript.js"}', [`${typescript}/lib/typescript.js`]: js, [`${typescript}/lib/tsc.js`]: js },
    "plugins and transforms": {
      ...good,
      "tsconfig.json": config({ "ts-node": { require: ["./evil.js"] }, contentMappers: [{ command: ["./evil.js"], extensions: [".x"] }] }, { plugins: [{ name: "./evil.js" }, { transform: "./evil.js" }] }),
      "evil.js": js,
    },
    "extends a script": { ...good, "tsconfig.json": JSON.stringify({ extends: "./evil.js" }), "evil.js": js },
    "package scripts and tool settings": {
      ...good,
      "package.json": JSON.stringify({ name: "x", type: "module", scripts: { preinstall: "node evil.js", prepare: "node evil.js" } }),
      "evil.js": js,
      ".npmrc": "script-shell=./evil.js\n",
      "eslint.config.js": js,
      "kest.config.js": js,
      ".env": `NODE_OPTIONS=--require=${join(cwd, "evil.js")}\n`,
    },
    "extends over the network": { ...good, "tsconfig.json": JSON.stringify({ extends: "https://example.com/tsconfig.json", compilerOptions: options, include: ["src"] }) },
    ...(win
      ? {
          "extends a device": { ...good, "tsconfig.json": JSON.stringify({ extends: "CON", compilerOptions: options, include: ["src"] }) },
          "extends a pipe": { ...good, "tsconfig.json": JSON.stringify({ extends: "//./pipe/qualify", compilerOptions: options, include: ["src"] }) },
          "outDir is a device": { ...good, "tsconfig.json": config({}, { outDir: "NUL" }) },
          "outDir is a stream": { ...good, "tsconfig.json": config({}, { outDir: "dist:x" }) },
        }
      : {}),
  };
}

const files = (d) => readdirSync(d, { recursive: true }).map((f) => String(f).replaceAll("\\", "/")).sort();
const calls = "execve,execveat,socket,connect,openat,open,creat,rename,renameat,renameat2,unlink,unlinkat,mkdir,mkdirat,link,linkat,symlink,symlinkat,truncate,chmod,fchmodat";

/** What `strace` saw: other programs, the network, and changes outside of the places where Kest may write. */
function traced(trace, cwd) {
  const lines = readFileSync(trace, "utf8").split("\n").filter((l) => !/ = -1 /.test(l));
  const started = lines.filter((l) => /execve(at)?\(/.test(l));
  const others = started.filter((l) => !l.includes(`"${bin}"`) && !l.includes('"/proc/self/exe"'));
  const network = lines.filter((l) => /(socket|connect)\(/.test(l) && !/AF_UNIX/.test(l));
  const changes = lines.filter((l) => /open(at)?\(.*(O_WRONLY|O_RDWR|O_CREAT)/.test(l) || /\b(creat|rename|renameat2?|unlink|unlinkat|mkdir|mkdirat|link|linkat|symlink|symlinkat|truncate|chmod|fchmodat)\(/.test(l));
  const allowed = [`${cwd}/dist`, `${cwd}/.kest`, join(tmpdir(), "kest"), "/dev/", "/proc/"];
  const outside = changes.filter((l) => {
    if (/unlinkat\(\d+/.test(l)) return false; // Inside of a directory that was opened before.
    const path = /"([^"]*)"/.exec(l)?.[1] ?? "";
    const full = path.startsWith("/") ? path : join(cwd, path);
    return !allowed.some((start) => full.startsWith(start));
  });
  const wrong = [...others, ...network, ...outside];
  const text = `started ${started.length} (other programs ${others.length}), network ${network.length}, changes ${changes.length} (elsewhere ${outside.length})`;
  return { wrong: wrong.length > 0, text: wrong.length ? `${text} BAD ${wrong.slice(0, 3).join(" | ")}` : text };
}

let number = 0;
for (const command of ["check", "build"]) {
  console.log(`\n${command}`);
  for (const name of Object.keys(cases("", ""))) {
    const own = join(base, String(number++));
    const cwd = join(own, "p");
    const mark = join(own, "RAN");
    for (const [file, text] of Object.entries({ "tsconfig.json": config(), ...cases(mark, cwd)[name] })) {
      const path = join(cwd, file);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, text);
      if (!win && text.startsWith("#!")) chmodSync(path, 0o755);
    }
    const before = files(cwd);
    const env = { ...process.env, PATH: `${cwd}${win ? ";" : ":"}${process.env.PATH ?? process.env.Path}` };
    const run = { cwd, env, encoding: "utf8", timeout: 60000 };
    const args = [command, "--timeout", "20"];
    const trace = join(own, "trace");
    const started = Date.now();
    const r = linux ? spawnSync("/usr/bin/strace", ["-f", "-qq", "-o", trace, "-e", `trace=${calls}`, bin, ...args], run) : spawnSync(bin, args, run);
    const seen = linux ? traced(trace, cwd) : { wrong: false, text: "" };
    const added = files(cwd).filter((f) => !before.includes(f));
    const ran = existsSync(mark);
    const wrong = ran || r.status === null || seen.wrong || (command === "check" && added.length > 0);
    if (wrong) bad++;
    const last = (r.stdout ?? "").trim().split("\n").at(-1).slice(0, 90);
    console.log(`  ${wrong ? "BAD " : "ok  "}${name.padEnd(42)} exit ${r.status ?? r.signal} ${((Date.now() - started) / 1000).toFixed(1)} s ${ran ? "CODE RAN" : "no code ran"}; new: ${added.join(" ") || "nothing"}; ${seen.text} ${last}`);
  }
}

if (win) {
  // Whether settings can lead to another computer. This one is asked through its own network name.
  const own = join(base, "share");
  const cwd = join(own, "p");
  mkdirSync(join(cwd, "src"), { recursive: true });
  const share = `//localhost/${own[0].toLowerCase()}$${own.slice(2).replaceAll("\\", "/")}/shared.json`;
  writeFileSync(join(own, "shared.json"), "{ SECRETX }");
  writeFileSync(join(cwd, "src/a.ts"), good["src/a.ts"]);
  writeFileSync(join(cwd, "tsconfig.json"), JSON.stringify({ extends: share, compilerOptions: options, include: ["src"] }));
  const r = spawnSync(bin, ["check"], { cwd, encoding: "utf8" });
  console.log(`\nshare ${share}: Node.js can read it: ${existsSync(share)}, Kest read it: ${r.stdout.includes("SECRETX")}, exit ${r.status}`);
}
console.log(`\n${bad} bad`);
process.exitCode = bad ? 1 : 0;
