"""Points pytest-playwright at a Hearth farm.

pytest-playwright launches a local browser in its `browser` fixture. Overriding that one fixture
with `connect` makes every test (and the `context` and `page` fixtures built on it) use the farm.
`--browser chromium|firefox|webkit` picks the engine, as usual.
"""

import os
from collections.abc import Iterator

import pytest
from playwright.sync_api import Browser, Playwright


def _farm_ws() -> str:
    url = os.environ.get("HEARTH_URL", "http://localhost:8080").rstrip("/")
    return "ws" + url[len("http") :] if url.startswith("http") else url


@pytest.fixture(scope="session")
def browser(playwright: Playwright, browser_name: str) -> Iterator[Browser]:
    key = os.environ.get("HEARTH_KEY")
    if not key:
        pytest.exit("set HEARTH_KEY to a team's API key (`hearth key`)", returncode=2)
    # One farm session (one browser pod) for the whole run; each test gets a fresh context.
    browser = getattr(playwright, browser_name).connect(
        f"{_farm_ws()}/playwright/{browser_name}",
        headers={"Authorization": f"Bearer {key}"},
        timeout=180_000,
    )
    yield browser
    browser.close()
