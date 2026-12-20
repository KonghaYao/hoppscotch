"""Playwright regression for a built selfhost-web SPA and a disposable database.

Run via tests/run.sh with WEB_DIST pointing to the Vite output. Build the
SPA for http://localhost:3000 with the API, GraphQL and WebSocket URLs on
localhost:$PORT. A non-admin user is seeded with no settings or collections.
Only the test mailbox is local. No browser requests or responses are mocked.
"""
import http.server
import json
import os
import queue
import re
import socketserver
import threading
import urllib.parse
from functools import partial
from pathlib import Path
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from auth_e2e import LocalSMTP, multipart, test_settings
from common import db, user

BASE = os.environ["VITE_BASE_URL"].rstrip("/")
API = f"http://localhost:{os.environ['PORT']}"
SNAPS = os.environ.get("BROWSER_EVIDENCE")


def capture(page, name):
    if SNAPS:
        page.screenshot(path=str(Path(SNAPS) / f"web-{name}.png"))


def operation(name):
    return lambda r: (
        r.url == API + "/graphql" and r.request.method == "POST"
        and name in (r.request.post_data or "")
    )


def response_data(response):
    assert response.status == 200, response.status
    result = response.json()
    assert not result.get("errors"), result.get("errors")
    return result["data"]


def sign_in(page, smtp, uid):
    address = f"{uid}@example.org"
    page.goto(BASE + "/profile", wait_until="domcontentloaded")
    page.get_by_text("Login", exact=True).first.click()
    page.get_by_text("Continue with Email", exact=True).first.click()
    page.locator("input[type=email]").fill(address)
    page.get_by_text("Send a magic link", exact=True).click()
    page.get_by_text("We sent you a magic link!", exact=True).wait_for()
    message = smtp.messages.get(timeout=5)
    assert str(message["To"]) == address
    plain, _ = multipart(message)
    link = re.search(re.escape(BASE) + r"/enter\?token=[\w-]+", plain)[0]
    with (
        page.expect_response(operation("CreateUserSettings")) as settings,
        page.expect_response(API + "/v1/auth/verify") as auth,
    ):
        page.goto(link, wait_until="domcontentloaded")
    assert auth.value.status == 200
    properties = response_data(settings.value)["createUserSettings"]["properties"]
    assert isinstance(json.loads(properties), dict)
    assert db(f"""SELECT count(*) FROM "UserSettings" WHERE "userUid"='{uid}'""") == "1"
    cookies = {cookie["name"]: cookie for cookie in page.context.cookies(API)}
    assert cookies["access_token"]["httpOnly"] and cookies["refresh_token"]["httpOnly"]
    expect(page.get_by_text("Personal Workspace", exact=True).first).to_be_visible()
    print("PASS email link, HTTP-only cookies and first-login settings")
    capture(page, "login")


def create_collection(page, uid, title):
    page.get_by_text("Add new", exact=True).filter(visible=True).first.click()
    page.get_by_text("New Collection", exact=True).wait_for()
    field = page.locator('input[placeholder=" "]:visible').last
    field.fill(title)
    with page.expect_response(operation("CreateRESTRootUserCollection")) as created:
        field.press("Enter")
    item = response_data(created.value)["createRESTRootUserCollection"]
    assert item["type"] == "REST" and item["title"] == title
    expect(page.get_by_text(title, exact=True).first).to_be_visible()
    persisted = db(f"""SELECT id FROM "UserCollection" WHERE "userUid"='{uid}'
                        AND title='{title}' AND type='REST' AND "parentID" IS NULL""")
    assert persisted and persisted == item["id"]
    print("PASS personal REST collection creation and PostgreSQL ownership")
    capture(page, "created")


def fresh_page(browser, errors, cookies=None):
    ctx = browser.new_context(locale="en-US", viewport={"width": 1440, "height": 900})
    if cookies:
        ctx.add_cookies(cookies)
    ctx.route("**/*", lambda route: route.continue_() if route.request.url.startswith(
        (BASE + "/", API + "/")) else route.abort())
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    return page


def run_ui(smtp):
    uid, _ = user()
    db("""UPDATE "InfraConfig" SET
          value=CASE WHEN name='ONBOARDING_COMPLETED' THEN 'true' ELSE 'false' END,
          "isEncrypted"=false
          WHERE name IN ('ONBOARDING_COMPLETED','IS_FIRST_TIME_INFRA_SETUP','ALLOW_SECURE_COOKIES')""")
    title = "Web smoke " + uuid4().hex[:8]
    errors = []
    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            executable_path=os.environ.get("CHROMIUM"), args=["--disable-dev-shm-usage"]
        )
        print("Chromium", browser.version)
        page = fresh_page(browser, errors)
        try:
            sign_in(page, smtp, uid)
            create_collection(page, uid, title)
            # Transfer only cookies, never IndexedDB, service workers or local storage.
            cookies = page.context.cookies(API)
            page.context.close()
            page = fresh_page(browser, errors, cookies)
            with page.expect_response(operation("GetUserSettings")) as settings:
                page.goto(BASE + "/", wait_until="domcontentloaded")
            properties = response_data(settings.value)["me"]["settings"]["properties"]
            assert isinstance(json.loads(properties), dict)
            expect(page.get_by_text(title, exact=True).first).to_be_visible(timeout=15000)
            assert not errors, errors
            print("PASS new cookie-only browser context reads settings and collection")
            capture(page, "restored")
        except Exception:
            if not page.is_closed():
                capture(page, "failed")
            raise
        finally:
            browser.close()


class SpaHandler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if not Path(self.translate_path(self.path)).is_file():
            self.path = "/index.html"
        super().do_GET()

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    url = urllib.parse.urlparse(BASE)
    dist = Path(os.environ["WEB_DIST"]).resolve(strict=True)
    assert (dist / "index.html").is_file() and url.hostname == "localhost"
    handler = partial(SpaHandler, directory=str(dist))
    with (
        http.server.ThreadingHTTPServer((url.hostname, url.port), handler) as httpd,
        socketserver.ThreadingTCPServer(("127.0.0.1", 0), LocalSMTP) as smtp,
    ):
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        smtp.messages = queue.Queue()
        smtp.credentials = queue.Queue()
        threading.Thread(target=smtp.serve_forever, daemon=True).start()
        try:
            with test_settings(smtp.server_address[1]):
                run_ui(smtp)
        finally:
            smtp.shutdown()
            httpd.shutdown()
