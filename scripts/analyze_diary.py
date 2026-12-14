#!/usr/bin/env python3
"""FrameHub Usage Diary Analyzer (Argus-style review loop).

Pulls GET /api/usage/events with a scoped read-only `fhdy_...` bearer token
(or reads a downloaded JSON export) and summarizes:
  1. Where time goes (pages by total/median dwell time & visit count)
  2. Repeated bounces (returning to the same screen >= 3x within 60s)
  3. Action failures & slow spots (>3s)
  4. Visible UI errors grouped by exact message + count
  5. User notes mapped to screens & viewports

Usage:
  python3 scripts/analyze_diary.py --file framehub-diary-2026-12-14.json
  python3 scripts/analyze_diary.py --url https://your-host/api/usage/events --token fhdy_...
"""

from __future__ import annotations

import argparse
import collections
import datetime as dt
import json
import statistics
import sys
import urllib.request


def load_events(args: argparse.Namespace) -> list[dict]:
    if args.file:
        with open(args.file, encoding="utf-8") as fh:
            data = json.load(fh)
    elif args.url and args.token:
        sep = "&" if "?" in args.url else "?"
        url = f"{args.url}{sep}since={args.since}&limit=20000"
        req = urllib.request.Request(
            url,
            headers={
                "Authorization": f"Bearer {args.token}",
                "User-Agent": "framehub-diary-analyzer/1.0",
            },
        )
        with urllib.request.urlopen(req, timeout=15) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    else:
        sys.exit("Pass either --file <path.json> OR both --url <events-url> and --token <fhdy_...>")
    return data.get("events", data if isinstance(data, list) else [])


def summarize(events: list[dict]) -> str:
    events = sorted(events, key=lambda e: e.get("at", 0))
    lines = [f"# FrameHub Usage Diary Analysis ({dt.date.today().isoformat()})", ""]
    lines.append(f"- **Total events analyzed:** {len(events)}")

    # 1. Where time goes
    dwell_by_page: dict[str, list[int]] = collections.defaultdict(list)
    for e in events:
        if e.get("kind") == "page" and e.get("ms") is not None:
            dwell_by_page[e.get("page") or "unknown"].append(int(e["ms"]))

    lines.append("\n## 1. Where Time Goes")
    if not dwell_by_page:
        lines.append("_No page dwell events recorded yet._")
    else:
        ranked = sorted(dwell_by_page.items(), key=lambda kv: sum(kv[1]), reverse=True)
        for page, samples in ranked[:15]:
            tot_s = sum(samples) / 1000.0
            med_s = statistics.median(samples) / 1000.0
            lines.append(f"- `{page}`: **{len(samples)} visits**, total {tot_s:.1f}s, median {med_s:.1f}s")

    # 2. Repeated bounces (same screen >= 3 times within 60s)
    page_times: dict[str, list[float]] = collections.defaultdict(list)
    for e in events:
        if e.get("kind") == "page":
            page_times[e.get("page") or "unknown"].append(float(e.get("at", 0)))
    bounces = []
    for page, ts_list in page_times.items():
        max_win = 0
        for i, t0 in enumerate(ts_list):
            cnt = sum(1 for t in ts_list[i:] if t - t0 <= 60.0)
            if cnt > max_win:
                max_win = cnt
        if max_win >= 3:
            bounces.append((max_win, page))
    lines.append("\n## 2. Repeated Bounces (>= 3 visits within 60s)")
    if not bounces:
        lines.append("_No rapid screen bouncing detected._")
    else:
        for cnt, page in sorted(bounces, reverse=True):
            lines.append(f"- `{page}`: peaked at **{cnt} visits/min**")

    # 3. Action failures & slow spots (>3s)
    action_stats: dict[str, list[tuple[int, int]]] = collections.defaultdict(list)
    for e in events:
        if e.get("kind") == "action":
            code = int(e["outcome"]) if str(e.get("outcome", "")).isdigit() else 0
            ms = int(e["ms"]) if e.get("ms") is not None else 0
            action_stats[e.get("name") or "unknown"].append((code, ms))
    lines.append("\n## 3. Action Failures & Slow Spots (>3s)")
    if not action_stats:
        lines.append("_No mutating actions recorded yet._")
    else:
        for name, items in sorted(action_stats.items(), key=lambda kv: sum(1 for c, _ in kv[1] if c >= 400), reverse=True):
            errs = sum(1 for c, _ in items if c >= 400)
            slow = sum(1 for _, m in items if m >= 3000)
            max_ms = max(m for _, m in items)
            if errs or slow:
                lines.append(f"- `{name}`: **{errs}/{len(items)} errors**, {slow} slow (>3s), max {max_ms}ms")

    # 4. Visible UI errors grouped by exact message
    err_counts = collections.Counter()
    for e in events:
        if e.get("kind") == "error":
            err_counts[(e.get("page") or "app", e.get("detail") or e.get("name") or "(empty)")] += 1
    lines.append("\n## 4. Visible UI Errors")
    if not err_counts:
        lines.append("_No UI errors recorded._")
    else:
        for (page, msg), cnt in err_counts.most_common(25):
            lines.append(f"- **({cnt}x)** `[{page}]` {msg}")

    # 5. User notes mapped to screens
    notes = [e for e in events if e.get("kind") == "note"]
    lines.append("\n## 5. User Notes (Untrusted Field Text)")
    if not notes:
        lines.append("_No notes recorded._")
    else:
        for n in notes:
            ts = dt.datetime.fromtimestamp(float(n.get("at", 0)), tz=dt.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
            lines.append(f"- `{ts}` **[{n.get('page') or 'app'}]** ({n.get('name') or ''}): {n.get('detail') or ''}")

    return "\n".join(lines)


def main() -> None:
    p = argparse.ArgumentParser(description="Analyze FrameHub Usage Diary events")
    p.add_argument("--file", help="Path to downloaded framehub-diary-*.json")
    p.add_argument("--url", help="GET /api/usage/events URL")
    p.add_argument("--token", help="Scoped fhdy_... read-only Bearer token")
    p.add_argument("--since", type=float, default=0.0, help="Unix timestamp filter")
    args = p.parse_args()
    events = load_events(args)
    print(summarize(events))


if __name__ == "__main__":
    main()
