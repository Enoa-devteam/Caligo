#!/usr/bin/env python3
"""Summarize the N6a @/reply read-only shape probe.

Reads only bounded `receive_segment_shape` report lines and the N5 soak summary.
It never opens a chat database and never writes message content.
"""

from __future__ import annotations

import argparse
import ast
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


def parse_detail(detail: str):
    if not isinstance(detail, str):
        return None
    text = detail.strip()
    for candidate in (text, text.replace("'", '"')):
        try:
            value = json.loads(candidate)
            if isinstance(value, dict):
                return value
        except json.JSONDecodeError:
            pass
    try:
        value = ast.literal_eval(text)
        if isinstance(value, dict):
            return value
    except (ValueError, SyntaxError):
        pass
    return None


def shape_key(shape: dict) -> str:
    return json.dumps(shape, sort_keys=True, ensure_ascii=False)


def main() -> int:
    parser = argparse.ArgumentParser(description="Summarize N6a @/reply shape probe")
    parser.add_argument("--pack", required=True, help="probe pack directory")
    parser.add_argument("--out", help="output JSON path (defaults to <pack>/probe-summary.json)")
    args = parser.parse_args()

    pack = Path(args.pack).resolve()
    report = pack / "entry.private.jsonl"
    shapes: list[dict] = []
    seen: set[str] = set()
    stage_lines = 0
    parse_failures = 0

    if report.exists():
        for line in report.read_text(encoding="utf-8", errors="replace").splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                parse_failures += 1
                continue
            if row.get("stage") != "receive_segment_shape":
                continue
            stage_lines += 1
            detail = parse_detail(row.get("detail", ""))
            if not detail:
                parse_failures += 1
                continue
            for shape in detail.get("segment_shapes", []):
                if not isinstance(shape, dict):
                    continue
                key = shape_key(shape)
                if key not in seen:
                    seen.add(key)
                    shapes.append(shape)

    at_seen = any(shape.get("at_count", 0) > 0 for shape in shapes)
    reply_seen = any(shape.get("reply_present") is True for shape in shapes)
    if at_seen and reply_seen:
        result = "captured_at_and_reply"
    elif at_seen:
        result = "captured_at_only"
    elif reply_seen:
        result = "captured_reply_only"
    else:
        result = "not_observed"

    soak = read_json(pack / "soak-summary.json") or {}
    state = read_json(pack / "state.private.json") or {}
    auth = read_json(pack / "authorization.private.json") or {}
    login_confirmed = soak.get("attach_login_ok") is True
    operator_authorized = auth.get("authorized") is True
    attribution = "unverified"
    warning = None
    if not login_confirmed:
        warning = ("get_login_info did not confirm the designated account; the captured "
                   "shapes are opportunistic traffic in the probe window and cannot be "
                   "treated as controlled @/reply field evidence.")
    elif operator_authorized:
        attribution = "operator_authorized"
    summary = {
        "schema": "caligo/n6a-shape-probe-summary/1",
        "issue": 17,
        "work_block": "N6a @/reply",
        "generated_utc": utcnow(),
        "pack": str(pack),
        "pid": state.get("pid"),
        "created": state.get("created"),
        "account": state.get("account"),
        "source_head": state.get("source_head"),
        "build": state.get("build"),
        "entry_report": str(report),
        "entry_report_present": report.exists(),
        "segment_stage_lines": stage_lines,
        "parse_failures": parse_failures,
        "shape_count": len(shapes),
        "at_seen": at_seen,
        "reply_seen": reply_seen,
        "result": result,
        "login_confirmed": login_confirmed,
        "operator_authorized": operator_authorized,
        "attribution": attribution,
        "warning": warning,
        "capability_acceptance": False,
        "note": "Shape evidence only. @/reply send, rendering and receipt correlation remain unaccepted until a separate field sample proves them.",
        "shapes": shapes,
        "soak": {
            "overall": soak.get("overall"),
            "fatal": soak.get("fatal"),
            "stop": soak.get("stop"),
            "bridge_final": soak.get("bridge_final"),
            "journal_final": soak.get("journal_final"),
        },
    }

    out = Path(args.out) if args.out else pack / "probe-summary.json"
    out.write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: summary[key] for key in
                      ("result", "at_seen", "reply_seen", "shape_count", "segment_stage_lines",
                       "login_confirmed", "attribution", "soak")}, ensure_ascii=False))
    print(f"summary={out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
