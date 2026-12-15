"""Runs one scripted caller through the real agent tools against a running API.

The simulated agent follows the same rules the LLM is told to follow in the
prompt: use a confident match, otherwise ask; hand off when a tool says so;
read the order back before submitting. The simulated caller answers the way a
real customer would (picks the option they meant, accepts a substitute if the
script says so).
"""

from __future__ import annotations

import re
import tempfile
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any
from uuid import UUID

from voice_agent.api_client import ApiClient, ApiError, Json
from voice_agent.sim.oracle import OracleLine, PriceOracle, format_rand, round_half_away
from voice_agent.sim.script import AskPrice, Change, Remove, Say, Script, Usual
from voice_agent.tools import CallState, CallTools

HANDOFF_RE = re.compile(r"call hand_off with reason (\w+)")
UUID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


@dataclass
class ApiCall:
    endpoint: str
    status: int
    ms: float


class RecordingApi(ApiClient):
    """ApiClient that times every request and keeps the last response per endpoint."""

    def __init__(self, base_url: str, token: str) -> None:
        super().__init__(base_url, token, timeout_s=10.0)
        self.calls: list[ApiCall] = []
        self.last: dict[str, Json] = {}

    async def _req(self, method: str, path: str, body: Json | None = None) -> Json:
        endpoint = f"{method} {UUID_RE.sub('{id}', path)}"
        t0 = time.perf_counter()
        try:
            data = await super()._req(method, path, body)
        except ApiError as e:
            self.calls.append(ApiCall(endpoint, e.status, (time.perf_counter() - t0) * 1000))
            raise
        self.calls.append(ApiCall(endpoint, 200, (time.perf_counter() - t0) * 1000))
        self.last[endpoint] = data
        return data


@dataclass
class Result:
    script: Script
    outcome: str = "no_order"
    hold_reason: str | None = None
    handoff_reason: str | None = None
    lines: list[tuple[str, int]] = field(default_factory=list[tuple[str, int]])
    failures: list[str] = field(default_factory=list[str])
    money_errors: list[str] = field(default_factory=list[str])
    server_errors: int = 0
    asked_to_confirm: int = 0
    calls: list[ApiCall] = field(default_factory=list[ApiCall])
    turn_ms: list[float] = field(default_factory=list[float])
    transcript: list[str] = field(default_factory=list[str])

    @property
    def passed(self) -> bool:
        return not self.failures and not self.money_errors and self.server_errors == 0


