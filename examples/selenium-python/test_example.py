"""Selenium on a Hearth farm: one session per test, in Chrome and Firefox."""

import os
from collections.abc import Iterator

import pytest
from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.remote.client_config import ClientConfig
from selenium.webdriver.remote.webdriver import WebDriver

HUB = os.environ.get("HEARTH_URL", "http://localhost:8080").rstrip("/") + "/wd/hub"


def _options(browser: str) -> ArgOptions:
    options = webdriver.ChromeOptions() if browser == "chrome" else webdriver.FirefoxOptions()
    # name: shown in the farm's UI and found with GET /api/sessions?name=.
    # Add "pool": "selenium-chrome" to pick a pool by name instead of letting the farm choose.
    options.set_capability("hearth:options", {"name": f"example suite, {browser}"})
    return options


@pytest.fixture(params=["chrome", "firefox"])
def driver(request: pytest.FixtureRequest) -> Iterator[WebDriver]:
    key = os.environ.get("HEARTH_KEY")
    if not key:
        pytest.exit("set HEARTH_KEY to a team's API key (`hearth key`)", returncode=2)
    # The farm reads the key as the basic-auth password; the user name is ignored.
    config = ClientConfig(remote_server_addr=HUB, username="hearth", password=key, timeout=180)
    drv = webdriver.Remote(
        command_executor=HUB, options=_options(request.param), client_config=config
    )
    yield drv
    drv.quit()


def test_search_box(driver: WebDriver) -> None:
    driver.get("data:text/html,<title>hearth</title><input id='q'>")
    assert driver.title == "hearth"
    box = driver.find_element(By.ID, "q")
    box.send_keys("ember")
    assert box.get_attribute("value") == "ember"
