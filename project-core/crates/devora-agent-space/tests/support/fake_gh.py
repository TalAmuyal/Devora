#!/usr/bin/env python3
"""A `gh` for tests of the pull request subscription: `gh api -i [-H 'If-None-Match: <etag>'] <path>` answered, as
GitHub would answer it, from `github.json` beside this script, which a test replaces whenever it likes (`set_github`):

    {"user": "agent", "pull": {...}, "comments": [...], "reviews": [...], "review_comments": [...],
     "checks": [...], "workflows": [...], "statuses": [...], "fail": null}

The pull request is `o/r#7`. `fail`, when set, is the status every request is answered with. `user` is the login of
`gh`'s own; a request made with `GH_TOKEN` is that token's, `tokens[GH_TOKEN]`. Each request is appended to `asked.log`
beside it: the path, whether it was conditional, and its token.
A poll reads the pull request first, so that read takes a copy of `github.json` that the rest of the poll is answered
from: a test's change lands between two polls, never inside one, where it would split one change across two polls (the
new comments with the old head, and the push in the next poll's batch)."""
import hashlib
import json
import os
import pathlib
import sys

here = pathlib.Path(__file__).resolve().parent
args = sys.argv[1:]
etag = None
if "-H" in args:
    header = args[args.index("-H") + 1]
    etag = header.split(":", 1)[1].strip()
path = args[-1]
with open(here / "asked.log", "a") as log:
    log.write(json.dumps({"path": path, "conditional": etag is not None, "token": os.environ.get("GH_TOKEN")}) + "\n")
base, _, query = path.partition("?")
polled = here / "github.poll.json"
if base == "repos/o/r/pulls/7":
    polled.write_text((here / "github.json").read_text())
world = json.loads((polled if base != "user" and polled.exists() else here / "github.json").read_text())


def answer(status, body, headers=()):
    reason = {200: "OK", 304: "Not Modified", 404: "Not Found"}.get(status, "Error")
    sys.stdout.write(f"HTTP/2.0 {status} {reason}\n")
    for name, value in headers:
        sys.stdout.write(f"{name}: {value}\r\n")
    sys.stdout.write("\r\n")
    if body is not None:
        sys.stdout.write(json.dumps(body))
    # As gh does: anything but a 2xx exits 1.
    sys.exit(0 if 200 <= status < 300 else 1)


if world.get("fail"):
    answer(world["fail"], {"message": "Server Error"})
params = dict(pair.split("=", 1) for pair in query.split("&") if "=" in pair)
head = world["pull"]["head"]["sha"]


def listed(items):
    since = params.get("since")
    return [item for item in items if since is None or item["updated_at"] >= since]


routes = {
    "user": (lambda: {"login": login}) if (login := world.get("tokens", {}).get(os.environ["GH_TOKEN"])
                                             if "GH_TOKEN" in os.environ else world.get("user")) else None,
    "repos/o/r/pulls/7": lambda: world["pull"],
    "repos/o/r/issues/7/comments": lambda: listed(world.get("comments", [])),
    "repos/o/r/pulls/7/reviews": lambda: listed(world.get("reviews", [])),
    "repos/o/r/pulls/7/comments": lambda: listed(world.get("review_comments", [])),
    f"repos/o/r/commits/{head}/check-runs": lambda: {"check_runs": world.get("checks", [])},
    f"repos/o/r/commits/{head}/status": lambda: {"statuses": world.get("statuses", [])},
    "repos/o/r/actions/runs": lambda: {"workflow_runs": world.get("workflows", []) if params.get("head_sha") == head else []},
}
# Another commit, as the head was before a push: it has nothing of CI here.
parts = base.split("/")
if len(parts) == 6 and parts[:4] == ["repos", "o", "r", "commits"] and parts[4] != head:
    routes[base] = lambda: {"check-runs": {"check_runs": []}, "status": {"statuses": []}}.get(parts[5])
route = routes.get(base)
if route is None:
    answer(404, {"message": "Not Found"})
body = route()
tag = '"' + hashlib.sha256(json.dumps(body, sort_keys=True).encode()).hexdigest()[:16] + '"'
if etag == tag:
    answer(304, None, [("Etag", tag)])
answer(200, body, [("Etag", tag), ("X-Ratelimit-Limit", "5000"), ("X-Ratelimit-Remaining", "4999"),
                   ("X-Ratelimit-Reset", "1900000000")])
