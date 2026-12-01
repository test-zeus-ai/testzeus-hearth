import { expect, test } from "@playwright/test";
import { signIn } from "./helpers";

// Hosts against the mock gateway (mock/hosts.ts). POST /__mock/hosts/<name>/join stands in for
// running the join command on a real Mac.

test.beforeEach(async ({ request }) => {
  await request.post("/__mock/reset");
});

test("lists hosts with status, reachability and capacity", async ({ page }) => {
  await signIn(page, "/hosts");
  await expect(page.getByRole("link", { name: "Hosts" })).toHaveAttribute("aria-current", "page");
  const list = page.getByRole("list", { name: "Hosts" });
  const mac1 = list.getByRole("listitem").filter({ hasText: "mac-1" });
  await expect(mac1).toContainText("Online");
  await expect(mac1).toContainText("4 of 6");
  await expect(mac1).toContainText("1 busy");
  await expect(list.getByRole("listitem").filter({ hasText: "mac-2" })).toContainText("Farm can't reach it");
  const studio = list.getByRole("listitem").filter({ hasText: "studio-ci" });
  await expect(studio).toContainText("From Helm values");
});

test("adds a Mac: name, join command, joined, then choose devices", async ({ page, request }) => {
  await signIn(page, "/hosts");
  await page.getByRole("button", { name: "Add a Mac" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Add a Mac" });
  const name = dialog.getByLabel("Name");
  await expect(name).toHaveValue("mac-3");
  await expect(name).toBeFocused();

  await name.fill("Mac 3");
  await dialog.getByRole("button", { name: "Next: get the command" }).click();
  await expect(dialog.getByText("Use lowercase letters, digits and dashes")).toBeVisible();
  await name.fill("mac-mini-3");
  await dialog.getByRole("button", { name: "Next: get the command" }).click();

  const connect = page.getByRole("dialog", { name: "Connect mac-mini-3" });
  const origin = new URL(page.url()).origin;
  await expect(connect.getByTestId("join-command")).toHaveText(
    new RegExp(`^curl -fsSL ${origin}/join\\.sh \\| sh -s -- ${origin} hj_[0-9a-f]+$`),
  );
  await expect(connect).toContainText("Valid for 1 hour, works once");
  await expect(connect.getByRole("status").filter({ hasText: "Waiting for mac-mini-3 to join" })).toBeVisible();

  // The join code never lands in browser storage.
  const code = (await connect.getByTestId("join-command").textContent())!.split(" ").pop()!;
  const stored = await page.evaluate(() => JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage }));
  expect(stored).not.toContain(code);

  await request.post("/__mock/hosts/mac-mini-3/join");
  const joined = page.getByRole("dialog", { name: "mac-mini-3 joined" });
  await expect(joined).toBeVisible({ timeout: 10_000 });
  await joined.getByRole("button", { name: "Choose devices" }).click();

  await expect(page).toHaveURL(/\/hosts\/mac-mini-3$/);
  await expect(page.getByRole("heading", { name: "mac-mini-3", level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "+ Add iOS simulators" }).click();
  const rows = page.getByRole("list", { name: "Devices to run" }).getByRole("listitem");
  await expect(rows).toHaveCount(1);
  await expect(rows.first().getByLabel("Simulator")).toHaveValue("iPhone 17");
  await expect(rows.first().getByLabel("Runtime")).toHaveValue("iOS 27.2");

  // Over capacity: Save is disabled with the reason.
  const more = rows.first().getByRole("button", { name: /^One more/ });
  for (let i = 0; i < 6; i += 1) await more.click();
  await expect(page.getByText("7 of 6")).toBeVisible();
  await expect(page.getByText("It has room for 6.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Save devices" })).toBeDisabled();

  await rows.first().getByRole("button", { name: /^One fewer/ }).click();
  await rows.first().getByRole("button", { name: /^One fewer/ }).click();
  await expect(page.getByText("5 of 6")).toBeVisible();
  await page.getByRole("button", { name: "Save devices" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Saved." })).toBeVisible();
  await expect(page.locator(".devices tbody tr")).toHaveCount(5);
  await expect(page.locator(".plan-row__pool")).toHaveText("iphone-17-ios-27-2");
});

test("shows the farm's reason inline when it refuses a plan", async ({ page }) => {
  await signIn(page, "/hosts/mac-2");
  await expect(page.getByRole("alert").filter({ hasText: "can't reach this Mac" })).toContainText("--advertise");
  await page.route("**/api/hosts/mac-2/plan", (route) =>
    route.fulfill({
      status: 400,
      contentType: "application/json",
      body: JSON.stringify({ error: { code: "runtime_missing", message: "iOS 27.2 is not installed on mac-2." } }),
    }),
  );
  await page.getByRole("button", { name: "+ Add iOS simulators" }).click();
  await page.getByRole("button", { name: "Save devices" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "iOS 27.2 is not installed on mac-2." })).toBeVisible();
  await expect(page.getByRole("button", { name: "Undo changes" })).toBeVisible();
});

test("drains, resumes and removes a host with a typed confirmation", async ({ page }) => {
  await signIn(page, "/hosts/mac-1");
  await page.getByRole("button", { name: "Drain" }).click();
  await expect(page.locator(".detail__head .state")).toHaveText("Draining");
  await page.getByRole("button", { name: "Resume" }).click();
  await expect(page.locator(".detail__head .state")).toHaveText("Online");

  await page.getByRole("button", { name: "Remove host" }).click();
  const dialog = page.getByRole("dialog", { name: "Remove mac-1?" });
  await expect(dialog).toContainText("1 running test will be stopped");
  const confirm = dialog.getByRole("button", { name: "Remove mac-1" });
  await expect(confirm).toBeDisabled();
  await dialog.getByLabel("Type mac-1 to confirm").fill("mac-1");
  await confirm.click();
  await expect(page).toHaveURL(/\/hosts$/);
  await expect(page.getByRole("list", { name: "Hosts" }).getByRole("listitem").filter({ hasText: "mac-1" })).toHaveCount(0);
});

test("Escape closes a dialog and gives focus back", async ({ page }) => {
  await signIn(page, "/hosts/mac-2");
  const reconnect = page.getByRole("button", { name: "Reconnect" });
  await reconnect.click();
  await expect(page.getByRole("dialog", { name: "Reconnect mac-2" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(reconnect).toBeFocused();
});

test("config hosts are read-only", async ({ page }) => {
  await signIn(page, "/hosts/studio-ci");
  await expect(page.getByText("comes from the Helm values")).toBeVisible();
  await expect(page.getByRole("button", { name: "Drain" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Remove host" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Save devices" })).toHaveCount(0);
});

test("empty state explains why Macs", async ({ page, request }) => {
  await request.delete("/__mock/hosts");
  await signIn(page, "/hosts");
  await expect(page.getByRole("heading", { name: "No Macs yet" })).toBeVisible();
  await expect(page.getByText("iOS simulators only run on macOS")).toBeVisible();
});

test("pools page flags a device pool short of devices and links to Add a Mac", async ({ page }) => {
  await signIn(page, "/pools");
  const card = page.getByRole("listitem").filter({ hasText: "iphone-17-ios-27-2" });
  await expect(card.getByRole("status")).toContainText("Short of devices — tests are waiting 1m 35s");
  await card.getByRole("link", { name: "Add a Mac" }).click();
  await expect(page.getByRole("dialog", { name: "Add a Mac" })).toBeVisible();
});
