#!/usr/bin/env python3
"""Legacy Worker deployment is disabled. Keep only the offline route and response checks."""
from __future__ import annotations

import json
import re
import sys
from collections.abc import Callable, Mapping
from dataclasses import dataclass

sys.dont_write_bytecode = True

OK, REFUSED, FAILED, ROLLED_BACK, BROKEN, USAGE = 0, 1, 2, 3, 4, 64
# An error nothing expected maps to what production had been through when it happened.
UNEXPECTED = {"untouched": "refused", "migrated": "failed", "deployed": "rollback_failed"}
STATUS_EXIT = {"deployed": OK, "not_changed": OK, "planned": OK, "refused": REFUSED, "failed": FAILED,
               "rolled_back": ROLLED_BACK, "rollback_failed": BROKEN}
SHA = re.compile(r"^[0-9a-f]{40}$")
# Each deploy names its commit in the version message, so the next run (and a dry run) can diff from what is live.
MESSAGE = "release {sha}"
LIVE_SHA = re.compile(r"\brelease ([0-9a-f]{40})\b")

# (status, headers, body) -> what is wrong with the answer, or None.
Check = Callable[[int, Mapping[str, str], bytes], "str | None"]


def health(status, _headers, body):
    return None if status == 200 and b'"ok":true' in body.replace(b" ", b"") else f"{status} {body[:80]!r}"


def discord_authorize(status, headers, _body):
    where = headers.get("Location", "")
    return None if status == 302 and where.startswith("https://discord.com/oauth2/authorize") else f"{status} {where}"


def json_out(text):
    """wrangler's --json output; a banner line before it is skipped."""
    start = min((i for i in (text.find("{"), text.find("[")) if i >= 0), default=-1)
    if start < 0:
        raise ValueError("no JSON in wrangler's output")
    return json.loads(text[start:])


# ---- cloud routes ----------------------------------------------------------------------------------------------

ROUTE = re.compile(r'\[\s*"(GET|POST|PUT|PATCH|DELETE|OPTIONS)",\s*(?:/(.+?)/|new RegExp\(`(.+?)`\)),')
ID = "([A-Za-z0-9_-]{1,64})"
# cloud/src/index.ts answers a path no route matches with this message, so a handler's own 404 isn't taken for it.
NO_ROUTE = b"no such route"


def routes(index_ts):
    """[(method, pattern source)] from cloud/src/index.ts's routes table, in order."""
    return [(m[1], m[2] if m[2] is not None else m[3]) for m in ROUTE.finditer(index_ts)]


def probe_path(source):
    """A concrete path the route's pattern matches (its parameters filled with "probe"), or None."""
    p = source.replace("${ID}", "probe")
    while True:  # optional groups, innermost first, are left out
        q = re.sub(r"\(\?:[^()]*\)\?", "", p)
        if q == p:
            break
        p = q
    p = re.sub(r"\(\?:([^()|]*)(?:\|[^()]*)?\)", r"\1", p)  # an alternation takes its first branch
    p = re.sub(r"\([^()]*\)", "probe", p)
    p = re.sub(r"\[[^\]]*\][+*]", "probe", p)
    p = re.sub(r"\\(.)", r"\1", p).removeprefix("^").removesuffix("$")
    pattern = source.replace("${ID}", ID).replace("\\/", "/")
    try:
        return p if re.fullmatch(pattern, p) else None
    except re.error:
        return None


@dataclass
class Probe:
    method: str
    path: str
    new: bool = False
    check: Check | None = None  # a fixed check; route probes compare with before instead
    before: int | None = None
    after: int | None = None
    problem: str | None = None


def judge(p, status, headers, body):
    """What is wrong with this answer, or None."""
    if p.check:
        return p.check(status, headers, body)
    if status == 0:
        return "no answer"
    if p.new:
        if status == 404 and NO_ROUTE in body:
            return "404: the new route is missing"
        return f"{status}" if status >= 500 else None
    if status >= 500 and (p.before or 0) < 500:
        return f"{status}, was {p.before}"
    if status == 404 and p.before != 404:
        return f"404, was {p.before}"
    return None


def main(argv=None):
    print("Nimbus refuses legacy Worker deployments. No production target is configured.", file=sys.stderr)
    return REFUSED


if __name__ == "__main__":
    sys.exit(main())
