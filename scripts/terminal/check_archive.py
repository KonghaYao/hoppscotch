"""Install this runner's archive via a loopback URL and exercise its entrypoints."""
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

scripts = Path(__file__).resolve().parent
archive = Path(sys.argv[1]).resolve(strict=True)
with archive.open("rb") as stream:
    digest = hashlib.file_digest(stream, "sha256").hexdigest()
handler = partial(SimpleHTTPRequestHandler, directory=str(archive.parent))
with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        url = f"http://127.0.0.1:{server.server_port}/{archive.name}"
        version = subprocess.check_output(
            ["node", "-p", "require('./packages/hoppscotch-cli/package.json').version"], text=True
        ).strip()
        Path(temp, "mise.toml").write_text(f'''[tools."http:hoppscotch"]
version = "{version}"
url = "{url}"
checksum = "sha256:{digest}"
bin_path = "bin"
''')
        subprocess.run(["mise", "trust", "mise.toml"], cwd=temp, check=True)
        subprocess.run(["mise", "install"], cwd=temp, check=True)
        binary = subprocess.check_output(["mise", "which", "hopp"], cwd=temp, text=True).strip()
        alias = subprocess.check_output(
            ["mise", "exec", "--", "hopp-tui", "--version"], cwd=temp, text=True
        )
        assert alias.strip() == version
        subprocess.run(["node", scripts / "probe.mjs", binary], cwd=temp, check=True)
        subprocess.run([sys.executable, scripts / "pty_smoke.py", binary], cwd=temp, check=True)
    finally:
        server.shutdown()
