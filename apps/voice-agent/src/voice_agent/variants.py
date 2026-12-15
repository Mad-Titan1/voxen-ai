"""A/B tests: a share of calls uses a different LLM and/or speech provider.

Set `AB_PERCENT` (0-100) and any of `AB_LLM_PROVIDER`, `AB_LLM_MODEL`,
`AB_SPEECH_PROVIDER`. The chosen variant is stored on the call, so the
dashboard can compare outcomes and latency per variant.
"""

from __future__ import annotations

import random

from voice_agent.config import Settings


def pick_variant(settings: Settings, roll: float | None = None) -> tuple[str, Settings]:
    has_b = bool(settings.ab_llm_provider or settings.ab_llm_model or settings.ab_speech_provider)
    roll = random.random() * 100 if roll is None else roll  # noqa: S311 - not security related
    if not has_b or roll >= settings.ab_percent:
        return "A", settings
    changes: dict[str, object] = {}
    if settings.ab_llm_provider:
        changes["llm_provider"] = settings.ab_llm_provider
        changes["llm_model"] = settings.ab_llm_model
    elif settings.ab_llm_model:
        changes["llm_model"] = settings.ab_llm_model
    if settings.ab_speech_provider:
        changes["speech_provider"] = settings.ab_speech_provider
    return "B", settings.model_copy(update=changes)
