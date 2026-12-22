// Writes a .br and a .gz next to each text file of the build, so the gateway sends them small
// without compressing anything itself. Runs as part of `npm run build`.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { extname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const dist = fileURLToPath(new URL("../dist/", import.meta.url));
const TEXT = new Set([".html", ".js", ".css", ".svg", ".json", ".txt"]);
let raw = 0;
let sent = 0;
for (const entry of readdirSync(dist, { recursive: true, withFileTypes: true })) {
  if (!entry.isFile() || !TEXT.has(extname(entry.name))) continue;
  const path = join(entry.parentPath, entry.name);
  const data = readFileSync(path);
  const br = brotliCompressSync(data, { params: { [constants.BROTLI_PARAM_SIZE_HINT]: data.length } });
  const gz = gzipSync(data, { level: 9 });
  // A tiny file can grow; the gateway then sends the original.
  if (br.length < data.length) writeFileSync(`${path}.br`, br);
  if (gz.length < data.length) writeFileSync(`${path}.gz`, gz);
  raw += data.length;
  sent += Math.min(br.length, data.length);
}
process.stdout.write(`Compressed ${(raw / 1024).toFixed(0)} kB of text to ${(sent / 1024).toFixed(0)} kB (brotli)\n`);
