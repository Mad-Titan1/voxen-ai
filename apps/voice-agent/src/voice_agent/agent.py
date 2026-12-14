"""The phone agent. Phase 0 only proves the worker can start and join a room.

Phase 2 adds the AgentSession (Azure STT/TTS, LLM, tools calling the Rust API).
"""

from __future__ import annotations

import logging

from livekit.agents import JobContext

logger = logging.getLogger("voxen.agent")


async def entrypoint(ctx: JobContext) -> None:
    await ctx.connect()
    logger.info("joined room %s (phase 0 stub: no conversation yet)", ctx.room.name)
