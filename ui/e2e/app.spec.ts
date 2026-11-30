import { expect, test, type WebSocketRoute } from "@playwright/test";
import { KEY, signIn } from "./helpers";

test.beforeEach(async ({ request }) => {
  await request.post("/__mock/reset");
});

test("rejects a wrong key, then signs in and out", async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("API key").fill("not-a-key");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("not accepted");

  await page.getByLabel("API key").fill(KEY);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Sessions", level: 1 })).toBeVisible();
  await expect(page.getByTitle("Signed in team")).toHaveText(/demo/);

  // The key must never be written to browser storage.
  const stored = await page.evaluate(() => JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage }));
  expect(stored).not.toContain(KEY);

  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByLabel("API key")).toBeVisible();
});

test("lists sessions and filters by state and engine", async ({ page }) => {
  await signIn(page);
  const rows = page.locator("tbody tr");
  await expect(rows).toHaveCount(15);

  await page.getByRole("radio", { name: /Failed/ }).check({ force: true });
  await expect(rows).toHaveCount(2);
  await expect(page).toHaveURL(/state=failed/);

  await page.getByRole("radio", { name: /^All/ }).check({ force: true });
  await page.getByLabel("Engine / platform").selectOption("firefox");
  await expect(rows).toHaveCount(3);
  await expect(page).toHaveURL(/engine=firefox/);

  // Filters live in the URL, so a reload keeps them.
  await page.reload();
  await expect(rows).toHaveCount(3);
});

test("opens a finished session with its recording and artifacts", async ({ page }) => {
  await signIn(page);
  await page.getByRole("link", { name: /session s_4Qw7eR62tY/ }).click();
  await expect(page.getByRole("heading", { name: "Chromium session" })).toBeVisible();
  await expect(page.locator("video")).toHaveAttribute("src", /\/api\/sessions\/s_4Qw7eR62tY\/artifacts\/video\.mp4$/);
  const trace = page.getByRole("link", { name: /trace\.zip/ });
  await expect(trace).toHaveAttribute("href", /\/api\/sessions\/s_4Qw7eR62tY\/artifacts\/trace\.zip$/);
  await expect(page.getByRole("button", { name: "Stop session" })).toHaveCount(0);
});

test("take control sends normalised mouse and key messages", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  let socket: WebSocketRoute | undefined;
  await page.routeWebSocket(/\/api\/sessions\/[^/]+\/control$/, (ws) => {
    socket = ws;
    ws.onMessage((m) => sent.push(JSON.parse(String(m)) as Record<string, unknown>));
    ws.send(JSON.stringify({ type: "hello", kind: "browser", width: 640, height: 400 }));
  });
  await signIn(page, "/sessions/s_7Kq2fA91bX");
  await expect(page.locator(".live__img")).toBeVisible();
  await page.getByRole("button", { name: "Take control" }).click();
  const surface = page.getByRole("application");
  await expect(surface).toBeVisible();
  expect(socket).toBeDefined();

  const box = (await surface.boundingBox())!;
  await page.mouse.move(box.x + box.width * 0.25, box.y + box.height * 0.5);
  await page.mouse.down();
  await page.mouse.up();
  await page.keyboard.press("a");

  await expect.poll(() => sent.filter((m) => m.type === "key").length).toBe(2);
  const down = sent.find((m) => m.type === "mouse" && m.action === "down")!;
  expect(down.button).toBe("left");
  expect(down.x as number).toBeCloseTo(0.25, 1);
  expect(down.y as number).toBeCloseTo(0.5, 1);
  expect(sent).toContainEqual({ type: "key", action: "down", key: "a" });
  expect(sent).toContainEqual({ type: "key", action: "up", key: "a" });

  // Escape gives control back without sending it to the remote browser.
  await page.keyboard.press("Escape");
  await expect(surface).toHaveCount(0);
  expect(sent.some((m) => m.key === "Escape")).toBe(false);
});

test("device take control maps a drag to a swipe and a click to a tap", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  await page.routeWebSocket(/\/control$/, (ws) => {
    ws.onMessage((m) => sent.push(JSON.parse(String(m)) as Record<string, unknown>));
    ws.send(JSON.stringify({ type: "hello", kind: "device", width: 300, height: 640 }));
  });
  await signIn(page, "/sessions/s_9Pd4nW55eQ");
  await page.getByRole("button", { name: "Take control" }).click();
  const surface = page.getByRole("application");
  const box = (await surface.boundingBox())!;
  const at = (fx: number, fy: number) => [box.x + box.width * fx, box.y + box.height * fy] as const;

  await page.mouse.move(...at(0.5, 0.8));
  await page.mouse.down();
  await page.mouse.move(...at(0.5, 0.5), { steps: 5 });
  await page.mouse.move(...at(0.5, 0.2), { steps: 5 });
  await page.mouse.up();
  await page.mouse.click(...at(0.3, 0.3));
  await page.getByRole("button", { name: "Home" }).click();

  await expect.poll(() => sent.length).toBe(3);
  const [swipe, tap, home] = sent;
  expect(swipe).toMatchObject({ type: "swipe" });
  expect(swipe!.y1 as number).toBeCloseTo(0.8, 1);
  expect(swipe!.y2 as number).toBeCloseTo(0.2, 1);
  expect(tap).toMatchObject({ type: "tap" });
  expect(tap!.x as number).toBeCloseTo(0.3, 1);
  expect(home).toEqual({ type: "button", name: "home" });
  expect(sent.some((m) => m.type === "mouse")).toBe(false);
});

test("stops a running session", async ({ page }) => {
  await signIn(page, "/sessions/s_5Gc0xT77pR");
  await page.getByRole("button", { name: "Stop session" }).click();
  await page.getByRole("button", { name: "Yes, stop" }).click();
  await expect(page.locator(".detail__head .state")).toHaveText(/Finishing|Done/);
});

test("uploads an app and shows its reference", async ({ page }) => {
  await signIn(page, "/apps");
  await page.locator('input[type="file"]').setInputFiles({
    name: "demo-1.0.apk",
    mimeType: "application/vnd.android.package-archive",
    buffer: Buffer.from("not really an apk, but bytes are bytes"),
  });
  await expect(page.getByRole("status").filter({ hasText: "Uploaded demo-1.0.apk" })).toBeVisible();
  const item = page.getByRole("listitem").filter({ hasText: "demo-1.0.apk" });
  await expect(item.locator("code")).toHaveText(/^hearth:app:[0-9a-f]{64}$/);

  await page.locator('input[type="file"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("x") });
  await expect(page.getByRole("alert")).toContainText(".apk");
});

test("connect snippets carry the key, masked until revealed", async ({ page }) => {
  await signIn(page, "/connect");
  const code = page.getByTestId("code-Playwright-JavaScript");
  await expect(code).toContainText('chromium.connect("ws://localhost');
  await expect(code).not.toContainText(KEY);
  await expect(code).toContainText(KEY.slice(-4));

  await page.getByRole("button", { name: "Reveal key" }).click();
  await expect(code).toContainText(`/playwright/chromium?token=${KEY}`);

  await page.getByRole("button", { name: "Python" }).first().click();
  await expect(page.getByTestId("code-Playwright-Python")).toContainText("p.chromium.connect(");

  await page.getByLabel("Pool").selectOption("pixel8-api35");
  await expect(page.getByTestId("code-Appium-JavaScript")).toContainText('key: "' + KEY + '"');
});
