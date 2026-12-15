"""`python -m voice_agent.sim [scripts-folder]`: run every scripted caller and print a report.

Needs the API running (API_BASE_URL) and DATABASE_URL for the independent price
oracle. `make sim` sets both up on a fresh, throwaway database.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import statistics
import sys
from collections import defaultdict
from pathlib import Path
from uuid import UUID

from voice_agent.config import Settings
from voice_agent.sim.oracle import PriceOracle
from voice_agent.sim.runner import RecordingApi, Result, Sim
from voice_agent.sim.script import load_scripts

DEFAULT_FOLDER = Path(__file__).resolve().parents[5] / "tests" / "sim-calls"


def pct(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    k = max(0, min(len(ordered) - 1, round(p / 100 * (len(ordered) - 1))))
    return ordered[k]


def build_report(
    results: list[Result], min_pass_rate: float, verbose: bool = False
) -> tuple[str, dict[str, object], bool]:
    total = len(results)
    passed = sum(1 for r in results if r.passed)
    money = [m for r in results for m in r.money_errors]
    server = sum(r.server_errors for r in results)
    rate = passed / total if total else 0.0
    by_cat: dict[str, list[Result]] = defaultdict(list)
    for r in results:
        by_cat[r.script.category].append(r)
    api_ms = [c.ms for r in results for c in r.calls]
    turn_ms = [t for r in results for t in r.turn_ms]
    by_endpoint: dict[str, list[float]] = defaultdict(list)
    for r in results:
        for c in r.calls:
            by_endpoint[c.endpoint].append(c.ms)
    asked = sum(r.asked_to_confirm for r in results)

    out: list[str] = []
    out.append("Voxen simulated calls")
    out.append("=" * 60)
    out.append(f"Scripts:            {total}")
    out.append(f"Passed:             {passed} ({rate:.1%})")
    out.append(f"Wrong prices/totals: {len(money)}  (must be 0)")
    out.append(f"API errors (5xx):   {server}")
    out.append(f"Agent had to ask 'did you mean': {asked} times")
    out.append("")
    out.append("By category")
    for cat in sorted(by_cat):
        rs = by_cat[cat]
        ok = sum(1 for r in rs if r.passed)
        out.append(f"  {cat:<22} {ok:>3}/{len(rs):<3} {ok / len(rs):.0%}")
    out.append("")
    out.append("Latency (ms)            p50     p95     max     n")
    out.append(
        f"  agent turn (tools) {statistics.median(turn_ms) if turn_ms else 0:7.1f} "
        f"{pct(turn_ms, 95):7.1f} {max(turn_ms, default=0):7.1f} {len(turn_ms):5d}"
    )
    out.append(
        f"  API request        {statistics.median(api_ms) if api_ms else 0:7.1f} "
        f"{pct(api_ms, 95):7.1f} {max(api_ms, default=0):7.1f} {len(api_ms):5d}"
    )
    for ep in sorted(by_endpoint):
        v = by_endpoint[ep]
        out.append(f"    {ep:<44.44} {statistics.median(v):6.1f} {pct(v, 95):7.1f} {max(v):7.1f}")
    out.append("  (Speech and LLM time is not included: text mode only.)")
    failed = [r for r in results if not r.passed]
    if failed:
        out.append("")
        out.append(f"Failures ({len(failed)})")
        for r in failed:
            reasons = (
                r.money_errors + r.failures + ([f"{r.server_errors} API errors"] if r.server_errors else [])
            )
            out.append(f"  {r.script.id}: " + "; ".join(reasons))
            if verbose:
                out.extend("      " + t for t in r.transcript)
    ok = not money and server == 0 and rate >= min_pass_rate
    out.append("")
    out.append(
        "RESULT: "
        + ("PASS" if ok else "FAIL")
        + f" (needs 0 wrong prices, 0 API errors, pass rate >= {min_pass_rate:.0%})"
    )
    data: dict[str, object] = {
        "total": total,
        "passed": passed,
        "pass_rate": rate,
        "wrong_money": money,
        "server_errors": server,
        "latency_ms": {
            "turn_p50": statistics.median(turn_ms) if turn_ms else 0,
            "turn_p95": pct(turn_ms, 95),
            "api_p50": statistics.median(api_ms) if api_ms else 0,
            "api_p95": pct(api_ms, 95),
        },
        "failures": {r.script.id: r.money_errors + r.failures for r in failed},
    }
    return "\n".join(out), data, ok


async def run_all(folder: Path, only: str | None) -> list[Result]:
    s = Settings()
    scripts = [x for x in load_scripts(folder) if only is None or x.id.startswith(only) or x.category == only]
    db = os.environ.get("DATABASE_URL", "postgres://voxen:voxen@localhost:5432/voxen")
    probe = RecordingApi(s.api_base_url, s.agent_service_token)
    start = await probe.start_call(s.default_dialled_number, None)
    await probe.end_call(str(start["call_id"]), "abandoned", "sim probe")
    await probe.aclose()
    oracle = PriceOracle(db, UUID(str(start["supplier_id"])))
    results: list[Result] = []
    try:
        # One at a time: a caller's order history changes how later searches rank.
        for script in scripts:
            api = RecordingApi(s.api_base_url, s.agent_service_token)
            try:
                results.append(await Sim(script, api, oracle, s.default_dialled_number).run())
            finally:
                await api.aclose()
    finally:
        oracle.close()
    return results


def main() -> None:
    ap = argparse.ArgumentParser(description="Run Voxen's simulated callers")
    ap.add_argument("folder", nargs="?", type=Path, default=DEFAULT_FOLDER)
    ap.add_argument("--only", help="run one category, or ids starting with this")
    ap.add_argument("--json", type=Path, help="also write the report as JSON here")
    ap.add_argument("--verbose", action="store_true", help="print what was said in failed calls")
    ap.add_argument("--min-pass-rate", type=float, default=0.95)
    args = ap.parse_args()
    results = asyncio.run(run_all(args.folder, args.only))
    text, data, ok = build_report(results, args.min_pass_rate, args.verbose)
    print(text)
    if args.json:
        args.json.write_text(json.dumps(data, indent=2), encoding="utf-8")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
