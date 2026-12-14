"""Cloudflare adapter: Bearer auth rewrite and provider selection."""

import aiohttp
import pytest
from aiohttp import web

from voice_agent.config import Settings
from voice_agent.speech import build_speech, cloudflare_session, cloudflare_url


async def test_middleware_rewrites_token_to_bearer_for_websockets() -> None:
    seen: list[str] = []

    async def ws_handler(request: web.Request) -> web.WebSocketResponse:
        seen.append(request.headers.get("Authorization", ""))
        ws = web.WebSocketResponse()
        await ws.prepare(request)
        await ws.close()
        return ws

    app = web.Application()
    app.router.add_get("/ws", ws_handler)
    runner = web.AppRunner(app)
    await runner.setup()
    site = web.TCPSite(runner, "127.0.0.1", 0)
    await site.start()
    port = site._server.sockets[0].getsockname()[1]  # type: ignore[union-attr]
    try:
        async with cloudflare_session() as session:
            ws = await session.ws_connect(
                f"http://127.0.0.1:{port}/ws", headers={"Authorization": "Token abc"}
            )
            await ws.close()
    finally:
        await runner.cleanup()
    assert seen == ["Bearer abc"]


def _settings(monkeypatch: pytest.MonkeyPatch, **env: str) -> Settings:
    monkeypatch.setitem(Settings.model_config, "env_file", None)
    for k, v in env.items():
        monkeypatch.setenv(k, v)
    return Settings()


async def test_cloudflare_is_default_and_points_at_workers_ai(monkeypatch: pytest.MonkeyPatch) -> None:
    s = _settings(monkeypatch, CLOUDFLARE_ACCOUNT_ID="acct", CLOUDFLARE_API_TOKEN="tok")
    assert s.speech_provider == "cloudflare"
    assert cloudflare_url(s, s.cloudflare_stt_model) == (
        "https://api.cloudflare.com/client/v4/accounts/acct/ai/run/@cf/deepgram/nova-3"
    )
    async with aiohttp.ClientSession() as http:
        speech = build_speech(s, session=http)
        assert speech.provider == "cloudflare"


def test_unknown_provider_is_rejected(monkeypatch: pytest.MonkeyPatch) -> None:
    s = _settings(monkeypatch, SPEECH_PROVIDER="nope")
    with pytest.raises(ValueError, match="SPEECH_PROVIDER"):
        build_speech(s)
