// Selenium on a Hearth farm. `node example.mjs [chrome|firefox]`.
import { Builder, By } from "selenium-webdriver";

const browser = process.argv[2] ?? "chrome";
const url = (process.env.HEARTH_URL ?? "http://localhost:8080").replace(/\/$/, "");
const key = process.env.HEARTH_KEY;
if (!key) throw new Error("set HEARTH_KEY to a team's API key (`hearth key`)");

// The farm reads the key as the basic-auth password; the user name is ignored.
const hub = `${url.replace("://", `://hearth:${encodeURIComponent(key)}@`)}/wd/hub`;

const driver = await new Builder().usingServer(hub).forBrowser(browser).build();
try {
  await driver.get("data:text/html,<title>hearth</title><input id='q'>");
  const box = await driver.findElement(By.id("q"));
  await box.sendKeys("ember");
  console.log(`${browser}: ${await driver.getTitle()} / ${await box.getAttribute("value")}`);
} finally {
  await driver.quit();
}
