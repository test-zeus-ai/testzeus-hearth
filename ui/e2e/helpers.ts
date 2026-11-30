import { expect, type Page } from "@playwright/test";

/** The key the mock API accepts (see mock/fixtures.ts). */
export const KEY = process.env.HEARTH_MOCK_KEY ?? "hk_demo_0123456789abcdef";

export async function signIn(page: Page, path = "/"): Promise<void> {
  await page.goto(path);
  await page.getByLabel("API key").fill(KEY);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
}
