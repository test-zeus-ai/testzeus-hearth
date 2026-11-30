// Prints the gzipped size of the built JavaScript and CSS (run after `npm run build`).
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync } from "node:zlib";

const dir = new URL("../dist/assets/", import.meta.url).pathname;
const BUDGET_JS = 250 * 1024;
let js = 0;
let css = 0;
for (const f of readdirSync(dir)) {
  const gz = gzipSync(readFileSync(join(dir, f))).length;
  if (f.endsWith(".js")) js += gz;
  if (f.endsWith(".css")) css += gz;
}
process.stdout.write(`JS ${(js / 1024).toFixed(1)} kB gzip, CSS ${(css / 1024).toFixed(1)} kB gzip (JS budget 250 kB)\n`);
if (js > BUDGET_JS) process.exit(1);
