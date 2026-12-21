"""Exercise admin user, team and configuration workflows against a disposable database.

Use the same variables as admin_browser.py. Run via tests/run.sh with a new
database. Requests go to the built application and the actual Rust API.
Set ADMIN_BASELINE=1 only to replay the same actions against the pre-NSH UI.
"""
import os

from playwright.sync_api import expect

from admin_browser import ADMIN, capture, run_browser
from common import ROOT, db, http, user

BASELINE = os.environ.get("ADMIN_BASELINE") == "1"


def navigate(page, label, path):
    destination = ADMIN + "/" + path
    link = page.get_by_role("link", name=label, exact=True)
    expect(link).to_have_js_property("href", destination)
    link.click()
    page.wait_for_url(destination)


def dashboard(page):
    with page.expect_response(operation("Metrics")) as event:
        navigate(page, "Dashboard", "dashboard")
    metrics = result(event)["infra"]
    assert metrics["usersCount"] == 2 and metrics["teamsCount"] == 1, metrics
    for label in ("Total Users", "Total Workspaces", "Total Requests", "Total Collections"):
        expect(page.get_by_text(label, exact=True)).to_be_visible()
    expect(page.get_by_text("2", exact=True)).to_be_visible()
    expect(page.get_by_text("1", exact=True)).to_be_visible()
    expect(page.get_by_text("0", exact=True)).to_have_count(2)
    if not BASELINE:
        nav = page.locator('[data-nsh="navigation"]')
        cards = page.locator('[data-nsh="dashboard"]')
        for surface in (nav, cards):
            expect(surface).to_have_attribute("aria-busy", "false")
            expect(surface.locator(".nsh-root")).to_be_visible()
        brand = nav.get_by_role("link").first.locator("img")
        expect(brand).to_be_visible()
        expect(brand).to_have_js_property("naturalWidth", 824)
        resources = page.evaluate("""() => {
            const {base, app} = JSON.parse(document.querySelector('#hopp-nsh').textContent)
            const wasm = new URL(app.wasm, new URL(base, document.baseURI)).href
            return performance.getEntriesByName(wasm).map(entry => entry.decodedBodySize)
        }""")
        assert len(resources) == 1 and resources[0] > 0, resources
        expect(nav.get_by_role("link", name="Users", exact=True)).to_be_visible()
        expect(cards.get_by_text("Total Users", exact=True)).to_be_visible()
        print("PASS two visible NSH regions, one shared WASM download", resources[0], "bytes")
    capture(page, "dashboard-counts")
    print("PASS dashboard navigation and metrics after workspace creation")


def keyboard_and_history(page):
    toggle = page.locator("header button:visible").first
    label = page.get_by_text("Users", exact=True)
    expect(label).to_be_visible()
    toggle.click()
    expect(label).not_to_be_visible()
    toggle.click()
    expect(label).to_be_visible()
    page.get_by_role("link", name="Users", exact=True).press("Enter")
    page.wait_for_url(ADMIN + "/users")
    expect(page.get_by_text("Invite User", exact=True)).to_be_visible()
    page.go_back()
    page.wait_for_url(ADMIN + "/dashboard")
    expect(page.get_by_text("Total Users", exact=True)).to_be_visible()
    page.go_forward()
    page.wait_for_url(ADMIN + "/users")
    print("PASS collapse and restore, keyboard link, browser back and forward")


def mobile(page):
    page.set_viewport_size({"width": 390, "height": 844})
    page.locator("header button:visible").first.click()
    dashboard_link = page.get_by_role("link", name="Dashboard", exact=True)
    expect(dashboard_link).to_be_in_viewport(ratio=1)
    capture(page, "mobile-menu")
    navigate(page, "Dashboard", "dashboard")
    expect(page.get_by_text("Total Users", exact=True)).to_be_visible()
    # Older builds need a tap outside the drawer after navigation. The NSH
    # drawer dismisses on route selection and makes the hidden links inert.
    if BASELINE:
        page.mouse.click(370, 160)
    expect(dashboard_link).not_to_be_in_viewport()
    expect(page.get_by_text("2", exact=True)).to_be_visible()
    expect(page.get_by_text("0", exact=True)).to_have_count(3)
    expect(page.get_by_text("Total Collections", exact=True)).to_be_visible()
    capture(page, "mobile-dashboard")
    print("PASS mobile navigation open, route change and dismissal")


