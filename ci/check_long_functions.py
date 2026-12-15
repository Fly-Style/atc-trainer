"""Compare the long functions that Clippy reports with the baseline file.

Usage:
    cargo clippy --workspace --lib --bins --all-features --locked --message-format=json -- -W clippy::too_many_lines \\
        | python3 ci/check_long_functions.py ci/long-functions.txt [--write]

Baseline line format: <lines> <path>::<function>
"""

import json
import pathlib
import re
import sys

LINT = "clippy::too_many_lines"
COUNT = re.compile(r"\((\d+)/\d+\)")
NAME = re.compile(r"\bfn\s+(\w+)")


def found(stream):
    out = {}
    for line in stream:
        if not line.startswith("{"):
            continue
        msg = json.loads(line).get("message") or {}
        if not isinstance(msg, dict) or (msg.get("code") or {}).get("code") != LINT:
            continue
        span = next(s for s in msg["spans"] if s["is_primary"])
        name = next((m[1] for t in span["text"] if (m := NAME.search(t["text"]))), None)
        if name is None:
            raise ValueError(f"Could not parse function name from span: {span!r}")
        count_match = COUNT.search(msg["message"])
        if count_match is None:
            raise ValueError(f"Could not parse line count from message: {msg['message']!r}")
        file_name = span["file_name"].replace("\\", "/")
        key = f"{file_name}::{name}"
        out[key] = max(out.get(key, 0), int(count_match[1]))
    return out


def main():
    if len(sys.argv) < 2:
        print("Usage: check_long_functions.py BASELINE [--write]", file=sys.stderr)
        return 2
    path = pathlib.Path(sys.argv[1])
    now = found(sys.stdin)
    if "--write" in sys.argv[2:]:
        path.write_text("".join(f"{n} {k}\n" for k, n in sorted(now.items())))
        return 0
    old = {
        k: int(n)
        for n, k in (
            line.strip().split(" ", 1)
            for line in path.read_text().splitlines()
            if line.strip()
        )
    }
    bad = [f"{k}: {old.get(k, 'new')} -> {n}" for k, n in sorted(now.items()) if n > old.get(k, 0)]
    stale = [k for k, n in sorted(old.items()) if now.get(k, 0) < n]
    for entry in bad:
        print(f"LONGER {entry}")
    for key in stale:
        print(f"SHORTER {key}: lower the baseline to {now.get(key, 'nothing')}")
    return 1 if bad or stale else 0


if __name__ == "__main__":
    sys.exit(main())
