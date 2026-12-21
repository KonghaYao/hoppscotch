"""Drive a packaged hopp in a real POSIX terminal, with no external traffic."""

import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


OSC = b"\x1b]0;untrusted-response"
MARKER = b"terminal-echo-ok"


class Endpoint(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/pending":
            self.server.pending.set()
            self.connection.settimeout(15)
            try:
                if self.connection.recv(1) == b"":
                    self.server.cancelled.set()
            except ConnectionResetError:
                self.server.cancelled.set()
            return
        if self.path != "/echo":
            self.send_error(404)
            return
        body = OSC + b"\x07\n" + MARKER
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def exercise(binary, server, path):
    master, slave = pty.openpty()
    screen = bytearray()
    child = None

    def wait_for(ready, description):
        deadline = time.monotonic() + 20
        while not ready():
            if time.monotonic() >= deadline:
                raise AssertionError(f"Missing {description}, last output {screen[-800:]!r}")
            if select.select([master], [], [], 0.2)[0]:
                screen.extend(os.read(master, 65536))
                assert OSC not in screen, "Response contained a live terminal control sequence"
            elif child.poll() is not None and not ready():
                raise AssertionError(f"Exited before {description}, last output {screen[-800:]!r}")

    def expect(*tokens):
        wait_for(lambda: all(token in screen for token in tokens), repr(tokens))

    try:
        size = struct.pack("HHHH", 36, 120, 0, 0)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, size)
        before = termios.tcgetattr(slave)
        url = f"http://127.0.0.1:{server.server_port}/{path}"
        # A session leader can acquire this PTY when libuv reopens it. Darwin
        # revokes its slave on session exit, before we can check the restored
        # settings. A separate process group still lets us clean up the tree.
        child = subprocess.Popen(
            [binary, "tui", url],
            stdin=slave, stdout=slave, stderr=slave, process_group=0,
            env={**os.environ, "TERM": "xterm-256color", "NO_PROXY": "127.0.0.1"},
        )
        expect(b"Hoppscotch", url.encode())
        assert not termios.tcgetattr(slave)[3] & termios.ICANON, "Expected raw input"
        os.write(master, b"\r")
        if path == "echo":
            expect(b"HTTP 200", MARKER)
            os.write(master, b"q")
            expected_code = 0
        else:
            wait_for(server.pending.is_set, "request reaching the server")
            os.write(master, b"\x1b")
            wait_for(server.cancelled.is_set, "Escape aborting the HTTP connection")
            os.write(master, b"\x03")
            expected_code = 130
        # Bracketed paste, cursor visibility and alternate screen must reset.
        expect(b"\x1b[?2004l", b"\x1b[?25h", b"\x1b[?1049l")
        status = child.wait(timeout=10)
        assert status == expected_code, (status, screen[-500:])
        assert termios.tcgetattr(slave) == before, "Terminal attributes were not restored"
    finally:
        if child is not None and child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()
        os.close(master)
        os.close(slave)


if __name__ == "__main__":
    with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as httpd:
        httpd.pending = threading.Event()
        httpd.cancelled = threading.Event()
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        try:
            exercise(sys.argv[1], httpd, "echo")
            print("PASS TUI request, response sanitization, quit and terminal restoration")
            exercise(sys.argv[1], httpd, "pending")
            print("PASS TUI cancel, Ctrl+C and terminal restoration")
        finally:
            httpd.shutdown()
