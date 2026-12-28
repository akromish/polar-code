#!/usr/bin/env python3
"""Record what GitHub answers to the queries of this crate.

    record.py OWNER/NAME NUMBER OUT_DIR [--host HOST]

Reads one pull request through the `gh` you are signed in with and writes
find.json, read.json and, if there are more than 100 checks, checks.json to
OUT_DIR. It only reads. Record a public request, in a folder outside the
repository first, and look at the result before you commit it.

What people wrote, their names, the repository, branches, files, ids and
addresses are replaced. The same text gets the same stand-in everywhere.
GitHub's own words, such as CHANGES_REQUESTED, the numbers and the times stay.
"""
import json, os, re, subprocess, sys

SOURCES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")
OWN_WORD = re.compile(r"[A-Z][A-Z_]*")
TIME = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ")
JOB = re.compile(r"/job/(\d+)")
WORDS = {"state", "status", "conclusion", "mergeable", "mergeStateStatus", "reviewDecision",
         "viewerPermission", "viewerDefaultMergeMethod"}


class Cleaner:
    def __init__(self, own):
        self.own = own
        self.known = {}

    def stand_in(self, kind, text):
        place = self.known.setdefault(kind, {})
        number = place.setdefault(text, len(place) + 1)
        if kind == "oid":
            return f"{number:040x}"
        if kind == "path":
            return f"src/file_{number}.rs"
        if kind == "address":
            job = JOB.search(text)
            return f"https://github.com/acme/app/actions/runs/1/job/{job[1]}" if job else f"https://example.com/{number}"
        return f"{kind} {number}"

    def repository(self, name):
        known = self.known.setdefault("nameWithOwner", {self.own: "acme/app"})
        return known.setdefault(name, f"fork_{len(known)}/app")

    def clean(self, value, key=""):
        if isinstance(value, dict):
            return {name: self.clean(inner, name) for name, inner in value.items()}
        if isinstance(value, list):
            return [self.clean(inner, key) for inner in value]
        if not isinstance(value, str) or not value:
            return value
        if key == "__typename" or TIME.fullmatch(value) or (key in WORDS and OWN_WORD.fullmatch(value)):
            return value
        if key == "nameWithOwner":
            return self.repository(value)
        if key == "endCursor":
            return "next"
        if key.lower().endswith("url"):
            return self.stand_in("address", value)
        return self.stand_in({"headRefOid": "oid", "headRefName": "branch", "baseRefName": "branch"}.get(key, key), value)


def ask(host, name, variables):
    with open(os.path.join(SOURCES, f"{name}.graphql")) as file:
        query = file.read()
    if name in ("read", "checks"):
        with open(os.path.join(SOURCES, "one_check.graphql")) as file:
            query += file.read()
    done = subprocess.run(["gh", "api", "--hostname", host, "graphql", "--input", "-"],
                          input=json.dumps({"query": query, "variables": variables}), text=True, stdout=subprocess.PIPE)
    if done.returncode:
        sys.exit(f"gh could not answer {name}")
    return json.loads(done.stdout)


def main():
    args = sys.argv[1:]
    host = "github.com"
    if "--host" in args:
        at = args.index("--host")
        host = args[at + 1]
        del args[at:at + 2]
    if len(args) != 3 or "/" not in args[0]:
        sys.exit(__doc__)
    (owner, name), number, out = args[0].split("/", 1), int(args[1]), args[2]
    place = {"owner": owner, "name": name}
    read = ask(host, "read", {**place, "number": number})
    request = read["data"]["repository"]["pullRequest"]
    found = {"find": ask(host, "find", {**place, "branch": request["headRefName"]}), "read": read}
    page = ((request["statusCheckRollup"] or {}).get("contexts") or {}).get("pageInfo") or {}
    if page.get("hasNextPage"):
        found["checks"] = ask(host, "checks", {**place, "number": number, "after": page["endCursor"]})
    cleaner = Cleaner(args[0])
    os.makedirs(out, exist_ok=True)
    for kind, answer in found.items():
        with open(os.path.join(out, f"{kind}.json"), "w") as file:
            json.dump(cleaner.clean(answer), file, indent=1)
            file.write("\n")
        print(os.path.join(out, f"{kind}.json"))


main()
