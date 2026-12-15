"""The phone agent: LiveKit session wiring plus the tools the LLM can call.

All decisions are made by the Rust API (see tools.py). This file only turns
tool methods into LLM function tools, starts the session, and logs every turn
with its latency.
"""

from __future__ import annotations

import asyncio
import logging
import time
from pathlib import Path
from typing import Any

from livekit import api as lkapi
from livekit import rtc
from livekit.agents import (
    Agent,
    AgentSession,
    AgentStateChangedEvent,
    ConversationItemAddedEvent,
    JobContext,
    JobProcess,
    UserInputTranscribedEvent,
    function_tool,
)
from livekit.plugins import silero

from voice_agent.api_client import ApiClient, ApiError
from voice_agent.config import Settings
from voice_agent.llm import build_llm
from voice_agent.speech import Speech, build_speech
from voice_agent.tools import CallState, CallTools
from voice_agent.variants import pick_variant

logger = logging.getLogger("voxen.agent")
PROMPTS = Path(__file__).parent / "prompts"


LANGUAGES = ("en-ZA", "af-ZA", "zu-ZA")


def render_instructions(business_name: str, caller_context: str, language: str = "en-ZA") -> str:
    language = language if language in LANGUAGES else "en-ZA"
    template = (PROMPTS / "base.md").read_text(encoding="utf-8")
    rule = (PROMPTS / f"{language}.rule").read_text(encoding="utf-8").strip()
    return template.format(business_name=business_name, caller_context=caller_context, language_rule=rule)


def caller_context(state: CallState) -> str:
    if state.customer_account_id and state.verified:
        return f"Known customer {state.business_name}, calling from a number on the account."
    if state.customer_account_id:
        return f"Account {state.business_name}, but this number isn't on the account (unverified)."
    return "Not identified yet. Ask for their account number or business name."


class VoxenAgent(Agent):
    def __init__(self, tools: CallTools, instructions: str, speech: Speech, business_name: str) -> None:
        super().__init__(instructions=instructions)
        self.t = tools
        self.speech = speech
        self.business_name = business_name

    @function_tool()
    async def identify_account(self, account_code_or_name: str) -> str:
        """Look up the caller's account by the account number or business name they gave."""
        return await self.t.identify_account(account_code_or_name)

    @function_tool()
    async def search_products(self, spoken_product: str) -> str:
        """Find a product from the caller's exact words (name, slang or product code)."""
        return await self.t.search_products(spoken_product)

    @function_tool()
    async def caller_did_not_confirm(self) -> str:
        """The caller said none of the products you offered is the one they meant."""
        return await self.t.caller_did_not_confirm()

    @function_tool()
    async def price_and_stock(self, product_id: str) -> str:
        """Price for this customer and whether it's in stock. product_id from search_products."""
        return await self.t.price_and_stock(product_id)

    @function_tool()
    async def add_line(self, product_id: str, quantity: int, spoken_text: str) -> str:
        """Add a product to the order. product_id from search_products, a substitute or a suggestion."""
        return await self.t.add_line(product_id, quantity, spoken_text)

    @function_tool()
    async def get_usual_order(self) -> str:
        """Get the customer's usual order to offer "same as last time"."""
        return await self.t.get_usual_order()

    @function_tool()
    async def add_usual_order(self) -> str:
        """Add every item of the usual order, after the caller said yes."""
        return await self.t.add_usual_order()

    @function_tool()
    async def change_quantity(self, line_number: int, quantity: int) -> str:
        """Change the quantity of an order line (numbers from read_back_order)."""
        return await self.t.change_quantity(line_number, quantity)

    @function_tool()
    async def remove_line(self, line_number: int) -> str:
        """Remove an order line (numbers from read_back_order)."""
        return await self.t.remove_line(line_number)

    @function_tool()
    async def get_suggestions(self) -> str:
        """Once, when the caller says that's all: up to two things worth offering."""
        return await self.t.get_suggestions()

    @function_tool()
    async def delivery_options(self) -> str:
        """When the order can be delivered, or collected."""
        return await self.t.delivery_options()

    @function_tool()
    async def order_status(self) -> str:
        """Status of the caller's recent orders ("where's my order?")."""
        return await self.t.order_status()

    @function_tool()
    async def read_back_order(self) -> str:
        """Get the full read-back of the order with the VAT-inclusive total. Read it word for word."""
        return await self.t.read_back_order()

    @function_tool()
    async def submit_order(self) -> str:
        """Submit the order after the caller confirmed the read-back."""
        return await self.t.submit_order()

    @function_tool()
    async def hand_off(self, reason: str, details: str) -> str:
        """Pass the caller to a person. reason is one of: asked_for_person, misunderstood, price_dispute,
        discount_request, large_order, complaint, return, other. details: what they want, in one sentence."""
        return await self.t.hand_off(reason, details)

    @function_tool()
    async def switch_language(self, language: str) -> str:
        """Switch language: en-ZA (English), af-ZA (Afrikaans) or zu-ZA (isiZulu)."""
        if language not in LANGUAGES:
            return "Say you can speak English, Afrikaans or isiZulu."
        if not self.speech.set_language(language):
            return "Say, in English, that you can only speak English on this line for now, and carry on."
        self.t.state.language = language
        await self.update_instructions(
            render_instructions(self.business_name, caller_context(self.t.state), language)
        )
        return f"Switched to {language}. Carry on in that language."


def prewarm(proc: JobProcess) -> None:
    proc.userdata["vad"] = silero.VAD.load()


