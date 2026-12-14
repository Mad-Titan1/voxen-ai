"""Swappable LLM (`LLM_PROVIDER`, `LLM_MODEL`). Low temperature, tool calling."""

from __future__ import annotations

from typing import Any

from livekit.agents import llm

from voice_agent.config import Settings

DEFAULT_MODELS = {
    "anthropic": "claude-haiku-5-5",
    "google": "gemini-flash-latest",
    "openai": "gpt-5-mini",
}
TEMPERATURE = 0.2


def build_llm(settings: Settings) -> llm.LLM[Any]:
    provider = settings.llm_provider.lower()
    model = settings.llm_model or DEFAULT_MODELS.get(provider, "")
    if provider == "anthropic":
        from livekit.plugins import anthropic

        return anthropic.LLM(model=model, api_key=settings.anthropic_api_key, temperature=TEMPERATURE)
    if provider == "google":
        from livekit.plugins import google

        return google.LLM(model=model, api_key=settings.google_api_key, temperature=TEMPERATURE)
    if provider == "openai":
        from livekit.plugins import openai

        return openai.LLM(model=model, api_key=settings.openai_api_key, temperature=TEMPERATURE)
    raise ValueError(f"Unknown LLM_PROVIDER {settings.llm_provider!r} (use anthropic, google or openai)")
