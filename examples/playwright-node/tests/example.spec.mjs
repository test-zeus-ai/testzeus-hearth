import { expect, test } from "@playwright/test";

test("a page loads in the farm's browser", async ({ page }) => {
  await page.goto("https://example.com");
  await expect(page).toHaveTitle(/Example Domain/);
});

test("contexts are yours: locale and timezone per context", async ({ browser }) => {
  const context = await browser.newContext({ locale: "fr-FR", timezoneId: "Europe/Paris" });
  const page = await context.newPage();
  await page.goto("about:blank");
  const tz = await page.evaluate(() => Intl.DateTimeFormat().resolvedOptions().timeZone);
  expect(tz).toBe("Europe/Paris");
  await context.close();
});
