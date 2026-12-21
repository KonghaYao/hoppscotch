"""Exercise the web request editors against loopback services and PostgreSQL.

Use WEB_DIST and tests/run.sh as for web_browser.py. By default the GraphQL
editor posts directly to the Rust API. Set WEB_GRAPHQL_JSON=1 to also support
older clients via a local proxy that changes only the GraphQL media type to
application/json. Both modes execute the same query against the same Rust API.
WEB_TRACE and WEB_BASELINE are optional paths for recording/comparing results.
Set WEB_ORIGINAL=1 only for a reference build without NSH and use WEB_GRAPHQL_JSON=1.
"""
import json
import os
import queue
import socketserver
import threading
import urllib.parse
import urllib.request
from functools import partial
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from websockets.sync.server import serve

from auth_e2e import LocalSMTP, test_settings
from common import ROOT, client, db, user
from web_browser import API, BASE, SpaHandler, capture, operation, response_data, sign_in

PARAM = "a + b / 测试"
BODY = '{"name":"Hoppscotch","count":42}'
QUERY = "query Probe { tester: proxyAppUrl { value } }"
ORIGINAL = os.environ.get("WEB_ORIGINAL") == "1"


class Loopback(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def cors(self):
        self.send_header("Access-Control-Allow-Origin", BASE)
        self.send_header("Access-Control-Allow-Credentials", "true")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type, X-Web-Check")

    def do_OPTIONS(self):
        self.send_response(204)
        self.cors()
        self.end_headers()

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if url.path == "/pending":
            self.server.stop.wait(10)
            return
        if url.path == "/events":
            self.send_response(200)
            self.cors()
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            self.wfile.write(b"event: proof\ndata: event-stream-received\n\n")
            self.wfile.flush()
            self.server.stop.wait(10)
            return
        if url.path == "/graphql" and self.command == "POST":
            request = urllib.request.Request(
                ROOT + "/graphql", data=body, headers={"Content-Type": "application/json"}
            )
            with client.open(request, timeout=10) as response:
                payload = response.read()
        elif url.path == "/inspect":
            payload = json.dumps({
                "answer": self.command + "ResponseExample",
                "header": self.headers.get("X-Web-Check"),
                "query": urllib.parse.parse_qs(url.query),
                "body": body.decode(),
                "type": self.headers.get_content_type() if body else None,
            }).encode()
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.cors()
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    do_POST = do_GET


def echo_socket(connection):
    for message in connection:
        connection.send("Observed:" + message)


def click(page, label):
    page.get_by_text(label, exact=True).filter(visible=True).first.click()


def ready(page, *regions):
    # The old frontend is used only for the application/json control run.
    if ORIGINAL:
        assert os.environ.get("WEB_GRAPHQL_JSON") == "1"
        expect(page.locator("#hopp-nsh")).to_have_count(0)
        return
    expect(page.locator("#hopp-nsh")).to_have_count(1)
    for region in regions:
        surface = page.locator(f'[data-nsh="{region}"]:visible')
        expect(surface).to_have_attribute("aria-busy", "false", timeout=15000)
        expect(surface.locator(".nsh-root.nsh-embedded")).to_be_visible()
        expect(surface.get_by_role("alert")).to_have_count(0)
    print("PASS NSH ready", *regions)


def navigate(page, path, label):
    page.locator(f'a[href="{path}"], [aria-label="{label}"]').filter(visible=True).last.click()
    page.wait_for_url(BASE + path + ("**" if path == "/realtime" else ""))


def action(page, name):
    # Match the original button and the embedded NSH player's accessible control.
    return page.locator(f'button#{name}, #{name}[role="button"], '
                        f'#{name} [role="button"], #{name} button').filter(visible=True).first


def edit(page, index, text):
    target = page.locator(".cm-content[contenteditable=true]:visible").nth(index)
    target.click()
    page.keyboard.press("ControlOrMeta+a")
    page.keyboard.insert_text(text)
    page.keyboard.press("Escape")
    expect(target).to_contain_text(text)


def rest(page, target, trace):
    ready(page, "navigation", "rest")
    pending = urllib.parse.urljoin(target, "/pending")
    edit(page, 0, pending)
    button = action(page, "send")
    with page.expect_request(pending):
        button.click()
    with page.expect_event("requestfailed", predicate=lambda r: r.url == pending):
        button.click()
    print("PASS cancel an in-flight REST request")
    edit(page, 0, target)
    edit(page, 1, "answer")
    edit(page, 2, PARAM)
    click(page, "Headers")
    edit(page, 1, "X-Web-Check")
    edit(page, 2, "browser-echo")
    for method in ["GET", "POST"]:
        if method == "POST":
            page.locator("#method").click()
            click(page, method)
            click(page, "Body")
            click(page, "None")
            click(page, "application/json")
            edit(page, 1, BODY)
        with (
            page.expect_response(operation("CreateUserHistory")) as history,
            page.expect_response(lambda r: r.url.startswith(target + "?") and
                                 r.request.method == method) as echo,
        ):
            if method == "GET":
                button.click()
            else:
                button.press("Enter")
        assert response_data(history.value)["createUserHistory"]["id"]
        payload = echo.value.json()
        assert payload == {
            "answer": method + "ResponseExample", "header": "browser-echo",
            "query": {"answer": [PARAM]}, "body": BODY if method == "POST" else "",
            "type": "application/json" if method == "POST" else None,
        }, payload
        expect(page.locator("body")).to_contain_text(payload["answer"])
        expect(page.locator("body")).to_contain_text("Status: 200")
        trace[method] = payload
    capture(page, "rest")
    print("PASS REST GET and POST, encoded query, custom header, JSON body and rendered responses")


def graphql(page, endpoint, trace):
    navigate(page, "/graphql", "GraphQL")
    ready(page, "graphql", "query")
    page.locator("#url").fill(endpoint)
    action(page, "get").press("Space")
    expect(page.get_by_text("All Schema Types", exact=True)).to_be_visible()
    expect(page.get_by_text("TeamCollection", exact=True)).to_be_visible()
    edit(page, 0, QUERY)
    with page.expect_response(lambda r: r.url == endpoint and r.request.method == "POST"
                              and r.request.post_data_json.get("operationName") == "Probe") as reply:
        page.get_by_role("button", name="Probe", exact=True).or_(
            page.locator('button:visible').filter(has_text="Probe")
        ).first.click()
    media = reply.value.headers["content-type"].split(";")[0]
    expected = "application/json" if endpoint != API + "/graphql" else "application/graphql-response+json"
    assert media == expected, media
    data = response_data(reply.value)
    assert data["tester"]["value"]
    expect(page.locator("body")).to_contain_text(data["tester"]["value"])
    expect(page.locator("body")).not_to_contain_text("Invalid JSON response")
    page.locator('[aria-label="History"]').click()
    expect(page.get_by_test_id("restore_history_entry").filter(has_text=endpoint)).to_be_visible()
    trace["graphql"] = data
    capture(page, "graphql")
    action(page, "get").click()
    expect(page.locator("#url")).to_be_enabled()
    print("PASS GraphQL schema discovery, query execution, rendered response and history", media)


def realtime(page, ws_url, fixture, trace):
    navigate(page, "/realtime", "Realtime")
    ready(page, "realtime")
    page.get_by_placeholder("URL", exact=True).fill(ws_url)
    page.locator("#connect").click()
    expect(page.get_by_text("Disconnect", exact=True)).to_be_visible()
    edit(page, 0, '{"web":19}')
    click(page, "Send")
    reply = 'Observed:{"web":19}'
    expect(page.locator("body")).to_contain_text(reply)
    trace["websocket"] = reply
    capture(page, "websocket")
    page.locator("#connect").click()
    page.locator('[aria-label="SSE"]').filter(visible=True).first.click()
    page.locator("#event-type").fill("proof")
    page.locator("#server").fill(fixture + "/events")
    page.locator("#start").click()
    expect(page.locator("body")).to_contain_text("event-stream-received")
    trace["sse"] = "event-stream-received"
    capture(page, "sse")
    page.locator("#start").click()
    page.locator('[aria-label="Socket.IO"]').filter(visible=True).first.click()
    expect(page.locator("#socketio-url")).to_be_visible()
    page.locator('[aria-label="MQTT"]').filter(visible=True).first.click()
    expect(page.locator("#mqtt-url")).to_be_visible()
    print("PASS WebSocket round trip, custom Server-Sent Event, Socket.IO and MQTT editor navigation")


def history(page, uid, target, trace):
    page.goto(BASE + "/", wait_until="domcontentloaded")
    page.locator('[aria-label="History"]').click()
    entries = page.get_by_test_id("restore_history_entry")
    expect(entries.filter(has_text=target)).to_have_count(2)
    entries.filter(has_text="POST").first.click()
    expect(page.locator("#method")).to_have_value("POST")
    expect(page.locator("body")).to_contain_text(PARAM)
    click(page, "Body")
    expect(page.locator("body")).to_contain_text(BODY)
    click(page, "Headers")
    expect(page.locator("body")).to_contain_text("browser-echo")
    counts = db(f"""SELECT "reqType", count(*) FROM "UserHistory"
                     WHERE "userUid"='{uid}' GROUP BY "reqType" ORDER BY "reqType" """)
    trace["history"] = dict(line.split("|") for line in counts.splitlines())
    assert trace["history"] == {"REST": "2", "GQL": "1"}, counts
    capture(page, "restored-request")
    print("PASS PostgreSQL history and cookie-only context restoration of POST, query, body and header")


def mobile(page):
    page.set_viewport_size({"width": 390, "height": 844})
    nav = page.locator("nav:visible" if ORIGINAL else '[data-nsh="navigation"]:visible')
    expect(nav).to_have_count(1)
    ready(page, "navigation")
    for label, path, control in [
        ("GraphQL", "/graphql", "#url"),
        ("Realtime", "/realtime/**", "#connect"),
        ("Settings", "/settings", None),
        ("REST", "/", "#send"),
    ]:
        link = nav.locator(f'[aria-label="{label}"]')
        expect(link).to_be_in_viewport()
        box = link.bounding_box()
        assert box and box["y"] > 700 and box["width"] >= 40, (label, box)
        link.click()
        page.wait_for_url(BASE + path)
        if control:
            expect(page.locator(control)).to_be_visible()
        else:
            expect(page.get_by_text("Query Parameters Encoding", exact=True)).to_be_visible()
    ready(page, "navigation", "rest")
    capture(page, "mobile")
    page.set_viewport_size({"width": 1440, "height": 900})
    ready(page, "navigation", "rest")
    print("PASS 390 × 844 bottom navigation and desktop breakpoint restoration")


def run(smtp, fixture, ws_url, scenario=None):
    uid, _ = user()
    db("""UPDATE "InfraConfig" SET
          value=CASE WHEN name='ONBOARDING_COMPLETED' THEN 'true' ELSE 'false' END,
          "isEncrypted"=false
          WHERE name IN ('ONBOARDING_COMPLETED','IS_FIRST_TIME_INFRA_SETUP','ALLOW_SECURE_COOKIES')""")
    trace, errors = {}, []

    def fresh(browser):
        context = browser.new_context(locale="en-US", viewport={"width": 1440, "height": 900})
        context.route("**/*", lambda r: r.continue_() if r.request.url.startswith(
            (BASE + "/", API + "/", fixture + "/")) else r.abort())
        page = context.new_page()
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.set_default_timeout(15000)
        return page

    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=os.environ.get("CHROMIUM"),
                                     args=["--disable-dev-shm-usage"])
        print("Chromium", browser.version)
        page = fresh(browser)
        try:
            sign_in(page, smtp, uid)
            if scenario is not None:
                scenario(page, fixture)
                assert not errors, errors
                return
            rest(page, fixture + "/inspect", trace)
            server = fixture if os.environ.get("WEB_GRAPHQL_JSON") == "1" else API
            graphql(page, server + "/graphql", trace)
            realtime(page, ws_url, fixture, trace)
            navigate(page, "/settings", "Settings")
            expect(page.get_by_text("Query Parameters Encoding", exact=True)).to_be_visible()
            navigate(page, "/", "REST")
            expect(page.locator("#method")).to_have_value("POST")
            print("PASS settings and REST route switching with active request preserved")
            cookies = page.context.cookies(API)
            page.context.close()
            page = fresh(browser)
            page.context.add_cookies(cookies)
            history(page, uid, fixture + "/inspect", trace)
            mobile(page)
            assert not errors, errors
        except Exception:
            if not page.is_closed():
                capture(page, "requests-failed")
            raise
        finally:
            browser.close()
    if path := os.environ.get("WEB_TRACE"):
        Path(path).write_text(json.dumps(trace, indent=2, sort_keys=True) + "\n")
    if path := os.environ.get("WEB_BASELINE"):
        assert json.loads(Path(path).read_text()) == trace
        print("PASS normalized browser outcomes match baseline")


def run_browser(scenario=None):
    url = urllib.parse.urlparse(BASE)
    dist = Path(os.environ["WEB_DIST"]).resolve(strict=True)
    assert (dist / "index.html").is_file() and url.hostname == "localhost"
    handler = partial(SpaHandler, directory=str(dist))
    with (
        ThreadingHTTPServer((url.hostname, url.port), handler) as httpd,
        ThreadingHTTPServer(("127.0.0.1", 0), Loopback) as fixture,
        socketserver.ThreadingTCPServer(("127.0.0.1", 0), LocalSMTP) as smtp,
        serve(echo_socket, "127.0.0.1", 0) as ws,
    ):
        fixture.stop = threading.Event()
        smtp.messages = queue.Queue()
        smtp.credentials = queue.Queue()
        servers = [httpd, fixture, smtp, ws]
        for server in servers:
            threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with test_settings(smtp.server_address[1]):
                run(smtp, f"http://localhost:{fixture.server_port}",
                    f"ws://127.0.0.1:{ws.socket.getsockname()[1]}", scenario)
        finally:
            fixture.stop.set()
            for server in servers:
                server.shutdown()


if __name__ == "__main__":
    run_browser()
