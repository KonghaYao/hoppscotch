"""Exercise all three Socket.IO clients against the bundled local test server."""
import json
import subprocess
from pathlib import Path

from playwright.sync_api import expect

from web_browser import capture
from web_requests_browser import click, edit, navigate, ready, run_browser


def round_trip(page, origin, version):
    selector = page.locator("#client-version")
    if version != "v4":
        selector.click()
        click(page, "Client " + version)
    expect(selector).to_have_value("Client " + version)
    page.locator("#socketio-url").fill(origin)
    page.locator("#socketio-path").fill("/probe-socket")
    page.locator("#connect").click()
    expect(page.get_by_text("Disconnect", exact=True)).to_be_visible()
    engine = 3 if version == "v2" else 4
    log = page.locator("body")
    expect(log).to_contain_text(f"engine-{engine}-ready")

    message = {"client": version, "name": "测试"}
    page.locator("#event_name").fill("probe")
    edit(page, 0, json.dumps(message, ensure_ascii=False))
    click(page, "Send")
    expect(log).to_contain_text("ack-" + version)
    expect(log).to_contain_text("[server_echo]")
    echo = json.dumps({"received": message}, ensure_ascii=False, separators=(",", ":"))
    expect(log).to_contain_text(echo)
    capture(page, "socketio-" + version)
    page.locator("#connect").click()
    expect(page.locator("#socketio-url")).to_be_enabled()
    expect(log).to_contain_text("Disconnected from")
    print("PASS Socket.IO", version, "server push, custom event, ACK, JSON echo and disconnect")


def socketio(page, _fixture):
    script = Path(__file__).with_name("socketio-server.cjs")
    with subprocess.Popen(["node", str(script)], stdout=subprocess.PIPE, text=True) as server:
        try:
            port = int(server.stdout.readline())
            origin = f"http://127.0.0.1:{port}"
            page.route(origin + "/**", lambda route: route.continue_())
            navigate(page, "/realtime", "Realtime")
            ready(page, "realtime")
            page.locator('[aria-label="Socket.IO"]').filter(visible=True).first.click()
            for version in ("v4", "v3", "v2"):
                round_trip(page, origin, version)
            # Wait until the server has also observed the final disconnect.
            events = server.communicate(timeout=5)[0].splitlines()
            assert server.returncode == 0
            assert events == [
                f"{engine} client namespace disconnect" for engine in (4, 4, 3)
            ], events
        finally:
            if server.poll() is None:
                server.terminate()


if __name__ == "__main__":
    run_browser(socketio)
