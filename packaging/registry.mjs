// A registry on this machine that serves the packages in a directory, and nothing else.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { manifest } from "./tarball.mjs";

/**
 * Starts it. `add` publishes a further directory; the last one added is `latest`. `npm publish` works too, and `published`
 * lists what it brought. `intercept(request, path)` can answer in place of the registry with `{ status, body }`, or with
 * "drop" to break the connection.
 */
export async function registry({ intercept } = {}) {
  const packages = new Map(), tarballs = new Map(), published = [];
  const put = (file, data, tags) => {
    const found = manifest(data), { name, version } = found;
    tarballs.set(`tarballs/${file}`, data);
    const integrity = `sha512-${createHash("sha512").update(data).digest("base64")}`;
    const known = packages.get(name) ?? { name, "dist-tags": {}, versions: {}, time: {} };
    for (const tag of tags) known["dist-tags"][tag] = version;
    known.versions[version] = { ...found, dist: { tarball: `${url}tarballs/${file}`, integrity, shasum: createHash("sha1").update(data).digest("hex") } };
    known.time[version] = "2020-01-01T00:00:00.000Z"; // Old enough for package managers that wait some days.
    packages.set(name, known);
  };
  const receive = (body) => {
    const [[file, { data }]] = Object.entries(body._attachments), [version] = Object.keys(body.versions);
    if (packages.get(body.name)?.versions[version]) return { status: 403, body: { error: "cannot publish over an existing version" } };
    put(file.replaceAll("/", "-"), Buffer.from(data, "base64"), Object.keys(body["dist-tags"]));
    published.push(body.name);
    return { status: 200, body: { ok: true } };
  };
  const server = createServer((request, response) => {
    const path = decodeURIComponent(request.url.split("?")[0]).slice(1), parts = [];
    request.on("data", (part) => parts.push(part)).on("end", () => {
      const found = intercept?.(request, path)
        ?? (request.method === "PUT" ? receive(JSON.parse(Buffer.concat(parts))) : undefined)
        ?? (tarballs.has(path) ? { status: 200, body: tarballs.get(path) } : packages.has(path) ? { status: 200, body: packages.get(path) } : { status: 404, body: {} });
      if (found === "drop") return request.socket.destroy();
      const raw = Buffer.isBuffer(found.body);
      response.writeHead(found.status, { "content-type": raw ? "application/octet-stream" : "application/json" });
      response.end(raw ? found.body : JSON.stringify(found.body));
    });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const url = `http://127.0.0.1:${server.address().port}/`;
  const add = (directory) => {
    for (const file of readdirSync(directory).filter((name) => name.endsWith(".tgz"))) put(file, readFileSync(join(directory, file)), ["latest"]);
  };
  return { url, add, packages, published, close: () => { server.close(); server.closeAllConnections(); } };
}
