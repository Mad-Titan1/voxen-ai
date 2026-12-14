"""Typed async client for the Rust API. Phase 0: health only."""

from __future__ import annotations

from typing import Any

import httpx


class ApiClient:
    def __init__(self, base_url: str, service_token: str, *, timeout_s: float = 3.0) -> None:
        headers = {"authorization": f"Bearer {service_token}"} if service_token else {}
        self._http = httpx.AsyncClient(base_url=base_url, headers=headers, timeout=timeout_s)

    async def health(self) -> dict[str, Any]:
        res = await self._http.get("/health")
        res.raise_for_status()
        body: dict[str, Any] = res.json()
        return body

    async def aclose(self) -> None:
        await self._http.aclose()
