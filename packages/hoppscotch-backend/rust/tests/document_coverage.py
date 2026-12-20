"""Count frontend documents sent through the real HTTP and WS clients."""

from collections import Counter
import json
import os
from pathlib import Path
import runpy
import sys
import urllib.request

from websockets.sync.connection import Connection

PACKAGES = Path(__file__).resolve().parents[3]
LOG = Path(os.environ["DOCUMENT_LOG"])


def observe():
    # An identical operation can live in multiple UI packages. Attribute the
    # outgoing text to the most recently read file in this test process.
    documents = {}
    read_text = Path.read_text
    send_http = urllib.request.OpenerDirector.open
    send_ws = Connection.send

    def read(path, *args, **kwargs):
        text = read_text(path, *args, **kwargs)
        if path.suffix == ".graphql":
            documents[text] = path.resolve()
        return text

    def record(query, transport):
        if query and os.getenv("OPERATION_LOG"):
            with open(os.environ["OPERATION_LOG"], "a", encoding="utf-8") as queries:
                queries.write(json.dumps(query) + "\n")
        if query in documents:
            relative = documents[query].relative_to(PACKAGES).as_posix()
            with LOG.open("a", encoding="utf-8") as log:
                log.write(f"{transport} {relative}\n")

    def http(opener, request, *args, **kwargs):
        response = send_http(opener, request, *args, **kwargs)
        if (isinstance(request, urllib.request.Request)
                and request.full_url == os.environ["ROOT"] + "/graphql" and request.data):
            record(json.loads(request.data).get("query"), "http")
        return response

    def websocket(connection, message, *args, **kwargs):
        result = send_ws(connection, message, *args, **kwargs)
        if isinstance(message, str):
            frame = json.loads(message)
            if frame.get("type") in ("start", "subscribe"):
                record(frame["payload"]["query"], "ws")
        return result

    Path.read_text = read
    urllib.request.OpenerDirector.open = http
    Connection.send = websocket


def summarize():
    expected = {
        path.relative_to(PACKAGES).as_posix()
        for package in ("hoppscotch-common", "hoppscotch-selfhost-web", "hoppscotch-sh-admin")
        for path in (PACKAGES / package / "src").rglob("*.graphql")
    }
    calls = [line.split(" ", 1) for line in LOG.read_text(encoding="utf-8").splitlines()]
    sent = {path for _, path in calls}
    if not expected or sent != expected:
        raise SystemExit(f"Missing documents: {sorted(expected - sent)}\nUnexpected: {sorted(sent - expected)}")
    kinds = Counter(protocol for protocol, _ in set(map(tuple, calls)))
    print(f"Frontend coverage: {len(sent)}/{len(expected)} documents "
          f"({kinds['http']} HTTP, {kinds['ws']} WebSocket), {len(calls)} sends")


if __name__ == "__main__":
    if sys.argv[1] == "--summary":
        summarize()
    else:
        observe()
        sys.argv.pop(0)
        runpy.run_path(sys.argv[0], run_name="__main__")
