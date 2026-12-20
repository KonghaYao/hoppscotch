#!/usr/bin/env python3
"""Install just the locked NSH CLI and Web component in a Linux build stage."""
import argparse
import hashlib
import platform
import shutil
import tarfile
import tempfile
import tomllib
from pathlib import Path
from urllib.request import urlopen


def install(destination: Path) -> None:
    arch = {"x86_64": "x64", "aarch64": "arm64"}[platform.machine()]
    target = f"linux-{arch}"
    tools = tomllib.loads((Path(__file__).resolve().parents[1] / "mise.lock").read_text())["tools"]
    for name, prefix in (("http:nsh", "bin/nsh"), ("http:nsh-web", "runtime/web/")):
        (release,) = tools[name]
        source = release[f"platforms.{target}"]
        print(f"Installing {name}@{release['version']} for {target}", flush=True)
        with tempfile.TemporaryFile() as archive:
            with urlopen(source["url"], timeout=120) as response:
                shutil.copyfileobj(response, archive)
            archive.seek(0)
            if "sha256:" + hashlib.file_digest(archive, "sha256").hexdigest() != source["checksum"]:
                raise ValueError(f"Checksum mismatch for {name}")
            archive.seek(0)
            with tarfile.open(fileobj=archive, mode="r:gz") as package:
                for item in package:
                    if item.isfile() and item.name.startswith("nsh/" + prefix):
                        item.name = item.name.removeprefix("nsh/")
                        package.extract(item, destination, filter="data")
    # NSH_RUNTIME points at this directory so a missing runtime cannot
    # silently trigger an unpinned download in a subsequent build step.
    for path in ("bin/nsh", "runtime/web/nsh.js", "runtime/web/nsh-browser.wasm"):
        if not (destination / path).is_file():
            raise FileNotFoundError(destination / path)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    install(parser.parse_args().destination)
