"""CallTools against a fake API: the agent side keeps no business logic."""

import json
from typing import Any

import httpx

from voice_agent.api_client import ApiClient
from voice_agent.tools import CallState, CallTools

PID = "11111111-1111-4111-8111-111111111111"
ORDER = "22222222-2222-4222-8222-222222222222"


class FakeApi:
    def __init__(self) -> None:
        self.calls: list[tuple[str, str, Any]] = []

    def handler(self, req: httpx.Request) -> httpx.Response:
        body = json.loads(req.content) if req.content else None
        self.calls.append((req.method, req.url.path, body))
        path = req.url.path
        if path == "/agent/v1/products/search":
            return httpx.Response(
                200,
                json={
                    "confident": False,
                    "say": "Did you mean Coke 2L, or Coke No Sugar 2L?",
                    "matches": [
                        {
                            "product_id": PID,
                            "description": "Coke 2L",
                            "pack_size": "6 x 2L",
                            "confidence": 0.55,
                        },
                    ],
                },
            )
        if path == "/agent/v1/orders":
            return httpx.Response(200, json={"order_id": ORDER})
        if path == f"/agent/v1/orders/{ORDER}/lines":
            return httpx.Response(
                200,
                json={"say": "Added 2 Coke 2L.", "substitutes": [], "added": True, "description": "Coke 2L"},
            )
        if path == f"/agent/v1/orders/{ORDER}/summary":
            return httpx.Response(
                200,
                json={
                    "say": "So that's 2 Coke 2L. The total including VAT is fifty-six rand thirty-five.",
                    "lines": [{"line_id": "x", "qty": 2, "description": "Coke 2L"}],
                },
            )
        if path == f"/agent/v1/orders/{ORDER}/submit":
            return httpx.Response(200, json={"say": "Your order is in."})
        if path == "/agent/v1/identify":
            return httpx.Response(409, json={"say": "I couldn't find that account."})
        return httpx.Response(404, json={"say": "not found"})


def make() -> tuple[CallTools, FakeApi]:
    fake = FakeApi()
    api = ApiClient("http://api", "token", transport=httpx.MockTransport(fake.handler))
    api.supplier_id = "s"
    return CallTools(api, CallState(call_id="c", from_e164="+27710000000")), fake


async def test_not_confident_search_tells_agent_to_ask() -> None:
    tools, _ = make()
    text = await tools.search_products("coke")
    assert "Did you mean" in text
    assert "ask the caller" in text
    assert PID in text


async def test_order_flow_creates_one_order_and_reads_api_total() -> None:
    tools, fake = make()
    await tools.search_products("coke two litre")
    assert "Added" in await tools.add_line(PID, 2, "coke two litre")
    assert "Added" in await tools.add_line(PID, 2, "coke two litre")
    creates = [c for c in fake.calls if c[1] == "/agent/v1/orders"]
    assert len(creates) == 1
    line_req = next(c for c in fake.calls if c[1].endswith("/lines"))
    assert line_req[2]["match_confidence"] == 0.55
    readback = await tools.read_back_order()
    assert "fifty-six rand thirty-five" in readback  # the API's words, not ours
    assert await tools.submit_order() == "Your order is in."
    assert tools.state.submitted


async def test_bad_inputs_never_reach_the_api() -> None:
    tools, fake = make()
    assert "product_id" in await tools.add_line("coke", 2)
    assert "how many" in (await tools.add_line(PID, 0)).lower()
    assert fake.calls == []


async def test_api_errors_become_speakable_text() -> None:
    tools, _ = make()
    assert await tools.identify_account("XYZ") == "I couldn't find that account."


async def test_two_misunderstandings_trigger_hand_off() -> None:
    def handler(req: httpx.Request) -> httpx.Response:
        return httpx.Response(
            200, json={"confident": False, "say": "Sorry, I couldn't find that.", "matches": []}
        )

    api = ApiClient("http://api", "t", transport=httpx.MockTransport(handler))
    tools = CallTools(api, CallState(call_id="c", from_e164=None))
    first = await tools.search_products("blorp")
    assert "hand_off" not in first
    second = await tools.caller_did_not_confirm()
    assert "hand_off" in second and "misunderstood" in second


async def test_success_resets_misunderstandings() -> None:
    tools, _ = make()
    await tools.caller_did_not_confirm()
    await tools.add_line(PID, 1, "coke")
    assert tools.state.misunderstandings == 0


async def test_api_down_keeps_the_order_locally(tmp_path: object) -> None:
    from pathlib import Path

    folder = Path(str(tmp_path))

    def down(req: httpx.Request) -> httpx.Response:
        raise httpx.ConnectError("refused", request=req)

    api = ApiClient("http://api", "t", transport=httpx.MockTransport(down))
    state = CallState(call_id="c", from_e164="+27710000003", business_name="Test Spaza")
    tools = CallTools(api, state, fallback_folder=folder)
    state.last_matches = [{"product_id": PID, "description": "Coke 2L", "confidence": 0.9}]
    assert "Noted" in await tools.add_line(PID, 3, "coke two litre")
    readback = await tools.read_back_order()
    assert "3 Coke 2L" in readback
    said = await tools.submit_order()
    assert "written your order down" in said
    files = list(folder.glob("*.jsonl"))
    assert len(files) == 1
    record = json.loads(files[0].read_text().strip())
    assert record["lines"][0]["qty"] == 3
    assert record["from_e164"] == "+27710000003"
    # Saving again (e.g. on hang-up) doesn't duplicate it.
    tools.save_offline("again")
    assert len(files[0].read_text().strip().splitlines()) == 1


async def test_hand_off_reason_is_sanitised() -> None:
    seen: list[Any] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen.append(json.loads(req.content))
        return httpx.Response(200, json={"action": "callback", "say": "Someone will call you back."})

    api = ApiClient("http://api", "t", transport=httpx.MockTransport(handler))
    tools = CallTools(api, CallState(call_id="c", from_e164=None))
    assert await tools.hand_off("rude words", "wants the boss") == "Someone will call you back."
    assert seen[0]["reason"] == "other"
    assert tools.state.handoff is not None
