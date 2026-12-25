// A registry on this machine that serves the packages in a directory, and nothing else.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";

/** The package.json in a tarball. */
function manifest(tarball) {
  const tar = gunzipSync(tarball);
  for (let at = 0; at < tar.length; ) {
    const name = tar.toString("utf8", at, at + 100).replace(/\0.*$/s, "");
    const size = parseInt(tar.toString("utf8", at + 124, at + 136), 8) || 0;
    if (name === "package/package.json") return JSON.parse(tar.toString("utf8", at + 512, at + 512 + size));
    at += 512 + Math.ceil(size / 512) * 512;
  }
  throw new Error("no package.json");
}

/** Starts it. `add` publishes a further directory; the last one added is `latest`. */
export async function registry() {
  const packages = new Map(), tarballs = new Map();
  const server = createServer((request, response) => {
    const path = decodeURIComponent(request.url.split("?")[0]).slice(1);
    const found = tarballs.get(path) ?? (packages.has(path) && JSON.stringify(packages.get(path)));
    response.writeHead(found ? 200 : 404, { "content-type": typeof found === "string" ? "application/json" : "application/octet-stream" });
    response.end(found || "{}");
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const url = `http://127.0.0.1:${server.address().port}/`;
  const add = (directory) => {
    for (const file of readdirSync(directory).filter((name) => name.endsWith(".tgz"))) {
      const data = readFileSync(join(directory, file)), found = manifest(data), { name, version } = found;
      tarballs.set(`tarballs/${file}`, data);
      const integrity = `sha512-${createHash("sha512").update(data).digest("base64")}`;
      const known = packages.get(name) ?? { name, "dist-tags": {}, versions: {}, time: {} };
      known["dist-tags"].latest = version;
      known.versions[version] = { ...found, dist: { tarball: `${url}tarballs/${file}`, integrity, shasum: createHash("sha1").update(data).digest("hex") } };
      known.time[version] = "2020-01-01T00:00:00.000Z"; // Old enough for package managers that wait some days.
      packages.set(name, known);
    }
  };
  return { url, add, close: () => server.close() };
}