class Sim:
    def __init__(self, script: Script, api: RecordingApi, oracle: PriceOracle, dialled: str) -> None:
        self.s = script
        self.api = api
        self.oracle = oracle
        self.dialled = dialled
        self.r = Result(script)
        self._tmp = Path(tempfile.mkdtemp(prefix="voxen-sim-"))
        self.state = CallState(call_id="", from_e164=script.caller)
        self.tools = CallTools(api, self.state, fallback_folder=self._tmp)
        self.sku_by_id: dict[str, str] = {}

    async def _turn(self, coro: Any, caller: str = "") -> str:  # noqa: ANN401 - any awaitable tool call
        if caller:
            self.r.transcript.append(f"CALLER: {caller}")
        t0 = time.perf_counter()
        out = str(await coro)
        self.r.turn_ms.append((time.perf_counter() - t0) * 1000)
        self.r.transcript.append(f"  {coro.__qualname__.split('.')[-1]} -> " + out.replace("\n", " | "))
        return out

    async def _maybe_handoff(self, tool_text: str) -> bool:
        m = HANDOFF_RE.search(tool_text)
        if not m:
            return False
        await self._turn(self.tools.hand_off(m.group(1), "sim"))
        self.r.outcome = "handoff"
        self.r.handoff_reason = m.group(1)
        return True

    def _remember(self, matches: list[Json]) -> None:
        for m in matches:
            self.sku_by_id[str(m["product_id"])] = str(m["sku"])

    async def _find(self, say: str, want: str | None) -> str | None:
        """Searches like the agent does. Returns the product_id to use, or None."""
        text = await self._turn(self.tools.search_products(say), say)
        if await self._maybe_handoff(text):
            return None
        matches = self.state.last_matches
        self._remember(matches)
        if not matches:
            return None
        confident = "Not confident" not in text
        if confident:
            return str(matches[0]["product_id"])
        # The agent asks "did you mean ...?"; the caller picks the one they meant.
        self.r.asked_to_confirm += 1
        for m in matches:
            if want is not None and m["sku"] == want:
                return str(m["product_id"])
        text = await self._turn(self.tools.caller_did_not_confirm())
        await self._maybe_handoff(text)
        return None

    async def _say(self, step: Say) -> None:
        pid = await self._find(step.say, step.want)
        if pid is None and self.r.outcome != "handoff" and step.alt_say:
            pid = await self._find(step.alt_say, step.want)
        if pid is None:
            return
        res_text = await self._turn(self.tools.add_line(pid, step.qty, step.say))
        added = self.api.last.get("POST /agent/v1/orders/{id}/lines", {})
        self._check_line_price(added, pid, step.qty)
        if added.get("added") or not step.accept_substitute:
            return
        subs: list[Json] = list(added.get("substitutes", []))
        if not subs or "Substitute:" not in res_text:
            return
        sub_id = str(subs[0]["product_id"])
        await self._turn(self.tools.add_line(sub_id, step.qty, step.say, source="substitute"))
        self._check_line_price(self.api.last.get("POST /agent/v1/orders/{id}/lines", {}), sub_id, step.qty)

    def _check_line_price(self, res: Json, product_id: str, qty: int) -> None:
        if not res.get("added"):
            return
        expected = self.oracle.unit_price(UUID(product_id), qty, self._customer(), self.state.verified)
        got = int(res["unit_price_excl_vat_cents"])
        if got != expected:
            self.r.money_errors.append(f"add_line {product_id} x{qty}: unit {got} != oracle {expected}")
        if int(res["line_total_excl_vat_cents"]) != got * qty:
            self.r.money_errors.append(f"add_line {product_id}: line total != qty x unit")

    def _customer(self) -> UUID | None:
        c = self.state.customer_account_id
        return UUID(str(c)) if c else None

    async def _ask_price(self, step: AskPrice) -> None:
        pid = await self._find(step.ask_price, step.want)
        if pid is None:
            return
        await self._turn(self.tools.price_and_stock(pid))
        res = self.api.last.get("POST /agent/v1/products/{id}/availability", {})
        unit = self.oracle.unit_price(UUID(pid), 1, self._customer(), self.state.verified)
        vat = round_half_away(unit * 1500, 10_000) if self.oracle.vat_applicable(UUID(pid)) else 0
        if int(res.get("unit_price_incl_vat_cents", -1)) != unit + vat:
            self.r.money_errors.append(
                f"quoted price for {step.want}: {res.get('unit_price_incl_vat_cents')} != oracle {unit + vat}"
            )

    async def run(self) -> Result:
        try:
            await self._run()
        except ApiError as e:
            self.r.failures.append(f"API error {e.status}: {e.say}")
        finally:
            self.r.calls = self.api.calls
            self.r.server_errors = sum(1 for c in self.api.calls if c.status >= 500 or c.status == 0)
        self._score()
        return self.r

    async def _run(self) -> None:
        start = await self.api.start_call(self.dialled, self.s.caller)
        self.state.call_id = str(start["call_id"])
        who = await self.api.identify(self.state.call_id, self.s.caller)
        self.tools.apply_identity(who)
        if not who.get("found") and self.s.account_code:
            await self._turn(self.tools.identify_account(self.s.account_code))

        for step in self.s.steps:
            if self.r.outcome == "handoff":
                break
            if isinstance(step, Say):
                await self._say(step)
            elif isinstance(step, Change):
                await self._turn(self.tools.change_quantity(step.change_line, step.qty))
            elif isinstance(step, Remove):
                await self._turn(self.tools.remove_line(step.remove_line))
            elif isinstance(step, Usual):
                await self._turn(self.tools.get_usual_order())
                await self._turn(self.tools.add_usual_order())
            else:
                await self._ask_price(step)

        if self.r.outcome != "handoff" and self.state.order_id is not None:
            text = await self._turn(self.tools.read_back_order())
            if not await self._maybe_handoff(text) and self.s.end == "submit":
                summary = self.api.last.get("GET /agent/v1/orders/{id}/summary", {})
                if summary.get("lines"):
                    await self._turn(self.tools.submit_order())
                    sub = self.api.last.get("POST /agent/v1/orders/{id}/submit", {})
                    self.r.outcome = str(sub.get("status", "no_order"))
                    self.r.hold_reason = sub.get("hold_reason")

        if self.state.order_id is not None:
            await self._check_order_money(self.state.order_id)
        outcome = {"awaiting_confirmation": "order", "on_hold": "order", "handoff": "transfer"}
        await self.api.end_call(self.state.call_id, outcome.get(self.r.outcome, "enquiry"), "sim")

    async def _check_order_money(self, order_id: str) -> None:
        summary = await self.api.summary(order_id)
        oracle_lines: list[OracleLine] = []
        for line in summary["lines"]:
            self.r.lines.append((str(line["sku"]), int(line["qty"])))
            pid = self._product_id(str(line["sku"]))
            unit = int(line["unit_price_excl_vat_cents"])
            if int(line["line_total_excl_vat_cents"]) != unit * int(line["qty"]):
                self.r.money_errors.append(f"line {line['sku']}: line total != qty x unit")
            if pid is not None:
                expected = self.oracle.unit_price(
                    pid, int(line["qty"]), self._customer(), self.state.verified
                )
                if unit != expected:
                    self.r.money_errors.append(f"line {line['sku']}: unit {unit} != oracle {expected}")
                oracle_lines.append(
                    OracleLine(pid, int(line["qty"]), expected, self.oracle.vat_applicable(pid))
                )
        t = PriceOracle.totals(oracle_lines)
        got = (summary["subtotal_excl_vat_cents"], summary["vat_cents"], summary["total_incl_vat_cents"])
        if got != (t.subtotal, t.vat, t.total):
            self.r.money_errors.append(f"totals {got} != oracle {(t.subtotal, t.vat, t.total)}")
        if summary["total_display"] != format_rand(int(summary["total_incl_vat_cents"])):
            self.r.money_errors.append(f"total display {summary['total_display']!r} is wrong")

    def _product_id(self, sku: str) -> UUID | None:
        for pid, s in self.sku_by_id.items():
            if s == sku:
                return UUID(pid)
        for line in self.state.usual:
            if line.get("sku") == sku:
                return UUID(str(line["product_id"]))
        return self.oracle.product_id(sku)

    def _score(self) -> None:
        e = self.s.expect
        if self.r.outcome != e.outcome:
            self.r.failures.append(f"outcome {self.r.outcome} != expected {e.outcome}")
        if e.hold_reason is not None and self.r.hold_reason != e.hold_reason:
            self.r.failures.append(f"hold reason {self.r.hold_reason} != expected {e.hold_reason}")
        if e.handoff_reason is not None and self.r.handoff_reason != e.handoff_reason:
            self.r.failures.append(f"hand-off reason {self.r.handoff_reason} != expected {e.handoff_reason}")
        if e.lines or e.outcome in ("awaiting_confirmation", "on_hold"):
            want = Counter((line.sku, line.qty) for line in e.lines)
            got = Counter(self.r.lines)
            if want != got:
                self.r.failures.append(f"lines {sorted(got)} != expected {sorted(want)}")
