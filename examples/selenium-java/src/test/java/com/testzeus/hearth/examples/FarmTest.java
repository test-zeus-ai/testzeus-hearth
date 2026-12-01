package com.testzeus.hearth.examples;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.net.MalformedURLException;
import java.net.URI;
import java.time.Duration;
import java.util.Objects;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;
import org.openqa.selenium.By;
import org.openqa.selenium.Capabilities;
import org.openqa.selenium.UsernameAndPassword;
import org.openqa.selenium.WebDriver;
import org.openqa.selenium.WebElement;
import org.openqa.selenium.chrome.ChromeOptions;
import org.openqa.selenium.firefox.FirefoxOptions;
import org.openqa.selenium.remote.RemoteWebDriver;
import org.openqa.selenium.remote.http.ClientConfig;

/** Selenium on a Hearth farm: one session per test, in Chrome and Firefox. */
class FarmTest {

  private static WebDriver connect(String browser) throws MalformedURLException {
    String url = System.getenv().getOrDefault("HEARTH_URL", "http://localhost:8080");
    String key =
        Objects.requireNonNull(
            System.getenv("HEARTH_KEY"), "set HEARTH_KEY to a team's API key (`hearth key`)");
    Capabilities options = browser.equals("firefox") ? new FirefoxOptions() : new ChromeOptions();
    // The farm reads the key as the basic-auth password; the user name is ignored.
    ClientConfig config =
        ClientConfig.defaultConfig()
            .baseUrl(URI.create(url.replaceFirst("/$", "") + "/wd/hub").toURL())
            .authenticateAs(new UsernameAndPassword("hearth", key))
            .readTimeout(Duration.ofMinutes(3));
    return RemoteWebDriver.builder().oneOf(options).config(config).build();
  }

  @ParameterizedTest
  @ValueSource(strings = {"chrome", "firefox"})
  void typesIntoAnInput(String browser) throws MalformedURLException {
    WebDriver driver = connect(browser);
    try {
      driver.get("data:text/html,<title>hearth</title><input id='q'>");
      assertEquals("hearth", driver.getTitle());
      WebElement box = driver.findElement(By.id("q"));
      box.sendKeys("ember");
      assertEquals("ember", box.getDomProperty("value"));
    } finally {
      driver.quit();
    }
  }
}
