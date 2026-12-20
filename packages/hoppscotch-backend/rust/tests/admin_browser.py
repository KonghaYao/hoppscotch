"""Playwright regression against the production admin SPA and disposable backend.

Run through tests/run.sh with ADMIN_DIST pointed at the admin Vite output.
The fixture creates an administrator and skips initial instance setup. No
cookies are installed at login and no API request is stubbed.
"""

import http.server
import os
import queue
import re
import socketserver
import threading
import urllib.parse
from collections import Counter
from functools import partial
from pathlib import Path
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright
from auth_e2e import LocalSMTP, multipart, test_settings
from common import ROOT, db, user

ADMIN = os.environ["VITE_ADMIN_URL"].rstrip("/")
SNAPS = os.environ.get("BROWSER_EVIDENCE")
CHROMIUM = os.environ.get("CHROMIUM")


def capture(page, name):
    if SNAPS:
        page.screenshot(path=str(Path(SNAPS) / f"{name}.png"), full_page=True)


def sign_in(page, ctx, smtp, address):
    page.goto(ADMIN + "/")
    page.get_by_text("Continue with Email", exact=True).click()
    page.locator("input[type=email]").fill(address)
    page.get_by_text("Send magic link", exact=True).click()
    page.get_by_text("We sent a magic link to", exact=False).first.wait_for()
    email = smtp.messages.get(timeout=5)
    assert str(email["To"]) == address
    plain, _ = multipart(email)
    link = re.search(re.escape(ADMIN) + r"/enter\?token=[\w-]+", plain)[0]
    page.goto(link)
    metrics = page.get_by_text("Total Users", exact=True)
    expect(metrics).to_be_visible(timeout=12000)
    cookies = {cookie["name"]: cookie for cookie in ctx.cookies(ROOT)}
    assert cookies["access_token"]["httpOnly"] and cookies["refresh_token"]["httpOnly"]
    print("PASS email magic link via local SMTP and dashboard")
    capture(page, "dashboard")

    # Invalidate only the access token. The app must request a refresh using
    # its own HTTP-only refresh token and rotate the pair.
    ctx.add_cookies([dict(name="access_token", value="invalid", url=ROOT, httpOnly=True)])
    with page.expect_response(ROOT + "/v1/auth/refresh") as refresh:
        page.reload()
    assert refresh.value.status == 200
    expect(metrics).to_be_visible()
    rotated = {cookie["name"]: cookie for cookie in ctx.cookies(ROOT)}
    assert rotated["access_token"]["value"] != "invalid"
    assert rotated["refresh_token"]["value"] != cookies["refresh_token"]["value"]
    print("PASS browser session refresh and cookie rotation")


def workspaces(page, uid, address):
    team = "Web QA " + uuid4().hex[:8]
    with page.expect_response(
        lambda r: r.url == ROOT + "/graphql" and "UsersList" in (r.request.post_data or "")
    ) as users:
        page.goto(ADMIN + "/teams")
    assert users.value.status == 200
    page.get_by_text("Create Workspace", exact=True).click()
    page.get_by_placeholder("Workspace owner email", exact=True).fill(address)
    page.get_by_placeholder("Workspace Name", exact=True).fill(team)
    page.get_by_text("Create Workspace", exact=True).last.click()
    expect(page.get_by_text(team, exact=True)).to_be_visible()
    tid = db(f"""SELECT t.id FROM "Team" t JOIN "TeamMember" m ON m."teamID"=t.id
                 WHERE t.name='{team}' AND m."userUid"='{uid}' AND m.role='OWNER'""")
    assert re.fullmatch(r"[\w-]+", tid)
    print("PASS create workspace and verify owner in PostgreSQL")
    capture(page, "created")

    page.get_by_text(team, exact=True).click()
    page.wait_for_url(ADMIN + "/teams/" + tid)
    page.get_by_text("Edit", exact=True).click()
    page.get_by_placeholder("Team Name", exact=True).fill(team + " renamed")
    page.get_by_text("Rename", exact=True).click()
    heading = page.get_by_role("heading", name=team + " renamed", exact=True)
    expect(heading).to_be_visible()
    # The members tab preloads Metrics for its invite dialog. Finish that
    # query before the next scenario inserts a user and opens the dashboard.
    # Otherwise its in-flight response can be mistaken for dashboard data.
    with page.expect_response(
        lambda r: r.url == ROOT + "/graphql" and r.request.method == "POST"
        and r.request.post_data_json.get("operationName") == "Metrics"
    ) as preload:
        page.reload()
        expect(heading).to_be_visible()
    response = preload.value
    assert response.status == 200 and not response.json().get("errors")
    assert db(f"""SELECT name FROM "Team" WHERE id='{tid}'""") == team + " renamed"
    print("PASS rename workspace and verify persistence after reload")
    capture(page, "renamed")


