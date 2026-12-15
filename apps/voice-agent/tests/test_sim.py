from __future__ import annotations

from uuid import uuid4

from voice_agent.sim.__main__ import DEFAULT_FOLDER, build_report
from voice_agent.sim.oracle import OracleLine, PriceOracle, format_rand, round_half_away
from voice_agent.sim.runner import ApiCall, Result
from voice_agent.sim.script import Expect, Say, Script, load_scripts


def test_scripts_load_and_cover_every_case() -> None:
    scripts = load_scripts(DEFAULT_FOLDER)
    assert len(scripts) >= 200
    cats = {s.category for s in scripts}
    for needed in ("product-codes", "spoken-names", "changes", "out-of-stock", "credit-hold",
                   "unknown-caller", "mixed-language", "afrikaans", "isizulu"):  # fmt: skip
        assert needed in cats


def test_rounding_is_half_away_from_zero() -> None:
    assert round_half_away(5, 10) == 1
    assert round_half_away(4, 10) == 0
    assert round_half_away(-5, 10) == -1
    assert round_half_away(15, 10) == 2


def test_oracle_totals_round_vat_once_on_the_document() -> None:
    a = OracleLine(product_id=uuid4(), qty=3, unit_excl=333, vat_applicable=True)
    b = OracleLine(product_id=uuid4(), qty=1, unit_excl=1001, vat_applicable=False)
    t = PriceOracle.totals([a, b])
    assert t.subtotal == 1000 + 999 + 1
    assert t.vat == 150  # 999 * 15% = 149.85 -> 150, only on the VAT line
    assert t.total == 2000 + 150


def test_format_rand() -> None:
    assert format_rand(123456) == "R1 234,56"
    assert format_rand(5) == "R0,05"
    assert format_rand(100000000) == "R1 000 000,00"


def _result(money: list[str]) -> Result:
    script = Script(
        id="x-1",
        category="x",
        caller="+27710000003",
        steps=[Say(say="coke", qty=1, want="MZ1005")],
        expect=Expect(outcome="no_order"),
    )
    r = Result(script, money_errors=money)
    r.calls = [ApiCall("POST /agent/v1/products/search", 200, 12.0)]
    r.turn_ms = [12.0]
    return r


def test_report_fails_on_any_wrong_price() -> None:
    text, data, ok = build_report([_result([]), _result(["unit 100 != oracle 101"])], 0.0)
    assert not ok
    assert "Wrong prices/totals: 1" in text
    assert data["passed"] == 1


def test_report_passes_when_clean() -> None:
    _, _, ok = build_report([_result([])], 0.95)
    assert ok
