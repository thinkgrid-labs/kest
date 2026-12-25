// Makes the npm packages, the archives and their checksums from built programs. Same input, same bytes. Needs Unix, because
// Windows keeps no executable permission.
//
//   node packaging/pack.mjs <directory with <platform>/kest> <output directory> [--partial] [--version <other>]
//
// `--partial` packs a stand-in for missing platforms, and `--version` names another version. Both are for tests only.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

const here = import.meta.dirname;
const root = resolve(here, "..");
const { values, positionals } = parseArgs({ allowPositionals: true, options: { partial: { type: "boolean" }, version: { type: "string" } } });
const [programs, out] = positionals.map((path) => resolve(path));
if (!out) throw new Error("usage: pack.mjs <programs> <output> [--partial] [--version <other>]");

const version = values.version ?? /^version = "(.+)"$/m.exec(readFileSync(join(root, "Cargo.toml"), "utf8"))?.[1];
const platforms = Object.keys(JSON.parse(readFileSync(join(here, "platforms.json"), "utf8")));
const legal = ["LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"];
const stage = mkdtempSync(join(tmpdir(), "kest-pack-"));
mkdirSync(out, { recursive: true });

const run = (command, args, cwd) => {
  const { error, status, stdout, stderr } = spawnSync(command, args, { cwd, encoding: "utf8" });
  if (error || status !== 0) throw error ?? new Error(`${command} ${args.join(" ")}: ${stderr}`);
  return stdout;
};
const shared = {
  version,
  license: "Apache-2.0",
  homepage: "https://github.com/thinkgrid-labs/kest#readme",
  bugs: "https://github.com/thinkgrid-labs/kest/issues",
  // npm compares this with the repository that publishes.
  repository: { type: "git", url: "git+https://github.com/thinkgrid-labs/kest.git" },
  publishConfig: { access: "public" },
};

function pack(directory, manifest) {
  writeFileSync(join(directory, "package.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  run("npm", ["pack", "--ignore-scripts", "--pack-destination", out], directory);
}

for (const platform of platforms) {
  const [os, cpu] = platform.split("-");
  const exe = os === "win32" ? "kest.exe" : "kest";
  const program = join(programs, platform, exe);
  const missing = !existsSync(program);
  if (missing && !values.partial) throw new Error(`${program} is missing`);
  const name = `@kest-sh/${platform}`;
  const directory = join(stage, platform);
  mkdirSync(join(directory, "bin"), { recursive: true });
  // Yarn 1 installs nothing if one of the packages cannot be found, also one that this machine does not need.
  if (missing) writeFileSync(join(directory, "bin", exe), "not built\n");
  else copyFileSync(program, join(directory, "bin", exe));
  // Transfers between build machines lose it.
  chmodSync(join(directory, "bin", exe), 0o755);
  for (const file of legal) copyFileSync(join(root, file), join(directory, file));
  writeFileSync(join(directory, "README.md"), `# ${name}\n\nThe program of [Kest](https://github.com/thinkgrid-labs/kest) for ${platform}. Install \`@kest-sh/cli\` instead.\n`);
  pack(directory, { name, description: `The program of Kest for ${platform}`, ...shared, os: [os], cpu: [cpu], preferUnplugged: true, files: ["bin", ...legal] });
  if (missing) continue;

  const top = `kest-v${version}-${platform}`;
  const archive = join(stage, top);
  mkdirSync(archive);
  for (const [from, to] of [[join(directory, "bin", exe), exe], ...legal.map((file) => [join(root, file), file])]) {
    copyFileSync(from, join(archive, to));
    chmodSync(join(archive, to), to === exe ? 0o755 : 0o644);
    utimesSync(join(archive, to), 1e9, 1e9);
  }
  utimesSync(archive, 1e9, 1e9);
  const files = [exe, ...legal].map((file) => `${top}/${file}`);
  if (os === "win32") {
    run("zip", ["-X", "-q", join(out, `${top}.zip`), ...files], stage);
  } else {
    const tar = join(stage, `${top}.tar`);
    const gnu = run("tar", ["--version"]).includes("GNU");
    run("tar", ["--format=ustar", ...(gnu ? ["--owner=0", "--group=0", "--numeric-owner"] : ["--uid=0", "--gid=0", "--numeric-owner"]), "-cf", tar, ...files], stage);
    run("gzip", ["-9", "-n", tar]);
    copyFileSync(`${tar}.gz`, join(out, `${top}.tar.gz`));
  }
}

const cli = join(stage, "cli");
cpSync(join(here, "cli"), cli, { recursive: true });
chmodSync(join(cli, "bin/kest.js"), 0o755);
for (const file of ["LICENSE", "NOTICE"]) copyFileSync(join(root, file), join(cli, file));
pack(cli, {
  name: "@kest-sh/cli",
  description: "Generate freely. Compile strictly. A strict TypeScript toolchain in one native program.",
  keywords: ["typescript", "strict", "type-check", "compiler", "static-analysis", "cli"],
  ...shared,
  bin: { kest: "bin/kest.js" },
  files: ["bin", "LICENSE", "NOTICE"],
  engines: { node: ">=18" },
  // Exactly this version: the program and the rules in it belong to one release.
  optionalDependencies: Object.fromEntries(platforms.map((platform) => [`@kest-sh/${platform}`, version])),
});
rmSync(stage, { recursive: true });

const files = readdirSync(out).filter((file) => file !== "SHA256SUMS").sort();
const sums = files.map((file) => `${createHash("sha256").update(readFileSync(join(out, file))).digest("hex")}  ${file}\n`);
writeFileSync(join(out, "SHA256SUMS"), sums.join(""));
process.stdout.write(sums.join(""));
