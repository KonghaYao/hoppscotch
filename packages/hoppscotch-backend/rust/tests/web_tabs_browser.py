"""Exercise retained NSH players across tabs and routes. Run as web_requests_browser.py."""

from playwright.sync_api import expect

from web_requests_browser import action, click, edit, navigate, ready, run_browser


def player(page, region, original=None):
    ready(page, region)
    # Include hidden surfaces. An inactive editor must release its region.
    root = page.locator(f'[data-nsh="{region}"] .nsh-root.nsh-embedded')
    expect(root).to_have_count(1)
    if original is None:
        return root.element_handle()
    assert root.evaluate("(element, original) => element === original", original), region


def tabs(page, fixture):
    rest = player(page, "rest")
    target = fixture + "/inspect?tab="
    edit(page, 0, target + "first")
    page.locator(".create-new-tab:visible").first.click()
    requests = page.locator('.tab[id^="removable-tab-"]')
    expect(requests).to_have_count(2)
    edit(page, 0, target + "second")

    for index, label in [(1, "second"), (0, "first")] * 2:
        requests.nth(index).click()
        player(page, "rest", rest)
        with page.expect_response(target + label) as response:
            action(page, "send").click()
        assert response.value.json()["query"] == {"tab": [label]}
        expect(page.get_by_role("button", name="Send", exact=True)).to_be_visible()
    print("PASS one REST player sends requests for the active tab after repeated switches")

    navigate(page, "/graphql", "GraphQL")
    connection = player(page, "graphql")
    query = player(page, "query")
    edit(page, 0, "query CurrentTab { __typename }")
    run = page.get_by_role("button", name="CurrentTab", exact=True)
    expect(run).to_be_visible()
    for _ in range(3):
        click(page, "Variables")
        expect(page.locator('[data-nsh="query"]')).to_have_count(0)
        click(page, "Query")
        player(page, "query", query)
        expect(run).to_be_visible()
    print("PASS GraphQL query player and operation restored after switching to Variables")

    for _ in range(2):
        navigate(page, "/", "REST")
        player(page, "rest", rest)
        navigate(page, "/graphql", "GraphQL")
        player(page, "graphql", connection)
        player(page, "query", query)
        expect(run).to_be_visible()
    print("PASS REST, GraphQL and query players reused across route changes")


if __name__ == "__main__":
    run_browser(tabs)