def operation(name, **variables):
    def matches(response):
        if response.url != ROOT + "/graphql" or response.request.method != "POST":
            return False
        payload = response.request.post_data_json
        return payload.get("operationName") == name and all(
            payload["variables"].get(k) == v for k, v in variables.items()
        )

    return matches


def result(event):
    response = event.value
    assert response.status == 200, response.status
    payload = response.json()
    assert not payload.get("errors"), payload["errors"]
    return payload["data"]


def confirm(page, label, name):
    page.get_by_text(label, exact=True).click()
    with page.expect_response(operation(name)) as event:
        page.get_by_text("Yes", exact=True).click()
    return result(event)


def users(page, actor, target):
    address = f"{target}@example.org"
    expect(page.get_by_text(address, exact=True)).to_be_visible()
    search = page.get_by_placeholder("Search by name or email..", exact=True)
    with page.expect_response(operation("UsersListV2", searchString=address)) as event:
        search.fill(address)
    assert [u["uid"] for u in result(event)["infra"]["allUsersV2"]] == [target]
    expect(page.get_by_text(f"{actor}@example.org", exact=True)).not_to_be_visible()
    page.get_by_text(address, exact=True).click()
    page.wait_for_url(ADMIN + "/users/" + target)
    page.get_by_text("Edit", exact=True).click()
    page.get_by_placeholder("Name", exact=True).fill("Browser teammate")
    with page.expect_response(operation("UpdateUserDisplayNameByAdmin", userUID=target)) as event:
        page.get_by_text("Rename", exact=True).click()
    result(event)
    expect(page.get_by_role("heading", name="Browser teammate", exact=True)).to_be_visible()
    assert db(f"""SELECT "displayName" FROM "User" WHERE uid='{target}'""") == "Browser teammate"
    print("PASS user email search and rename")
    confirm(page, "Make Admin", "MakeUsersAdmin")
    expect(page.get_by_text("Remove Admin Privilege", exact=True)).to_be_visible()
    assert db(f"""SELECT "isAdmin" FROM "User" WHERE uid='{target}'""") == "t"
    capture(page, "user-promoted")
    page.reload()
    confirm(page, "Remove Admin Privilege", "DemoteUsersByAdmin")
    expect(page.get_by_text("Make Admin", exact=True)).to_be_visible()
    assert db(f"""SELECT "isAdmin" FROM "User" WHERE uid='{target}'""") == "f"
    assert db(f"""SELECT "isAdmin" FROM "User" WHERE uid='{actor}'""") == "t"
    print("PASS persistent user promotion and demotion")


def team_search_delete(page, actor):
    tid = db(f"""SELECT "teamID" FROM "TeamMember" WHERE "userUid"='{actor}'""")
    assert tid
    name = db(f"""SELECT name FROM "Team" WHERE id='{tid}'""")
    navigate(page, "Workspace", "teams")
    expect(page.get_by_text(name, exact=True)).to_be_visible()
    search = page.get_by_placeholder("Search by workspace name or ID..", exact=True)
    with page.expect_response(operation("TeamListV2", searchString="No such workspace")) as event:
        search.fill("No such workspace")
    assert result(event)["infra"]["allTeamsV2"] == []
    expect(page.get_by_text("No workspaces found matching your search", exact=True)).to_be_visible()
    with page.expect_response(operation("TeamListV2", searchString=tid)) as event:
        search.fill(tid)
    assert [t["id"] for t in result(event)["infra"]["allTeamsV2"]] == [tid]
    page.get_by_text(name, exact=True).click()
    page.wait_for_url(ADMIN + "/teams/" + tid)
    confirm(page, "Delete Workspace", "RemoveTeam")
    page.wait_for_url(ADMIN + "/teams")
    expect(page.get_by_text("No workspaces found..", exact=True)).to_be_visible()
    assert db(f"""SELECT count(*) FROM "Team" WHERE id='{tid}'""") == "0"
    assert db(f"""SELECT count(*) FROM "TeamMember" WHERE "teamID"='{tid}'""") == "0"
    print("PASS workspace empty search, ID search, delete and membership cleanup")
    capture(page, "deleted")


