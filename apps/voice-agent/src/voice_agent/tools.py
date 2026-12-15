"""Call state and the order tools. Each method is one API call and returns the
text the agent should say. No business logic lives here: prices, totals,
stock, credit, delivery and hand-off rules all come from the Rust API.

The only decisions made here are about the conversation itself:
- two misunderstandings in a row -> tell the LLM to hand off;
- the API unreachable -> keep the order in a local file so it is never lost.

`CallTools` is plain Python so it can be tested without LiveKit; `agent.py`
exposes its methods to the LLM as function tools.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from voice_agent.api_client import ApiClient, ApiError, Json, is_uuid
from voice_agent.fallback import save_fallback_order

MAX_MISUNDERSTANDINGS = 2
HANDOFF_REASONS = (
    "asked_for_person",
    "misunderstood",
    "price_dispute",
    "discount_request",
    "large_order",
    "complaint",
    "return",
    "other",
)
OFFLINE_SAY = (
    "Our system is slow right now, so I've written your order down and the team will call you to confirm it."
)


@dataclass
class SpokenLine:
    description: str
    qty: int
    spoken_text: str
    product_id: str


@dataclass
class CallState:
    call_id: str
    from_e164: str | None
    customer_account_id: str | None = None
    contact_id: str | None = None
    business_name: str | None = None
    verified: bool = False
    language: str = "en-ZA"
    order_id: str | None = None
    last_matches: list[Json] = field(default_factory=lambda: [])
    usual: list[Json] = field(default_factory=lambda: [])
    lines: list[SpokenLine] = field(default_factory=lambda: [])
    submitted: bool = False
    saved_offline: bool = False
    misunderstandings: int = 0
    handoff: Json | None = None


class CallTools:
    def __init__(self, api: ApiClient, state: CallState, fallback_folder: Path | None = None) -> None:
        self.api = api
        self.state = state
        self.fallback_folder = fallback_folder

    # ----- identity -----

    def apply_identity(self, who: Json) -> None:
        if who.get("found"):
            self.state.customer_account_id = who.get("customer_account_id")
            self.state.contact_id = who.get("contact_id")
            self.state.business_name = who.get("business_name")
            self.state.verified = bool(who.get("verified"))
            if who.get("preferred_language"):
                self.state.language = str(who["preferred_language"])

    async def identify_account(self, account_code: str) -> str:
        try:
            who = await self.api.identify(self.state.call_id, self.state.from_e164, account_code)
        except ApiError as e:
            return e.say
        self.apply_identity(who)
        return str(who["say"])

    # ----- misunderstandings -----

    def _misunderstood(self, text: str) -> str:
        self.state.misunderstandings += 1
        if self.state.misunderstandings >= MAX_MISUNDERSTANDINGS:
            return text + "\nTwo misunderstandings in a row: call hand_off with reason misunderstood now."
        return text

    def _understood(self) -> None:
        self.state.misunderstandings = 0

    # ----- products -----

    async def search_products(self, spoken: str) -> str:
        try:
            res = await self.api.search_products(spoken, self.state.customer_account_id)
        except ApiError as e:
            return e.say
        self.state.last_matches = list(res.get("matches", []))
        lines = [str(res["say"])]
        for i, m in enumerate(self.state.last_matches, start=1):
            pack = m.get("pack_size") or "each"
            lines.append(f"Option {i}: product_id={m['product_id']} {m['description']} ({pack})")
        if not self.state.last_matches:
            return self._misunderstood("\n".join(lines))
        if not res.get("confident"):
            lines.append("Not confident: ask the caller which option they mean before adding anything.")
        return "\n".join(lines)

    async def caller_did_not_confirm(self) -> str:
        """The caller said none of the offered options was right."""
        return self._misunderstood("Ask the caller to say the product another way, or give the product code.")

    async def price_and_stock(self, product_id: str) -> str:
        if not is_uuid(product_id):
            return "Use a product_id from search_products."
        try:
            res = await self.api.availability(
                product_id, self.state.customer_account_id, verified=self.state.verified
            )
        except ApiError as e:
            return e.say
        return str(res["say"])

    # ----- order lines -----

    async def _ensure_order(self) -> str:
        if self.state.order_id is None:
            res = await self.api.create_order(
                self.state.call_id,
                self.state.customer_account_id,
                self.state.contact_id,
                verified=self.state.verified,
            )
            self.state.order_id = str(res["order_id"])
        return self.state.order_id

    def _description(self, product_id: str) -> str:
        for m in self.state.last_matches + self.state.usual:
            if m.get("product_id") == product_id:
                return str(m.get("description", product_id))
        return product_id

    async def add_line(self, product_id: str, qty: int, spoken_text: str = "", source: str = "spoken") -> str:
        if not is_uuid(product_id):
            return "Use a product_id from search_products."
        if qty < 1:
            return "Ask the caller how many they want."
        confidence = next(
            (m.get("confidence") for m in self.state.last_matches if m.get("product_id") == product_id), None
        )
        try:
            order_id = await self._ensure_order()
            res = await self.api.add_line(
                order_id,
                product_id,
                qty,
                spoken_text=spoken_text or None,
                confidence=confidence,
                source=source,
            )
        except ApiError as e:
            if e.status == 0:
                return self._keep_offline(product_id, qty, spoken_text)
            return e.say
        self._understood()
        if res.get("added"):
            self.state.lines.append(SpokenLine(str(res.get("description", "")), qty, spoken_text, product_id))
        text = str(res["say"])
        if res.get("special_applied"):
            text += f" Special: {res['special_applied']}."
        for sub in res.get("substitutes", []):
            text += f"\nSubstitute: product_id={sub['product_id']} {sub['description']}"
        return text

    def _keep_offline(self, product_id: str, qty: int, spoken_text: str) -> str:
        self.state.lines.append(SpokenLine(self._description(product_id), qty, spoken_text, product_id))
        return "Noted. " + (
            "" if self.state.saved_offline else "(The order system is offline; keep taking the order.)"
        )

    async def get_usual_order(self) -> str:
        if not self.state.customer_account_id:
            return "Identify the customer first."
        try:
            res = await self.api.usual_order(self.state.customer_account_id)
        except ApiError as e:
            return e.say
        self.state.usual = list(res.get("lines", []))
        return str(res["say"])

    async def add_usual_order(self) -> str:
        if not self.state.usual:
            return "Call get_usual_order first."
        said: list[str] = []
        for line in self.state.usual:
            said.append(await self.add_line(str(line["product_id"]), int(line["qty"]), source="usual"))
        return " ".join(said)

    async def change_quantity(self, line_number: int, qty: int) -> str:
        return await self._edit_line(line_number, qty)

    async def remove_line(self, line_number: int) -> str:
        return await self._edit_line(line_number, None)

    async def _edit_line(self, line_number: int, qty: int | None) -> str:
        if self.state.order_id is None:
            return "There's nothing on the order yet."
        try:
            summary = await self.api.summary(self.state.order_id)
            lines = summary["lines"]
            if not 1 <= line_number <= len(lines):
                return f"The order has {len(lines)} lines. Which one?"
            line_id = str(lines[line_number - 1]["line_id"])
            if qty is None:
                res = await self.api.remove_line(self.state.order_id, line_id)
            else:
                res = await self.api.update_line(self.state.order_id, line_id, qty)
        except ApiError as e:
            return e.say
        return str(res["say"])

    # ----- selling -----

    async def get_suggestions(self) -> str:
        if self.state.order_id is None:
            return "Add something first."
        try:
            res = await self.api.suggestions(self.state.order_id)
        except ApiError:
            return "No suggestions right now."
        for s in res.get("suggestions", []):
            self.state.last_matches.append(
                {"product_id": s["product_id"], "description": s["description"], "confidence": 1.0}
            )
        say = str(res.get("say") or "")
        if not say:
            return "No suggestions right now. Carry on."
        ids = "; ".join(
            f"product_id={s['product_id']} {s['description']}" for s in res.get("suggestions", [])
        )
        return f"{say}\n({ids}; if they say yes, add with source suggestion)"

    async def delivery_options(self) -> str:
        if self.state.order_id is None:
            return "Add something first."
        try:
            return str((await self.api.delivery(self.state.order_id))["say"])
        except ApiError as e:
            return e.say

    async def order_status(self) -> str:
        if not self.state.customer_account_id:
            return "Identify the customer first."
        try:
            return str((await self.api.recent_orders(self.state.customer_account_id))["say"])
        except ApiError as e:
            return e.say

    # ----- finishing -----

    async def read_back_order(self) -> str:
        if self.state.order_id is None and not self.state.lines:
            return "There's nothing on the order yet."
        try:
            res = await self.api.summary(await self._ensure_order())
        except ApiError as e:
            if e.status == 0 and self.state.lines:
                items = ", ".join(f"{line.qty} {line.description}" for line in self.state.lines)
                return f"So that's {items}. The team will confirm the total with you."
            return e.say
        numbered = [
            f"Line {i}: {line['qty']} {line['description']}" for i, line in enumerate(res["lines"], start=1)
        ]
        text = str(res["say"]) + "\n(For edits: " + "; ".join(numbered) + ")"
        if res.get("large_order"):
            text += "\nLarge order: after reading back, call hand_off with reason large_order for a quote."
        return text

    async def submit_order(self) -> str:
        if self.state.order_id is None and not self.state.lines:
            return "There's nothing on the order yet."
        try:
            res = await self.api.submit(await self._ensure_order())
        except ApiError as e:
            if e.status == 0:
                return self.save_offline("submit failed: API unreachable")
            return e.say
        self.state.submitted = True
        return str(res["say"])

    def save_offline(self, why: str) -> str:
        """Writes the order to the local fallback file. Safe to call more than once."""
        if self.state.lines and not self.state.saved_offline:
            record: dict[str, Any] = {
                "why": why,
                "call_id": self.state.call_id,
                "from_e164": self.state.from_e164,
                "customer_account_id": self.state.customer_account_id,
                "business_name": self.state.business_name,
                "verified": self.state.verified,
                "order_id": self.state.order_id,
                "lines": [line.__dict__ for line in self.state.lines],
            }
            save_fallback_order(record, self.fallback_folder)
            self.state.saved_offline = True
        return OFFLINE_SAY

    async def hand_off(self, reason: str, details: str = "") -> str:
        reason = reason if reason in HANDOFF_REASONS else "other"
        try:
            res = await self.api.handoff(self.state.call_id, reason, details or None)
        except ApiError as e:
            if e.status == 0:
                self.save_offline(f"hand-off while API unreachable: {reason}")
                return "The team will call you back as soon as possible."
            return e.say
        self.state.handoff = res
        return str(res["say"])
