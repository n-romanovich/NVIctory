#!/usr/bin/env python3
"""Scan compute shaders from a frame capture (`events.txt`) for Wave32 risk."""

import argparse
import collections
import concurrent.futures
import os
import re
import subprocess
import sys


def parse_compute_hashes(events_path: str) -> collections.Counter:
    pat = re.compile(r"\[compute ([0-9a-f]{16})\]")
    counts: collections.Counter = collections.Counter()
    with open(events_path, encoding="utf-8", errors="replace") as f:
        for line in f:
            for m in pat.finditer(line):
                counts[m.group(1)] += 1
    return counts


def classify(victory_exe: str, shaders_path: str, shader_hash: str, count: int):
    env = dict(os.environ, VICTORY_HOST_MAX_WAVE="32", VICTORY_WAVE_WHY="1", VICTORY_TRANSLATE_ONLY=shader_hash)
    res = subprocess.run(
        [victory_exe, "translate", shaders_path, "--jobs", "1"],
        env=env,
        capture_output=True,
        text=True,
        errors="replace",
    )
    txt = res.stdout + "\n" + res.stderr
    lines = [l.strip() for l in txt.splitlines() if "WAVE64-" in l or "APPROXIMATE" in l or "relaxed" in l]
    ok = [l for l in lines if "wave Some(32)" in l or "wave None" in l]
    final = ok[-1] if ok else (lines[-1] if lines else "clean")
    if "APPROXIMATE" in final:
        risk = "HIGH (APPROX)"
    elif "relaxed" in final:
        risk = "HIGH (RELAXED)"
    elif "wave-wide branches (last)" in final:
        risk = "MED (WIDE-LAST)"
    elif "wave-wide branches (acyclic)" in final:
        risk = "LOW (WIDE-ACYCLIC)"
    elif lines:
        risk = "LOW (RETRY)"
    else:
        risk = "CLEAN"
    return shader_hash, count, risk, final


def main() -> int:
    ap = argparse.ArgumentParser(description="Audit frame compute shaders for Wave32 lowering risks.")
    ap.add_argument("--events", required=True, help="Path to captured events.txt")
    ap.add_argument("--shaders", required=True, help="Path to game shaders.rpf or shader directory")
    ap.add_argument("--victory", default=os.path.join("target", "perf", "victory.exe"), help="Path to victory.exe")
    ap.add_argument("--jobs", type=int, default=6, help="Parallel worker processes")
    ap.add_argument("--out", default="", help="Optional Markdown output file")
    args = ap.parse_args()

    counts = parse_compute_hashes(args.events)
    if not counts:
        print("No compute hashes found in events file.", file=sys.stderr)
        return 1

    rows = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        futs = [pool.submit(classify, args.victory, args.shaders, h, n) for h, n in counts.items()]
        for fut in concurrent.futures.as_completed(futs):
            rows.append(fut.result())

    order = {"HIGH (APPROX)": 0, "HIGH (RELAXED)": 1, "MED (WIDE-LAST)": 2, "LOW (WIDE-ACYCLIC)": 3, "LOW (RETRY)": 4, "CLEAN": 5}
    rows.sort(key=lambda r: (order.get(r[2], 9), -r[1], r[0]))

    summary = collections.Counter(r[2] for r in rows)
    out_lines = [f"# NVIctory Shader Risk Audit ({len(rows)} compute shaders)", ""]
    for k, v in sorted(summary.items(), key=lambda kv: order.get(kv[0], 9)):
        out_lines.append(f"- **{k}**: {v}")
    out_lines += ["", "| Hash | Dispatches | Risk | Translation Path |", "|---|---:|---|---|"]
    for h, n, risk, path in rows:
        if risk != "CLEAN":
            out_lines.append(f"| `{h}` | {n} | {risk} | `{path}` |")

    text = "\n".join(out_lines)
    print(text)
    if args.out:
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(text + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
