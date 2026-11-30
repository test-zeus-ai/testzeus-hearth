// Playwright Test against a Hearth farm: every project connects to the farm instead of launching
// a local browser. Each worker gets its own session, and so its own browser pod.
import { defineConfig } from "@playwright/test";

const url = process.env.HEARTH_URL ?? "http://localhost:8080";
const key = process.env.HEARTH_KEY;
if (!key) throw new Error("set HEARTH_KEY to a team's API key (`hearth key`)");
const ws = url.replace(/\/$/, "").replace(/^http/, "ws");

/** A project whose browser is the farm's `engine`. */
const farm = (engine) => ({
  name: engine,
  use: {
    browserName: engine,
    connectOptions: {
      wsEndpoint: `${ws}/playwright/${engine}`,
      // A header keeps the key out of URLs in logs and reports.
      headers: { Authorization: `Bearer ${key}` },
    },
  },
});

export default defineConfig({
  testDir: "tests",
  workers: 4,
  // Longer than the pool's queue timeout, in case the farm is busy.
  timeout: 180_000,
  use: { trace: "retain-on-failure" },
  projects: [farm("chromium"), farm("firefox"), farm("webkit")],
});