def invitations(page, smtp, actor):
    address = "browser-invitee@example.org"
    navigate(page, "Users", "users")
    page.get_by_text("Invite User", exact=True).click()
    page.locator("input.floating-input:visible").fill(address)
    with page.expect_response(operation("InviteNewUser", inviteeEmail=address)) as event:
        page.get_by_text("Add User", exact=True).click()
    assert result(event)["inviteNewUser"]["inviteeEmail"] == address
    expect(page.get_by_text("New User Added", exact=True)).to_be_visible()
    assert str(smtp.messages.get(timeout=5)["To"]) == address
    query = f"""SELECT "adminUid" FROM "InvitedUsers" WHERE "inviteeEmail"='{address}'"""
    assert db(query) == actor
    page.goto(ADMIN + "/users/invited")
    expect(page.get_by_text(address, exact=True)).to_be_visible()
    confirm(page, "Revoke Invitation", "RevokeUserInvitationsByAdmin")
    expect(page.get_by_text("No pending invites found", exact=True)).to_be_visible()
    assert not db(query)
    print("PASS user invitation via local SMTP, pending list and revocation")


def tokens(page, target):
    label = "Browser administration"
    navigate(page, "Settings", "settings")
    tab = page.get_by_text("Infra Tokens", exact=True).filter(visible=True).first
    tab.click()
    page.get_by_text("Generate new token", exact=True).click()
    page.get_by_placeholder("Enter a label to identify this token", exact=True).fill(label)
    with page.expect_response(operation("CreateInfraToken", label=label, expiryInDays=30)) as event:
        page.get_by_text("Generate Token", exact=True).click()
    created = result(event)["createInfraToken"]
    assert created["info"]["label"] == label and created["info"]["expiresOn"]
    key = created["token"]
    expect(page.get_by_text("Make sure to copy your infra token now.")).to_be_visible()
    assert key and key in page.locator("body").inner_text()
    page.get_by_text("Close", exact=True).click()
    page.reload()
    tab.click()
    expect(page.get_by_text(label, exact=True)).to_be_visible()
    assert key not in page.locator("body").inner_text()
    path = "/v1/infra/users/" + target
    assert http("GET", path, key)["displayName"] == "Browser teammate"
    confirm(page, "Delete", "RevokeInfraToken")
    expect(page.get_by_text("Infra tokens are empty", exact=True)).to_be_visible()
    assert http("GET", path, key, status=401)["message"] == "infra_token/invalid_token"
    print("PASS token generation, one-time display, REST use and access denial after revocation")


def settings(page):
    page.reload()
    page.get_by_text("Proxy", exact=True).click()
    field = page.get_by_placeholder("Enter the Proxy URL", exact=True)
    save = page.get_by_text("Save Changes", exact=True)
    value = "https://test-proxy.example.org"
    query = """SELECT value FROM "InfraConfig" WHERE name='PROXY_APP_URL'"""
    initial = db(query)
    expect(field).to_have_value(initial)
    field.fill("bogus://test")
    expect(page.get_by_text("Proxy URL must start with http(s):// and contain no spaces")).to_be_visible()
    save.click()
    expect(page.get_by_text("Some fields have invalid values.", exact=False)).to_be_visible()
    assert db(query) == initial
    field.fill(value)
    confirm(page, "Save Changes", "UpdateInfraConfigs")
    expect(page.get_by_text("Server is restarting", exact=True)).to_be_visible()
    assert db(query) == value
    page.reload()
    page.get_by_text("Proxy", exact=True).click()
    expect(field).to_have_value(value)
    print("PASS proxy URL validation, save, database contents and reload")
    capture(page, "settings")


def exercise(page, actor, smtp):
    target, _ = user()
    # The local login fixture does not configure complete third-party providers.
    # Leave only email enabled so the settings form can be saved.
    db("""UPDATE "InfraConfig" SET value='EMAIL', "isEncrypted"=false
          WHERE name='VITE_ALLOWED_AUTH_PROVIDERS'""")
    dashboard(page)
    keyboard_and_history(page)
    users(page, actor, target)
    invitations(page, smtp, actor)
    team_search_delete(page, actor)
    tokens(page, target)
    settings(page)
    mobile(page)


if __name__ == "__main__":
    run_browser(exercise)
