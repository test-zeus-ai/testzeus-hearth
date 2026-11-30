import re

from playwright.sync_api import Browser, Page, expect


def test_page_loads(page: Page) -> None:
    page.goto("https://example.com")
    expect(page).to_have_title(re.compile("Example Domain"))


def test_context_options(browser: Browser) -> None:
    context = browser.new_context(locale="de-DE", timezone_id="Europe/Berlin")
    page = context.new_page()
    page.goto("about:blank")
    assert page.evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone") == "Europe/Berlin"
    context.close()
