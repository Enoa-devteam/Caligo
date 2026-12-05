#!/usr/bin/env python3
"""Summarize inbound @/reply persistence for the N6a validation run.

Reads the MessageStore journal only. It reports segment types and local
message IDs; it never writes text, native IDs, UIDs or peer identifiers.
"""

from __future__ import annotations

import argparse
import collections
import datetime as dt
import json
from pathlib import Path


def utcnow() -> str:
    return dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")


def read_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def main() -> int:
    parser = argparse.ArgumentParser(description="Summarize inbound @/reply MessageStore entries")
    parser.add_argument("--pack", required=True, help="probe pack directory")
    parser.add_argument("--out", help="output JSON path (defaults to <pack>/inbound-summary.json)")
    args = parser.parse_args()

    pack = Path(args.pack).resolve()
    store = pack / "field" / "journal.messages.jsonl"
    lines = 0
    rich = 0
    at_messages = 0
    reply_messages = 0
    segment_types: collections.Counter[str] = collections.Counter()
    message_ids: list[int] = []
    parse_failures = 0

    if store.exists():
        for line in store.read_text(encoding="utf-8", errors="replace").splitlines():
            line = line.strip()
            if not line:
                continue
            lines += 1
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                parse_failures += 1
                continue
            message = row.get("message")
            if not isinstance(message, dict):
                parse_failures += 1
                continue
            body = message.get("message")
            if not isinstance(body, list):
                continue
            types = [segment.get("type") for segment in body if isinstance(segment, dict)]
            if not types:
                continue
            segment_types.update(types)
            has_at = "at" in types
            has_reply = "reply" in types
            if not has_at and not has_reply:
                continue
            rich += 1
            at_messages += int(has_at)
            reply_messages += int(has_reply)
            message_id = message.get("message_id")
            if isinstance(message_id, int) and 0 < message_id <= 2_147_483_647:
                message_ids.append(message_id)

    if at_messages and reply_messages:
        result = "captured_at_and_reply"
    elif at_messages:
        result = "captured_at_only"
    elif reply_messages:
        result = "captured_reply_only"
    else:
        result = "not_observed"

    soak = read_json(pack / "soak-summary.json") or {}
    summary = {
        "schema": "caligo/n6a-inbound-summary/1",
        "issue": 17,
        "work_block": "N6a inbound @/reply",
        "generated_utc": utcnow(),
        "pack": str(pack),
        "store": str(store),
        "store_present": store.exists(),
        "store_lines": lines,
        "parse_failures": parse_failures,
        "rich_messages": rich,
        "at_messages": at_messages,
        "reply_messages": reply_messages,
        "segment_types": dict(sorted(segment_types.items())),
        "message_ids": sorted(set(message_ids))[:32],
        "result": result,
        "login_confirmed": soak.get("attach_login_ok") is True,
        "soak_overall": soak.get("overall"),
        "note": "MessageStore evidence only. Event JSON, get_msg transport and real client rendering are not proven by this summary.",
    }
    out = Path(args.out) if args.out else pack / "inbound-summary.json"
    out.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: summary[key] for key in
                      ("result", "rich_messages", "at_messages", "reply_messages",
                       "message_ids", "login_confirmed", "soak_overall")}, ensure_ascii=False))
    print(f"summary={out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
