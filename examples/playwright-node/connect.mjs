// The smallest Hearth client: connect, open a page, close. `node connect.mjs [engine]`.
import { chromium, firefox, webkit } from "@playwright/test";

const engines = { chromium, firefox, webkit };
const engine = process.argv[2] ?? "chromium";
const url = (process.env.HEARTH_URL ?? "http://localhost:8080").replace(/\/$/, "");
const key = process.env.HEARTH_KEY;
if (!key) throw new Error("set HEARTH_KEY to a team's API key (`hearth key`)");
if (!engines[engine]) throw new Error(`engine must be one of ${Object.keys(engines).join(", ")}`);

const browser = await engines[engine].connect(`${url.replace(/^http/, "ws")}/playwright/${engine}`, {
  headers: { Authorization: `Bearer ${key}` },
});
try {
  const page = await browser.newPage();
  await page.goto("https://example.com");
  console.log(`${engine}: ${await page.title()}`);
} finally {
  await browser.close();
}
