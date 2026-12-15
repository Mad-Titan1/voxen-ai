"""Typed async client for the Rust API's `/agent/v1/*` tools.

The agent never calculates prices or totals: it reads `say` strings and numbers
straight from these responses.
"""

from __future__ import annotations

from typing import Any, cast
from uuid import UUID

import httpx

Json = dict[str, Any]


class ApiError(Exception):
    """The API refused or failed. `say` is safe to speak to the caller."""

    def __init__(self, status: int, say: str) -> None:
        super().__init__(f"{status}: {say}")
        self.status = status
        self.say = say


class ApiClient:
    def __init__(
        self,
        base_url: str,
        service_token: str,
        *,
        timeout_s: float = 4.0,
        transport: httpx.AsyncBaseTransport | None = None,
    ) -> None:
        headers = {"authorization": f"Bearer {service_token}"} if service_token else {}
        self._http = httpx.AsyncClient(
            base_url=base_url, headers=headers, timeout=timeout_s, transport=transport
        )
        self.supplier_id: str | None = None

    async def _req(self, method: str, path: str, body: Json | None = None) -> Json:
        headers = {"x-supplier-id": self.supplier_id} if self.supplier_id else {}
        try:
            res = await self._http.request(method, path, json=body, headers=headers)
        except httpx.HTTPError as exc:
            raise ApiError(0, "Sorry, our system is slow right now. Let me take a message.") from exc
        data = cast("Json", res.json()) if res.content else {}
        if res.status_code >= 400:
            raise ApiError(res.status_code, str(data.get("say", "Sorry, something went wrong.")))
        return data

    async def health(self) -> Json:
        return await self._req("GET", "/health")

    async def start_call(self, to_e164: str, from_e164: str | None, variant: str | None = None) -> Json:
        body = {"to_e164": to_e164, "from_e164": from_e164, "variant": variant}
        data = await self._req("POST", "/agent/v1/calls/start", body)
        self.supplier_id = str(data["supplier_id"])
        return data

    async def identify(self, call_id: str, from_e164: str | None, account_code: str | None = None) -> Json:
        body = {"call_id": call_id, "from_e164": from_e164, "account_code": account_code}
        return await self._req("POST", "/agent/v1/identify", body)

    async def search_products(self, query: str, customer_account_id: str | None) -> Json:
        body = {"query": query, "customer_account_id": customer_account_id}
        return await self._req("POST", "/agent/v1/products/search", body)

    async def usual_order(self, customer_account_id: str) -> Json:
        return await self._req("GET", f"/agent/v1/customers/{customer_account_id}/usual")

    async def create_order(
        self, call_id: str, customer_account_id: str | None, contact_id: str | None, *, verified: bool
    ) -> Json:
        body = {
            "call_id": call_id,
            "customer_account_id": customer_account_id,
            "contact_id": contact_id,
            "verified": verified,
        }
        return await self._req("POST", "/agent/v1/orders", body)

    async def add_line(
        self,
        order_id: str,
        product_id: str,
        qty: int,
        *,
        spoken_text: str | None = None,
        confidence: float | None = None,
        source: str = "spoken",
    ) -> Json:
        body = {
            "product_id": product_id,
            "qty": qty,
            "spoken_text": spoken_text,
            "match_confidence": confidence,
            "source": source,
        }
        return await self._req("POST", f"/agent/v1/orders/{order_id}/lines", body)

    async def update_line(self, order_id: str, line_id: str, qty: int) -> Json:
        return await self._req("PATCH", f"/agent/v1/orders/{order_id}/lines/{line_id}", {"qty": qty})

    async def remove_line(self, order_id: str, line_id: str) -> Json:
        return await self._req("DELETE", f"/agent/v1/orders/{order_id}/lines/{line_id}")

    async def summary(self, order_id: str) -> Json:
        return await self._req("GET", f"/agent/v1/orders/{order_id}/summary")

    async def submit(self, order_id: str) -> Json:
        return await self._req("POST", f"/agent/v1/orders/{order_id}/submit")

    async def suggestions(self, order_id: str) -> Json:
        return await self._req("GET", f"/agent/v1/orders/{order_id}/suggestions")

    async def credit(self, order_id: str) -> Json:
        return await self._req("GET", f"/agent/v1/orders/{order_id}/credit")

    async def delivery(self, order_id: str) -> Json:
        return await self._req("GET", f"/agent/v1/orders/{order_id}/delivery")

    async def recent_orders(self, customer_account_id: str) -> Json:
        return await self._req("GET", f"/agent/v1/customers/{customer_account_id}/orders/recent")

    async def availability(self, product_id: str, customer_account_id: str | None, *, verified: bool) -> Json:
        body = {"customer_account_id": customer_account_id, "verified": verified}
        return await self._req("POST", f"/agent/v1/products/{product_id}/availability", body)

    async def handoff(self, call_id: str, reason: str, details: str | None) -> Json:
        return await self._req(
            "POST", f"/agent/v1/calls/{call_id}/handoff", {"reason": reason, "details": details}
        )

    async def log_turn(self, call_id: str, turn: Json) -> None:
        await self._req("POST", f"/agent/v1/calls/{call_id}/turns", turn)

    async def end_call(self, call_id: str, outcome: str, summary: str | None = None) -> None:
        await self._req("POST", f"/agent/v1/calls/{call_id}/end", {"outcome": outcome, "summary": summary})

    async def aclose(self) -> None:
        await self._http.aclose()


def is_uuid(value: str) -> bool:
    try:
        UUID(value)
    except ValueError:
        return False
    return True
