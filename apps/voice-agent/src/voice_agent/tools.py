"""Call state and the order tools. Each method is one API call and returns the
text the agent should say. No business logic lives here: prices, totals,
stock and holds all come from the Rust API.

`CallTools` is plain Python so it can be tested without LiveKit; `agent.py`
exposes its methods to the LLM as function tools.
"""

from __future__ import annotations

from dataclasses import dataclass, field

from voice_agent.api_client import ApiClient, ApiError, Json, is_uuid


@dataclass
class CallState:
    call_id: str
    from_e164: str | None
    customer_account_id: str | None = None
    contact_id: str | None = None
    business_name: str | None = None
    verified: bool = False
    order_id: str | None = None
    last_matches: list[Json] = field(default_factory=list)
    usual: list[Json] = field(default_factory=list)
    submitted: bool = False
    misunderstandings: int = 0


class CallTools:
    def __init__(self, api: ApiClient, state: CallState) -> None:
        self.api = api
        self.state = state

    def apply_identity(self, who: Json) -> None:
        if who.get("found"):
            self.state.customer_account_id = who.get("customer_account_id")
            self.state.contact_id = who.get("contact_id")
            self.state.business_name = who.get("business_name")
            self.state.verified = bool(who.get("verified"))

    async def identify_account(self, account_code: str) -> str:
        try:
            who = await self.api.identify(self.state.call_id, self.state.from_e164, account_code)
        except ApiError as e:
            return e.say
        self.apply_identity(who)
        return str(who["say"])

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
        if not res.get("confident"):
            lines.append("Not confident: ask the caller which option they mean before adding anything.")
        return "\n".join(lines)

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
            return e.say
        text = str(res["say"])
        if res.get("special_applied"):
            text += f" Special: {res['special_applied']}."
        for sub in res.get("substitutes", []):
            text += f"\nSubstitute: product_id={sub['product_id']} {sub['description']}"
        return text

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

    async def read_back_order(self) -> str:
        if self.state.order_id is None:
            return "There's nothing on the order yet."
        try:
            res = await self.api.summary(self.state.order_id)
        except ApiError as e:
            return e.say
        numbered = [
            f"Line {i}: {line['qty']} {line['description']}" for i, line in enumerate(res["lines"], start=1)
        ]
        return str(res["say"]) + "\n(For edits: " + "; ".join(numbered) + ")"

    async def submit_order(self) -> str:
        if self.state.order_id is None:
            return "There's nothing on the order yet."
        try:
            res = await self.api.submit(self.state.order_id)
        except ApiError as e:
            return e.say
        self.state.submitted = True
        return str(res["say"])

    async def hand_off(self, reason: str) -> str:
        # Phase 3 adds transfer during hours and callback tasks.
        return f"Tell the caller a team member will call them back. Reason noted: {reason}"
