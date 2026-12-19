"""Worker entrypoint.

`uv run voice-agent dev` starts a LiveKit worker in dev mode. If LiveKit keys are
not set yet, it checks the API is reachable, prints what is missing, and stays
idle instead of crashing, so `make dev` works before any accounts exist.
"""

from __future__ import annotations

import asyncio
import logging
import sys

from livekit.agents import AgentServer, cli

from voice_agent.agent import entrypoint, prewarm
from voice_agent.api_client import ApiClient
from voice_agent.config import Settings

logger = logging.getLogger("voxen")


async def _idle_without_livekit(settings: Settings) -> None:
    client = ApiClient(settings.api_base_url, settings.agent_service_token)
    try:
        health = await client.health()
        logger.info("API reachable at %s: %s", settings.api_base_url, health.get("status"))
    except Exception as exc:
        logger.warning("API not reachable at %s yet (%s)", settings.api_base_url, exc)
    finally:
        await client.aclose()
    logger.warning(
        "Voice agent in dev mode without call keys. Missing: %s. See docs/SETUP.md.",
        ", ".join(settings.missing_for_calls()),
    )
    while True:  # stay up so `make dev` keeps running; Ctrl+C to stop
        await asyncio.sleep(3600)


def build_server(settings: Settings) -> AgentServer:
    server = AgentServer(
        ws_url=settings.livekit_url,
        api_key=settings.livekit_api_key,
        api_secret=settings.livekit_api_secret,
        setup_fnc=prewarm,
    )
    # No agent_name: LiveKit dispatches the agent to every new room, which is what
    # the browser playground and SIP calls need while we have one agent.
    server.rtc_session(entrypoint)
    return server


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    settings = Settings()
    if settings.sentry_dsn:
        import sentry_sdk

        # Default settings send no personal data: transcripts and numbers stay in South Africa.
        sentry_sdk.init(dsn=settings.sentry_dsn, environment=settings.app_env)
    if not settings.livekit_configured:
        try:
            asyncio.run(_idle_without_livekit(settings))
        except KeyboardInterrupt:
            sys.exit(0)
        return
    cli.run_app(build_server(settings))


if __name__ == "__main__":
    main()
