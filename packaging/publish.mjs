// Publishes the npm packages of a release. Started again after an error, it goes on where it stopped.
//
//   node packaging/publish.mjs <directory of pack.mjs>
//
// - What npm has already is compared, never just skipped. Other contents end the release.
// - `@kest-sh/cli` follows only when npm serves the files of all platform packages: npm lists a version some minutes before
//   its file can be downloaded, and until then an installation would fail.
// - "Not there yet" is waited for. Anything unexpected ends the release.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { manifest } from "./tarball.mjs";

const { values, positionals } = parseArgs({ allowPositionals: true, options: { "test-registry": { type: "string" } } });
const registry = values["test-registry"] ?? "https://registry.npmjs.org/";
// For 0.1.0, npm needed up to 5 minutes.
const [limit, pause] = values["test-registry"] ? [3_000, 50] : [20 * 60_000, 10_000];

class Stop extends Error {}
class NotYet extends Error {}
const stop = (message) => { throw new Stop(message); };
const hash = (kind, data, form) => createHash(kind).update(data).digest(form);

/** The packages in the directory, in the order of publishing. Every file has to be the one that SHA256SUMS names. */
function packed(directory) {
  const sums = new Map(readFileSync(join(directory, "SHA256SUMS"), "utf8").trim().split("\n").map((line) => line.split("  ").reverse()));
  const there = readdirSync(directory).filter((name) => name !== "SHA256SUMS").sort();
  if (there.join() !== [...sums.keys()].sort().join()) stop(`${directory} has other files than SHA256SUMS names: ${there.join(" ")}`);
  for (const [file, sum] of sums) if (hash("sha256", readFileSync(join(directory, file)), "hex") !== sum) stop(`${file} is not the file that SHA256SUMS names`);

  const { version } = manifest(readFileSync(join(directory, there.find((name) => name.startsWith("kest-sh-cli-")) ?? stop("there is no package of the CLI"))));
  const platforms = Object.keys(JSON.parse(readFileSync(join(import.meta.dirname, "platforms.json"), "utf8")));
  return [...platforms, "cli"].map((short) => {
    const name = `@kest-sh/${short}`, file = join(directory, `kest-sh-${short}-${version}.tgz`), data = readFileSync(file), found = manifest(data);
    if (found.name !== name || found.version !== version) stop(`${file} is ${found.name}@${found.version}`);
    return { name, version, file, sha256: hash("sha256", data, "hex"), integrity: `sha512-${hash("sha512", data, "base64")}`, tag: version.includes("-") ? "next" : "latest" };
  });
}

/** What npm has at an address, or nothing for 404. */
async function get(url) {
  let response, body;
  try {
    response = await fetch(url, { headers: { "cache-control": "no-cache" }, signal: AbortSignal.timeout(60_000) });
    body = Buffer.from(await response.arrayBuffer());
  } catch (error) {
    throw new NotYet(`npm gave no answer for ${url}: ${error.cause?.message ?? error.message}`);
  }
  if (response.status === 200) return body;
  if (response.status === 404) return undefined;
  if (response.status === 429 || response.status >= 500) throw new NotYet(`npm answered ${response.status} for ${url}`);
  return stop(`npm answered ${response.status} for ${url}`);
}

/** Only reading is repeated, because it changes nothing. */
async function patiently(attempt) {
  for (const end = Date.now() + limit; ; ) {
    try {
      return await attempt();
    } catch (error) {
      if (!(error instanceof NotYet)) throw error;
      if (Date.now() >= end) stop(`${error.message}. Gave up after ${limit / 1000} seconds`);
      await new Promise((done) => setTimeout(done, pause));
    }
  }
}

/** The entry of this version, if npm lists it with the same contents. Nothing if npm does not have the version. */
async function listed({ name, version, integrity }) {
  const body = await get(`${registry}${name.replace("/", "%2f")}`);
  if (!body) return undefined;
  const { versions, time, "dist-tags": tags } = JSON.parse(body.toString("utf8"));
  const found = versions?.[version];
  if (!found) {
    if (time?.unpublished || time?.[version]) stop(`${name}@${version} was published before and removed. The version cannot be used again`);
    return undefined;
  }
  if (found.dist?.integrity !== integrity) stop(`${name}@${version} is on npm with OTHER contents\n  found  ${found.dist?.integrity}\n  wanted ${integrity}`);
  return { tarball: found.dist.tarball, tags };
}

/** Everybody can install it: npm lists it, `latest` or `next` names it, and the file can be downloaded and is the right one. */
async function served(one) {
  const { name, version, sha256, tag } = one, found = await listed(one);
  if (!found) throw new NotYet(`npm does not list ${name}@${version} yet`);
  if (found.tags?.[tag] !== version) throw new NotYet(`"${tag}" of ${name} is ${found.tags?.[tag]}, not ${version}`);
  if (!found.tarball?.startsWith(registry)) stop(`npm names another place for the file of ${name}: ${found.tarball}`);
  const data = await get(found.tarball);
  if (!data) throw new NotYet(`npm lists ${name}@${version}, but does not serve its file yet`);
  if (hash("sha256", data, "hex") !== sha256) stop(`npm serves another file for ${name}@${version}`);
  console.log(`ok  ${name}@${version} can be installed, and is the right file`);
}

function publish({ name, version, file, tag }) {
  const { error, status } = spawnSync("npm", ["publish", file, "--access", "public", "--tag", tag, "--ignore-scripts", "--registry", registry], { stdio: "inherit" });
  if (error || status !== 0) stop(`npm did not publish ${name}@${version}, and nothing after it was published. Find the reason, then run this again`);
}

try {
  if (values["test-registry"] && !/^http:\/\/127\.0\.0\.1:\d+\/$/.test(registry)) stop("--test-registry is only for this machine");
  if (positionals.length !== 1) stop("usage: publish.mjs <directory of pack.mjs>");
  const packages = packed(resolve(positionals[0])), cli = packages.at(-1), platforms = packages.slice(0, -1);
  // All are looked at before the first is published.
  const there = new Set(), found = await Promise.all(packages.map((one) => patiently(() => listed(one))));
  packages.forEach((one, at) => { if (found[at]) there.add(one); });
  for (const one of packages) console.log(`    ${one.name}@${one.version}: ${there.has(one) ? "is there with the same contents" : "to publish"}`);
  if (there.has(cli) && there.size < packages.length) stop("the CLI is on npm, but a platform package is missing");
  for (const one of platforms) if (!there.has(one)) publish(one);
  await Promise.all(platforms.map((one) => patiently(() => served(one))));
  if (!there.has(cli)) publish(cli);
  await patiently(() => served(cli));
  console.log(`PASSED: ${cli.version} is on npm`);
} catch (error) {
  console.error(`\nSTOPPED. The release does not go on.\n${error instanceof Stop ? error.message : error.stack}`);
  // Not only the exit code: other packages may still be waited for.
  process.exit(1);
}
