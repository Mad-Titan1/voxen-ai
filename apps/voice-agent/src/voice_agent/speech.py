"""Swappable speech providers (`SPEECH_PROVIDER`).

- `cloudflare` (default while building): Deepgram Nova-3 (listen) and Aura-2
  (speak) served by Cloudflare Workers AI. English only.
- `azure`: Azure Speech for en-ZA, af-ZA and zu-ZA (phase 3).

Cloudflare's Workers AI speaks Deepgram's streaming protocol at its own URL, so
we reuse LiveKit's Deepgram plugin and point it there. The plugin sends
`Authorization: Token <key>`; Cloudflare wants `Bearer`, so a tiny aiohttp
middleware rewrites that one header.
"""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from dataclasses import dataclass

import aiohttp
from livekit.agents import stt, tts

from voice_agent.config import Settings

CF_BASE = "https://api.cloudflare.com/client/v4/accounts/{account}/ai/run/{model}"


async def bearer_auth_middleware(
    req: aiohttp.ClientRequest,
    handler: Callable[[aiohttp.ClientRequest], Awaitable[aiohttp.ClientResponse]],
) -> aiohttp.ClientResponse:
    auth = req.headers.get("Authorization", "")
    if auth.startswith("Token "):
        req.headers["Authorization"] = "Bearer " + auth.removeprefix("Token ")
    return await handler(req)


def cloudflare_session() -> aiohttp.ClientSession:
    return aiohttp.ClientSession(middlewares=(bearer_auth_middleware,))


def cloudflare_url(settings: Settings, model: str) -> str:
    return CF_BASE.format(account=settings.cloudflare_account_id, model=model)


AZURE_VOICES = {"en-ZA": "en-ZA-LeahNeural", "af-ZA": "af-ZA-AdriNeural", "zu-ZA": "zu-ZA-ThandoNeural"}


@dataclass
class Speech:
    stt: stt.STT
    tts: tts.TTS
    provider: str

    def set_language(self, language: str) -> bool:
        """Switches the speaking voice. False if this provider can't speak it."""
        if self.provider == "azure" and language in AZURE_VOICES:
            from livekit.plugins import azure

            if isinstance(self.tts, azure.TTS):
                self.tts.update_options(voice=AZURE_VOICES[language], language=language)
            return True
        return language == "en-ZA"


def build_speech(settings: Settings, session: aiohttp.ClientSession | None = None) -> Speech:
    provider = settings.speech_provider.lower()
    if provider == "cloudflare":
        from livekit.plugins import deepgram

        http = session or cloudflare_session()
        return Speech(
            stt=deepgram.STT(
                model="nova-3",
                language="en",
                api_key=settings.cloudflare_api_token,
                base_url=cloudflare_url(settings, settings.cloudflare_stt_model),
                http_session=http,
                smart_format=True,
                numerals=True,
                keyterm=list(settings.stt_keyterms),
            ),
            tts=deepgram.TTS(
                model=settings.cloudflare_tts_voice,
                api_key=settings.cloudflare_api_token,
                base_url=cloudflare_url(settings, settings.cloudflare_tts_model),
                http_session=http,
            ),
            provider=provider,
        )
    if provider == "azure":
        from livekit.plugins import azure

        return Speech(
            stt=azure.STT(
                speech_key=settings.azure_speech_key,
                speech_region=settings.azure_speech_region,
                language=["en-ZA", "af-ZA", "zu-ZA"],
            ),
            tts=azure.TTS(
                speech_key=settings.azure_speech_key,
                speech_region=settings.azure_speech_region,
                voice=AZURE_VOICES["en-ZA"],
            ),
            provider=provider,
        )
    raise ValueError(f"Unknown SPEECH_PROVIDER {settings.speech_provider!r} (use cloudflare or azure)")