def caller_numbers(participant: rtc.RemoteParticipant, settings: Settings) -> tuple[str, str | None]:
    """(dialled number, caller number). SIP calls carry both; browser tests use attributes or defaults."""
    attrs = participant.attributes
    dialled = (
        attrs.get("sip.trunkPhoneNumber") or attrs.get("voxen.dialled") or settings.default_dialled_number
    )
    caller = attrs.get("sip.phoneNumber") or attrs.get("voxen.caller") or None
    return dialled, caller


async def entrypoint(ctx: JobContext) -> None:
    base = Settings()
    await ctx.connect()
    participant = await ctx.wait_for_participant()
    dialled, caller = caller_numbers(participant, base)
    variant, settings = pick_variant(base)

    api = ApiClient(settings.api_base_url, settings.agent_service_token)
    try:
        start = await api.start_call(dialled, caller, variant)
    except ApiError:
        logger.exception("could not start call for %s", dialled)
        await api.aclose()
        return
    state = CallState(
        call_id=str(start["call_id"]), from_e164=caller, language=str(start.get("language", "en-ZA"))
    )
    tools = CallTools(api, state)
    if caller:
        try:
            tools.apply_identity(await api.identify(state.call_id, caller))
        except ApiError:
            logger.warning("identify failed; continuing unidentified")

    speech = build_speech(settings)
    if not speech.set_language(state.language):
        state.language = "en-ZA"
    session: AgentSession[None] = AgentSession(
        stt=speech.stt,
        llm=build_llm(settings),
        tts=speech.tts,
        vad=ctx.proc.userdata["vad"],
        max_tool_steps=8,
    )
    attach_turn_logging(session, api, state)

    async def finish() -> None:
        if state.lines and not state.submitted:
            # The caller hung up mid-order: keep what they said, never lose it.
            tools.save_offline("call ended before the order was submitted")
        outcome = (
            "order"
            if state.submitted or state.saved_offline
            else ("transfer" if state.handoff and state.handoff.get("action") == "transfer" else "abandoned")
        )
        if state.handoff and state.handoff.get("action") == "callback":
            outcome = "message"
        try:
            await api.end_call(state.call_id, outcome)
        except ApiError:
            logger.warning("could not record call end")
        finally:
            await api.aclose()

    ctx.add_shutdown_callback(finish)
    business_name = str(start["business_name"])
    instructions = render_instructions(business_name, caller_context(state), state.language)
    agent = VoxenAgent(tools, instructions, speech, business_name)
    await session.start(agent, room=ctx.room)
    # Greeting with the mandatory AI and recording disclosure, spoken verbatim.
    greeting = str(start["greeting"]) if state.language == start.get("language") else english_greeting(start)
    await session.say(greeting, allow_interruptions=False)

    @session.on("function_tools_executed")
    def _maybe_transfer(_ev: object) -> None:
        h = state.handoff
        if h and h.get("action") == "transfer" and h.get("transfer_number") and not h.get("done"):
            h["done"] = True
            task = asyncio.create_task(transfer_call(ctx, participant, str(h["transfer_number"])))
            _background.add(task)
            task.add_done_callback(_background.discard)


_background: set[asyncio.Task[None]] = set()


def english_greeting(start: dict[str, Any]) -> str:
    return (
        f"Thank you for calling {start['business_name']}. "
        "I'm the AI order assistant, and this call is recorded. How can I help?"
    )


async def transfer_call(ctx: JobContext, participant: rtc.RemoteParticipant, number: str) -> None:
    """Moves a phone caller to the supplier's transfer number. Browser test calls can't be transferred."""
    if participant.kind != rtc.ParticipantKind.PARTICIPANT_KIND_SIP:
        logger.info("not a phone call; skipping transfer to %s", number)
        return
    await asyncio.sleep(3)  # let the "please hold" line finish
    try:
        await ctx.api.sip.transfer_sip_participant(
            lkapi.TransferSIPParticipantRequest(
                room_name=ctx.room.name,
                participant_identity=participant.identity,
                transfer_to=f"tel:{number}",
            )
        )
    except Exception:
        logger.exception("transfer to %s failed", number)


def attach_turn_logging(session: AgentSession[Any], api: ApiClient, state: CallState) -> None:
    """Stores every turn, and the time from caller finishing to agent audio starting."""
    started = time.monotonic()
    marks: dict[str, float] = {}
    pending: set[asyncio.Task[None]] = set()

    def ms_since_start() -> int:
        return int((time.monotonic() - started) * 1000)

    def send(turn: dict[str, Any]) -> None:
        async def _go() -> None:
            try:
                await api.log_turn(state.call_id, turn)
            except ApiError:
                logger.warning("could not log turn")

        task = asyncio.create_task(_go())
        pending.add(task)
        task.add_done_callback(pending.discard)

    @session.on("user_input_transcribed")
    def _on_user(ev: UserInputTranscribedEvent) -> None:
        if ev.is_final:
            marks["user_done"] = time.monotonic()

    @session.on("agent_state_changed")
    def _on_state(ev: AgentStateChangedEvent) -> None:
        if ev.new_state == "speaking" and "user_done" in marks:
            marks["latency_ms"] = (time.monotonic() - marks.pop("user_done")) * 1000

    @session.on("conversation_item_added")
    def _on_item(ev: ConversationItemAddedEvent) -> None:
        item = ev.item
        role = getattr(item, "role", None)
        text = getattr(item, "text_content", None)
        if role not in ("user", "assistant") or not text:
            return
        latency = marks.pop("latency_ms", None) if role == "assistant" else None
        send(
            {
                "speaker": "caller" if role == "user" else "agent",
                "text": text,
                "language": "en-ZA",
                "started_ms": ms_since_start(),
                "latency_ms": int(latency) if latency is not None else None,
            }
        )
