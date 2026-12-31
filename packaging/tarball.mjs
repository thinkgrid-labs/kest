// Reads one file out of an npm package, without writing anything.
import { gunzipSync } from "node:zlib";

/** The contents of `path` in a tarball, such as "package.json". */
export function read(tarball, path) {
  const tar = gunzipSync(tarball);
  for (let at = 0; at < tar.length; ) {
    const name = tar.toString("utf8", at, at + 100).replace(/\0.*$/s, "");
    const size = parseInt(tar.toString("utf8", at + 124, at + 136), 8) || 0;
    if (name === `package/${path}`) return tar.subarray(at + 512, at + 512 + size);
    at += 512 + Math.ceil(size / 512) * 512;
  }
  throw new Error(`no ${path} in the package`);
}

export const manifest = (tarball) => JSON.parse(read(tarball, "package.json").toString("utf8"));
