#!/usr/bin/env python3
"""Run impact analysis against real commits from repotrim's own git history.

This is a small real-world regression benchmark (not a large corpus). It clones
the local repository into a temp directory, checks out each target commit, runs
`repotrim --impact --base <base> --json`, and compares the reported risks with
manually reviewed expected labels.
"""

import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

REPO = pathlib.Path(__file__).resolve().parent.parent
BINARY = REPO / "target" / "debug" / "repotrim"

CASES = [
    {
        "name": "job016-repo-api-additions",
        "base": "a1dd053",
        "target": "121083e",
        "expected": set(),  # API additions only, no removals/signature changes
    },
    {
        "name": "language-support-enum-variants",
        "base": "a1dd053",
        "target": "9149742",
        "expected": {
            ("src/language.rs", "Language", "public_signature_changed"),
        },
    },
    {
        "name": "impact-hardening-public-types",
        "base": "b16955c",
        "target": "b4b6337",
        "expected": {
            ("src/impact/mod.rs", "ImpactOptions", "public_signature_changed"),
            ("src/impact/mod.rs", "ImpactReport", "public_signature_changed"),
            ("src/impact/mod.rs", "Risk", "public_signature_changed"),
            ("src/impact/mod.rs", "RiskKind", "public_signature_changed"),
        },
    },
]


def run_case(case):
    tmp = tempfile.mkdtemp(prefix="repotrim-real-bench-")
    try:
        subprocess.run(
            ["git", "clone", "-q", str(REPO), tmp],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        subprocess.run(
            ["git", "checkout", "-q", case["target"]],
            cwd=tmp,
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        result = subprocess.run(
            [
                str(BINARY),
                "--repo",
                tmp,
                "--impact",
                "--base",
                case["base"],
                "--json",
            ],
            cwd=tmp,
            check=True,
            capture_output=True,
            text=True,
        )
        ledger = json.loads(result.stdout)
        actual = {
            (risk["path"], risk["symbol"], risk["kind"])
            for risk in ledger["impact"]["risks"]
        }
        expected = case["expected"]
        tp = len(actual & expected)
        fp = len(actual - expected)
        fn = len(expected - actual)
        precision = 1.0 if not actual else tp / len(actual)
        recall = 1.0 if not expected else tp / len(expected)
        print(
            f"REALBENCH {case['name']:<34} expected={len(expected)} actual={len(actual)} "
            f"tp={tp} fp={fp} fn={fn} precision={precision:.3f} recall={recall:.3f}"
        )
        if fp or fn:
            print("  EXPECTED:", sorted(expected))
            print("  ACTUAL:  ", sorted(actual))
        return tp, fp, fn
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    if not BINARY.is_file():
        print(f"binary not found: {BINARY}; run cargo build first", file=sys.stderr)
        return 2
    tp = fp = fn = 0
    for case in CASES:
        c_tp, c_fp, c_fn = run_case(case)
        tp += c_tp
        fp += c_fp
        fn += c_fn
    actual_total = tp + fp
    expected_total = tp + fn
    precision = 1.0 if actual_total == 0 else tp / actual_total
    recall = 1.0 if expected_total == 0 else tp / expected_total
    print(
        f"REALBENCH TOTAL cases={len(CASES)} tp={tp} fp={fp} fn={fn} "
        f"precision={precision:.4f} recall={recall:.4f}"
    )
    return 0 if fp == 0 and fn == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
