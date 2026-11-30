"""Appium on a Hearth farm, Android and iOS.

Upload your app first (`POST /api/apps` or the web UI's Apps page) and pass its reference:

    HEARTH_ANDROID_APP=hearth:app:<sha256>   # an .apk
    HEARTH_IOS_APP=hearth:app:<sha256>       # a simulator .app packed as .zip

A platform without an app reference is skipped. HEARTH_ANDROID_POOL / HEARTH_IOS_POOL pick a
device pool by name; otherwise the farm picks one by platform.
"""

import os
from collections.abc import Iterator

import pytest
from appium import webdriver
from appium.options.common import AppiumOptions
from appium.webdriver.client_config import AppiumClientConfig
from appium.webdriver.webdriver import WebDriver

HUB = os.environ.get("HEARTH_URL", "http://localhost:8080").rstrip("/") + "/wd/hub"

PLATFORMS = {
    "android": {"platformName": "Android", "appium:automationName": "UiAutomator2"},
    "ios": {"platformName": "iOS", "appium:automationName": "XCUITest"},
}


@pytest.fixture(params=sorted(PLATFORMS))
def driver(request: pytest.FixtureRequest) -> Iterator[WebDriver]:
    platform = request.param
    app = os.environ.get(f"HEARTH_{platform.upper()}_APP")
    if not app:
        pytest.skip(f"set HEARTH_{platform.upper()}_APP to a hearth:app:<sha256> reference")
    key = os.environ.get("HEARTH_KEY")
    if not key:
        pytest.exit("set HEARTH_KEY to a team's API key (`hearth key`)", returncode=2)

    options = AppiumOptions()
    for name, value in PLATFORMS[platform].items():
        options.set_capability(name, value)
    # Uploaded apps only: the device never fetches a URL a client chose.
    options.set_capability("appium:app", app)
    pool = os.environ.get(f"HEARTH_{platform.upper()}_POOL")
    if pool:
        options.set_capability("hearth:options", {"pool": pool})

    # The farm reads the key as the basic-auth password; the user name is ignored.
    config = AppiumClientConfig(
        remote_server_addr=HUB, username="hearth", password=key, timeout=600
    )
    drv = webdriver.Remote(HUB, options=options, client_config=config)
    yield drv
    drv.quit()


def test_app_starts(driver: WebDriver) -> None:
    size = driver.get_window_size()
    assert size["width"] > 0 and size["height"] > 0
    assert driver.page_source  # the app's UI tree is readable
