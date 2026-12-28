#!/usr/bin/env python3
"""Write the licenses of everything that is built into the Mac app.

    notices.py OUT.txt [--target TRIPLE]

Covers the crates the app is linked from, as cargo resolves them for TRIPLE,
those of the Linux hosts it carries, and the libraries inside Ghostty's libghostty-vt. TRIPLE is this machine's own
unless it is given. Fails if a crate has no license text and does not offer MIT.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parent.parent
GHOSTTY = REPOSITORY / "vendor/ghostty"
GHOSTTY_LICENSES = REPOSITORY / "crates/ghostty-sys/licenses"
LICENSE_NAME = re.compile(
    r"^((un)?licen[sc]es?|copying|copyright|notice|third[-_]party[-_](licenses|notices))"
    r"([-_. ].*)?$",
    re.IGNORECASE,
)
TEXT_SUFFIX = re.compile(
    r"^(|\.(txt|md|mit|apache|bsd|bsd3|zlib|boost|isc|0|0_with_llvm-exception))$",
    re.IGNORECASE,
)
RULE = "=" * 78
LINUX_HOSTS = ("x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl")

MIT = """MIT License

{holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""


def output(*command):
    return subprocess.run(
        command, cwd=REPOSITORY, check=True, stdout=subprocess.PIPE, text=True
    ).stdout


def own_target():
    return re.search(r"^host: (.+)$", output("rustc", "-vV"), re.MULTILINE).group(1)


def linked_crates(root, target):
    metadata = json.loads(
        output(
            "cargo", "metadata", "--locked", "--format-version", "1",
            "--filter-platform", target,
        )
    )
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    waiting = [id for id, package in packages.items() if package["name"] == root]
    found = set()
    while waiting:
        id = waiting.pop()
        if id in found:
            continue
        found.add(id)
        for dependency in nodes[id]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                waiting.append(dependency["pkg"])
    return {id: packages[id] for id in found if packages[id]["source"]}


def bundled_crates(target):
    crates = linked_crates("polar-code", target)
    for host in LINUX_HOSTS:
        crates.update(linked_crates("polar-remote", host))
    return sorted(crates.values(), key=lambda crate: (crate["name"], crate["version"]))


def license_files(crate):
    folder = Path(crate["manifest_path"]).parent
    named = crate.get("license_file")
    files = {(folder / named).resolve()} if named else set()
    for place, folders, names in os.walk(folder):
        folders.sort()
        for name in names:
            path = Path(place) / name
            if LICENSE_NAME.match(name) and TEXT_SUFFIX.match(path.suffix):
                files.add(path.resolve())
    return sorted(path for path in files if path.is_file())


def written_out(crate):
    authors = [author.split("<")[0].strip() for author in crate["authors"]]
    names = ", ".join(name for name in authors if name) or f"the {crate['name']} authors"
    return MIT.format(holders=f"Copyright (c) {names}")


def main():
    arguments = sys.argv[1:]
    if len(arguments) not in (1, 3) or (len(arguments) == 3 and arguments[1] != "--target"):
        sys.exit(__doc__.strip())
    target = arguments[2] if len(arguments) == 3 else own_target()

    parts = []
    texts = {}
    missing = []

    def add(name, text):
        text = text.strip("\n")
        key = " ".join(text.split())
        users = texts.setdefault(key, (text, []))[1]
        if name not in users:
            users.append(name)

    for crate in bundled_crates(target):
        name = f"{crate['name']} {crate['version']}"
        source = crate["repository"] or f"https://crates.io/crates/{crate['name']}"
        parts.append(f"{name} ({crate['license'] or 'see its license'}) {source}")
        files = license_files(crate)
        for path in files:
            add(name, path.read_text(encoding="utf-8", errors="replace"))
        if not files:
            if re.search(r"\bMIT\b", crate["license"] or ""):
                add(name, written_out(crate))
            else:
                missing.append(name)
    if missing:
        sys.exit("No license text for: " + ", ".join(missing))

    in_ghostty = {
        "Ghostty": GHOSTTY / "LICENSE",
        "simdutf, in Ghostty": GHOSTTY / "pkg/simdutf/vendor/LICENSE-MIT",
        "Highway, in Ghostty": GHOSTTY_LICENSES / "highway.txt",
        "uucode, in Ghostty": GHOSTTY_LICENSES / "uucode.txt",
        "Unicode data, in uucode": GHOSTTY_LICENSES / "uucode-unicode.txt",
        "UTF-8 decoder, in uucode": GHOSTTY_LICENSES / "uucode-hoehrmann.txt",
        "Wuffs, in Ghostty": GHOSTTY_LICENSES / "wuffs.txt",
        "Zig, in Ghostty": GHOSTTY_LICENSES / "zig.txt",
    }
    for name, path in in_ghostty.items():
        parts.append(name)
        add(name, path.read_text(encoding="utf-8"))

    sections = [
        "Polar Code is built with the software listed here. The license texts follow.\n\n"
        + "\n".join(parts)
    ]
    for text, users in texts.values():
        sections.append(f"{', '.join(users)}\n\n{text}")
    Path(arguments[0]).write_text(f"\n\n{RULE}\n".join(sections) + "\n", encoding="utf-8")
    print(f"{len(parts)} components, {len(texts)} license texts")


if __name__ == "__main__":
    main()
