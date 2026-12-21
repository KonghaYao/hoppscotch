"""Exercise the installed workbench by clicking its visible controls in a PTY."""

import fcntl
import json
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unicodedata
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


OSC = b"\x1b]0;untrusted-response"
PAYLOAD = b'{"message":"sent-by-mouse"}'


class Endpoint(BaseHTTPRequestHandler):
    def respond(self, data, content_type="text/plain; charset=utf-8"):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def echo_collection_request(self):
        self.server.seen.append((self.command, self.path, self.headers.get("x-hopp-greeting")))
        headers = [{"key": k.lower(), "value": v} for k, v in self.headers.items()]
        data = {"method": self.command, "headers": headers}
        self.respond(json.dumps({**data, "data": data}).encode(), "application/json")

    def do_GET(self):
        if self.path == "/pending":
            self.server.pending.set()
            self.connection.settimeout(15)
            try:
                if self.connection.recv(1) == b"":
                    self.server.cancelled.set()
            except ConnectionResetError:
                self.server.cancelled.set()
        elif self.path == "/echo":
            self.respond(OSC + b"\x07\nterminal-echo-ok")
        elif self.path == "/rest":
            self.echo_collection_request()
        else:
            self.send_error(404)

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if self.path == "/submit" and data == PAYLOAD:
            self.respond(b"terminal-post-ok")
        elif self.path in ("/graphql", "/nested"):
            self.echo_collection_request()
        else:
            self.send_error(400)


# Canvas positions and redraws entire changed rows. Keep the last version of
# each row, even when an SGR sequence or UTF-8 character spans several reads.
ROW = re.compile(rb"\x1b\[(\d+);1H")
CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")


def visible_rows(output):
    chunks = ROW.split(output)
    return {
        int(row): CSI.sub(b"", text).decode("utf-8", "replace")
        for row, text in zip(chunks[1::2], chunks[2::2])
    }


def locate(rows, label, occurrence=1):
    for row in sorted(rows):
        prefix, found, _ = rows[row].partition(label)
        if found:
            occurrence -= 1
            if occurrence:
                continue
            # SGR mouse coordinates are one-based terminal cells, not bytes.
            left = sum(
                2 if unicodedata.east_asian_width(c) in "WF" else 1
                for c in prefix if not unicodedata.combining(c)
            )
            return left + 1 + len(label) // 2, row
    return None


