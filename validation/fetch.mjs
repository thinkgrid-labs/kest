// Downloads the public projects in corpora.json at their pinned commits, into validation/work.
//
//   node validation/fetch.mjs <name ...>
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync } from "node:fs";

process.chdir(new URL(".", import.meta.url).pathname);
const corpora = JSON.parse(readFileSync("corpora.json", "utf8"));
for (const name of process.argv.slice(2)) {
  const { repo, commit, paths, install } = corpora[name] ?? {};
  if (!repo) throw new Error(`unknown corpus ${name}`);
  const directory = `work/${name}`;
  const run = (command, args) => {
    const { status } = spawnSync(command, args, { cwd: directory, stdio: ["ignore", "ignore", "inherit"] });
    if (status !== 0) throw new Error(`${name}: ${command} ${args.join(" ")} failed`);
  };
  if (!existsSync(`${directory}/.git`)) {
    mkdirSync(directory, { recursive: true });
    run("git", ["init", "--quiet"]);
    if (paths) run("git", ["sparse-checkout", "set", ...paths]);
    run("git", ["fetch", "--quiet", "--depth", "1", "--filter=blob:none", repo, commit]);
  }
  run("git", ["-c", "advice.detachedHead=false", "checkout", "--quiet", commit]);
  // Never with the project's own scripts: only its files are needed.
  for (const [command, ...args] of install ?? []) run(command, args);
  console.log(`${name} ${commit}`);
}
