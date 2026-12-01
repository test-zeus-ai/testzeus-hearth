package com.testzeus.hearth.examples;

import static com.microsoft.playwright.assertions.PlaywrightAssertions.assertThat;

import com.microsoft.playwright.Browser;
import com.microsoft.playwright.BrowserContext;
import com.microsoft.playwright.BrowserType;
import com.microsoft.playwright.Page;
import com.microsoft.playwright.Playwright;
import java.util.Map;
import java.util.Objects;
import java.util.regex.Pattern;
import org.junit.jupiter.api.AfterAll;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;

/** Runs on a Hearth farm: one farm session for the class, a fresh context per test. */
class FarmTest {
  private static Playwright playwright;
  private static Browser browser;
  private BrowserContext context;
  private Page page;

  @BeforeAll
  static void connect() {
    String url = System.getenv().getOrDefault("HEARTH_URL", "http://localhost:8080");
    String key =
        Objects.requireNonNull(
            System.getenv("HEARTH_KEY"), "set HEARTH_KEY to a team's API key (`hearth key`)");
    String engine = System.getenv().getOrDefault("HEARTH_ENGINE", "chromium");
    String ws = url.replaceFirst("/$", "").replaceFirst("^http", "ws");

    playwright = Playwright.create();
    BrowserType type =
        switch (engine) {
          case "firefox" -> playwright.firefox();
          case "webkit" -> playwright.webkit();
          default -> playwright.chromium();
        };
    browser =
        type.connect(
            ws + "/playwright/" + type.name(),
            new BrowserType.ConnectOptions()
                .setHeaders(Map.of("Authorization", "Bearer " + key))
                .setTimeout(180_000));
  }

  @AfterAll
  static void disconnect() {
    if (browser != null) browser.close();
    if (playwright != null) playwright.close();
  }

  @BeforeEach
  void newContext() {
    context = browser.newContext(new Browser.NewContextOptions().setLocale("en-GB"));
    page = context.newPage();
  }

  @AfterEach
  void closeContext() {
    context.close();
  }

  @Test
  void pageLoads() {
    page.navigate("https://example.com");
    assertThat(page).hasTitle(Pattern.compile("Example Domain"));
  }
}