def exercise(binary, server, path, cwd=None):
    master, slave = pty.openpty()
    output = bytearray()
    rows = {}
    child = None

    def wait_for(ready, description):
        deadline = time.monotonic() + (45 if path == "collection" else 20)
        while not ready():
            if time.monotonic() >= deadline:
                display = "\n".join(rows[k].rstrip() for k in sorted(rows))
                raise AssertionError(f"Missing {description}\n{display}")
            if select.select([master], [], [], 0.2)[0]:
                output.extend(os.read(master, 65536))
                assert OSC not in output, "Response contained a live terminal control sequence"
                rows.update(visible_rows(output))
            elif child.poll() is not None and not ready():
                raise AssertionError(f"Exited before {description}, last output {output[-800:]!r}")

    def expect_modes(*modes):
        for mode in modes:
            sequence = f"\x1b[?{mode}".encode()
            wait_for(lambda: sequence in output, mode)

    def expect(label):
        wait_for(lambda: locate(rows, label), label)

    def click(label, occurrence=1):
        wait_for(lambda: locate(rows, label, occurrence), f"{label} #{occurrence}")
        x, y = locate(rows, label, occurrence)
        report = f"\x1b[<0;{x};{y}".encode()
        os.write(master, report + b"M" + report + b"m")

    try:
        size = struct.pack("HHHH", 36, 120, 0, 0)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, size)
        before = termios.tcgetattr(slave)
        url = f"http://127.0.0.1:{server.server_port}/{path}"
        # A session leader can acquire this PTY when libuv reopens it. Darwin
        # revokes its slave on session exit, before we can check the restored
        # settings. A separate process group still lets us clean up the tree.
        child = subprocess.Popen(
            [binary, "tui", url], cwd=cwd,
            stdin=slave, stdout=slave, stderr=slave, process_group=0,
            env={**os.environ, "TERM": "xterm-256color", "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"},
        )
        expect_modes("1002h", "1006h", "2004h")
        expect("Hoppscotch")
        expect(url)
        assert not termios.tcgetattr(slave)[3] & termios.ICANON, "Expected raw input"
        if path == "submit":
            click("GET")
            click("POST")
            # Wait for the method popup to close before clicking its background.
            wait_for(lambda: not locate(rows, "GET") and locate(rows, "POST"), "POST selected")
            click("Body")
            click("Request body")
            os.write(master, b"\x1b[200~" + PAYLOAD + b"\x1b[201~")
            expect("sent-by-mouse")
        if path != "collection":
            click("Send")
        if path == "pending":
            wait_for(server.pending.is_set, "request reaching the server")
            click("Cancel")
            wait_for(server.cancelled.is_set, "Cancel closing the HTTP connection")
            os.write(master, b"\x03")
            expected_code = 130
        else:
            if path == "collection":
                click("Collection")
                click(" Browse ")
                click("my tests.json")
                click(" Browse ", occurrence=2)
                click("env.json")
                expect("Collection runner")
                click(" Run ")
                expect("Passed · Exit 0")
                assert sorted(server.seen) == [
                    ("GET", "/rest", None),
                    ("POST", "/graphql", "hello-world"),
                    ("POST", "/nested", None),
                ], server.seen
                click(" Close ")
                wait_for(lambda: not locate(rows, "Collection runner"), "collection dialog closing")
            else:
                expect("terminal-post-ok" if path == "submit" else "terminal-echo-ok")
            click("Quit")
            expected_code = 0

        expect_modes("1002l", "1006l", "2004l", "25h", "1049l")
        status = child.wait(timeout=10)
        assert status == expected_code, (status, output[-500:])
        assert termios.tcgetattr(slave) == before, "Terminal attributes were not restored"
    finally:
        if child is not None and child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()
        os.close(master)
        os.close(slave)


def exercise_collection(binary, server):
    fixtures = Path(__file__).resolve().parents[2] / "packages/hoppscotch-cli/src/__tests__/e2e/fixtures"
    mixed = json.loads((fixtures / "collections/mixed-rest-gql-coll.json").read_text())
    origin = f"http://127.0.0.1:{server.server_port}"
    rest, gql = mixed[0]["requests"]
    rest["endpoint"] = origin + "/rest"
    gql["url"] = origin + "/graphql"
    mixed[0]["folders"][0]["requests"][0]["url"] = origin + "/nested"
    with tempfile.TemporaryDirectory(prefix="hopp collection ") as directory:
        (Path(directory) / "my tests.json").write_text(json.dumps(mixed))
        (Path(directory) / "env.json").write_bytes((fixtures / "environments/gql-envs.json").read_bytes())
        server.seen = []
        exercise(os.path.abspath(binary), server, "collection", cwd=directory)


if __name__ == "__main__":
    with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as httpd:
        httpd.pending = threading.Event()
        httpd.cancelled = threading.Event()
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        try:
            exercise(sys.argv[1], httpd, "echo")
            print("PASS TUI click Send, sanitize response, click Quit and restore terminal")
            exercise(sys.argv[1], httpd, "submit")
            print("PASS TUI select POST, click Body, paste JSON and submit by mouse")
            exercise(sys.argv[1], httpd, "pending")
            print("PASS TUI click Cancel, Ctrl+C and restore terminal")
            exercise_collection(sys.argv[1], httpd)
            print("PASS TUI browse a collection and environment, run REST and GraphQL, close and quit")
        finally:
            httpd.shutdown()
