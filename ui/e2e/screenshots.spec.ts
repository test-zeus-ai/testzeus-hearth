import { expect, test } from "@playwright/test";
import { signIn } from "./helpers";

// Full-page screenshots of every page, both themes, three widths, written to ui/screenshots/.
// Animations are frozen so the shots are stable.

const WIDTHS = [360, 768, 1440];
const THEMES = ["light", "dark"] as const;
const PAGES = [
  { name: "sessions", path: "/", ready: "tbody tr" },
  { name: "session-live", path: "/sessions/s_7Kq2fA91bX", ready: ".live__img" },
  { name: "session-device", path: "/sessions/s_1Vb6hJ33kL", ready: ".live__img" },
  { name: "session-failed", path: "/sessions/s_Jk2lZ06xC1", ready: ".meta" },
  { name: "session-done", path: "/sessions/s_4Qw7eR62tY", ready: "video" },
  { name: "pools", path: "/pools", ready: ".pool" },
  { name: "apps", path: "/apps", ready: ".app" },
  { name: "connect", path: "/connect", ready: ".snippet" },
  { name: "hosts", path: "/hosts", ready: ".host" },
  { name: "host", path: "/hosts/mac-1", ready: ".plan-row" },
  { name: "host-unreachable", path: "/hosts/mac-2", ready: ".plan-row" },
];

test.skip(!process.env.SCREENSHOTS, "set SCREENSHOTS=1 to capture screenshots");

for (const theme of THEMES) {
  for (const width of WIDTHS) {
    test(`screenshots ${theme} ${width}px`, async ({ page, request }) => {
      await request.post("/__mock/reset");
      await page.setViewportSize({ width, height: width < 700 ? 780 : 900 });
      await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });

      await page.goto("/");
      await expect(page.getByLabel("API key")).toBeVisible();
      await page.screenshot({ path: `screenshots/${theme}-${width}-signin.png`, fullPage: true });

      await signIn(page);
      for (const p of PAGES) {
        await page.goto(p.path);
        await expect(page.locator(p.ready).first()).toBeVisible();
        await page.waitForTimeout(400);
        await page.screenshot({ path: `screenshots/${theme}-${width}-${p.name}.png`, fullPage: true });
      }

      // The Add a Mac dialog: name step, then the join command.
      await page.goto("/hosts");
      await page.getByRole("button", { name: "Add a Mac" }).first().click();
      await expect(page.getByRole("dialog")).toBeVisible();
      await page.waitForTimeout(400);
      await page.screenshot({ path: `screenshots/${theme}-${width}-add-mac.png` });
      await page.getByRole("button", { name: "Next: get the command" }).click();
      await expect(page.getByTestId("join-command")).toBeVisible();
      await page.waitForTimeout(400);
      await page.screenshot({ path: `screenshots/${theme}-${width}-add-mac-join.png` });

      // The page must never scroll sideways.
      for (const p of PAGES) {
        await page.goto(p.path);
        await expect(page.locator(p.ready).first()).toBeVisible();
        const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(overflow, `${p.name} overflows at ${width}px`).toBeLessThanOrEqual(0);
      }
    });
  }
}
