"""Exercise navigation against either web build. Run as web_requests_browser.py."""

from playwright.sync_api import expect

from web_browser import BASE, capture
from web_requests_browser import ORIGINAL, ready, run_browser


def resize(page, nav, width):
    page.set_viewport_size({"width": width, "height": 844})
    expect(nav).to_have_count(1)
    expect(nav.get_by_role("link")).to_have_count(4)
    # Wait for the player to move to its new outlet and measure the new size.
    page.wait_for_function(
        """({selector, desktop}) => {
            const links = [...document.querySelectorAll(selector + " a")].filter(el => el.offsetWidth)
            const [top, bottom] = [links[0], links[3]].map(el => el?.getBoundingClientRect())
            if (!top?.height || !bottom?.width) return false
            return desktop
                ? top.x === bottom.x && top.y < bottom.y && bottom.y < innerHeight / 2
                : top.y === bottom.y && top.x < bottom.x && bottom.y > innerHeight - 100
        }""",
        arg={"selector": "aside nav" if ORIGINAL else '[data-nsh="navigation"]',
             "desktop": width >= 768},
    )
    expect(nav.get_by_role("link", name="Settings", exact=True)).to_be_in_viewport()


def navigation(page, _fixture):
    ready(page, "navigation")
    nav = page.locator("nav:visible" if ORIGINAL else '[data-nsh="navigation"]')

    def link(label):
        return nav.get_by_role("link", name=label, exact=True)

    link("Settings").press("Enter")
    page.get_by_text("Expand navigation", exact=True).click()
    expect(nav).to_contain_text("GraphQL")

    # The original shows two navs at exactly 768px. Exercise that boundary
    # explicitly on the new build, and compare both sides on both builds.
    for width in (1440, 769, 768, 767, 390, 768, 1440):
        if width != 768 or not ORIGINAL:
            resize(page, nav, width)
    print("PASS expanded sidebar, bottom navigation and desktop restoration")

    background = page.locator("section").filter(has=page.get_by_text("Background", exact=True))
    for index, level in [(2, 24), (1, 255), (3, 15)]:
        background.locator("button").nth(index).click()
        surface = nav if ORIGINAL else link("REST")
        expect(surface).to_have_css("background-color", f"rgb({level}, {level}, {level})")
    print("PASS navigation follows dark, light and black themes")

    link("Realtime").click()
    page.wait_for_url(BASE + "/realtime/websocket")
    ready(page, "realtime")
    for width in (375, 320, 1024):
        resize(page, nav, width)
        page.locator('[aria-label="MQTT"]:visible').first.click()
        page.wait_for_url(BASE + "/realtime/mqtt")
        expect(page.locator("#mqtt-url")).to_be_visible()
        page.go_back()
        page.wait_for_url(BASE + "/realtime/websocket")
        expect(page.locator("#connect")).to_be_visible()
        if not ORIGINAL:
            expect(link("Realtime")).to_have_attribute("aria-current", "page")
    print("PASS narrow protocol navigation and browser history restore WebSocket")

    link("Settings").click()
    page.get_by_text("English", exact=True).first.click()
    page.get_by_text("简体中文", exact=True).first.click()
    expect(link("设置")).to_be_visible()
    link("实时").press("Enter")
    page.wait_for_url(BASE + "/realtime/websocket")
    expect(page.locator("#connect")).to_be_visible()
    capture(page, "navigation")
    print("PASS localized Simplified Chinese links and keyboard navigation")


if __name__ == "__main__":
    run_browser(navigation)