def run_ui(smtp, extra_actions=None):
    uid, _ = user(admin=True)
    address = f"{uid}@example.org"
    db("""UPDATE "InfraConfig" SET
          value=CASE WHEN name='ONBOARDING_COMPLETED' THEN 'true' ELSE 'false' END,
          "isEncrypted"=false
          WHERE name IN ('ONBOARDING_COMPLETED','IS_FIRST_TIME_INFRA_SETUP','ALLOW_SECURE_COOKIES')""")
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=CHROMIUM, args=["--disable-dev-shm-usage"])
        print("Chromium", browser.version)
        ctx = browser.new_context(locale="en-US", viewport={"width": 1440, "height": 900})
        ctx.route("**/*", lambda route: route.continue_() if route.request.url == ADMIN
                  or route.request.url.startswith((ADMIN + "/", ROOT + "/")) else route.abort())
        page = ctx.new_page()
        page.set_default_timeout(12000)
        failures = []
        requests = Counter()

        def record(resp):
            if not resp.url.startswith(ROOT + "/") or resp.request.method == "OPTIONS":
                return
            op = resp.url.split("?")[0].removeprefix(ROOT)
            if op == "/graphql":
                payload = resp.request.post_data_json
                op = payload.get("operationName") or re.search(
                    r"(?:query|mutation)\s+(\w+)", payload["query"])[1]
                if op != "Me" and resp.json().get("errors"):
                    failures.append(op)
            requests[op, resp.status] += 1

        page.on("response", record)
        page.on("pageerror", lambda exc: failures.append(str(exc)))
        try:
            sign_in(page, ctx, smtp, address)
            workspaces(page, uid, address)
            if extra_actions:
                extra_actions(page, uid, smtp)
            assert not failures, failures
            successful = {op for op, status in requests if status == 200}
            assert {"Me", "Metrics", "CreateTeam", "RenameTeam", "TeamInfo", "/v1/auth/verify"} <= successful
            assert requests["/v1/auth/signin", 201] == requests["/v1/auth/refresh", 200] == 1
        except Exception:
            # Extra scenarios can have a newly issued token on screen.
            if not extra_actions:
                capture(page, "failed")
            raise
        finally:
            print("Backend requests", sorted(requests.items()))
            browser.close()


class SpaHandler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        prefix = urllib.parse.urlparse(ADMIN).path
        if self.path == prefix:
            self.send_response(301)
            self.send_header("Location", prefix + "/")
            return self.end_headers()
        if not self.path.startswith(prefix + "/"):
            return self.send_error(404)
        self.path = self.path.removeprefix(prefix)
        if not Path(self.translate_path(self.path)).is_file():
            self.path = "/index.html"
        super().do_GET()

    def log_message(self, *args):
        pass


def run_browser(extra_actions=None):
    url = urllib.parse.urlparse(ADMIN)
    dist = Path(os.environ["ADMIN_DIST"]).resolve(strict=True)
    assert (dist / "index.html").is_file() and url.hostname in ("localhost", "127.0.0.1")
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
                run_ui(smtp, extra_actions)
        finally:
            smtp.shutdown()
            httpd.shutdown()


if __name__ == "__main__":
    run_browser()
