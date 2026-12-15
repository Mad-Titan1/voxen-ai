"""Never lose an order: if the API can't be reached, what the caller ordered is
written to a local file (one JSON object per line) for staff to pick up, and
the agent tells the caller the team will confirm it.

`VOXEN_FALLBACK_DIR` sets the folder (default `.fallback-orders` next to the
agent). The dashboard imports these files in phase 6; until then they are a
plain, readable record.
"""

from __future__ import annotations

import json
import os
from datetime import UTC, datetime
from pathlib import Path
from typing import Any


def fallback_dir() -> Path:
    return Path(os.environ.get("VOXEN_FALLBACK_DIR", ".fallback-orders"))


def save_fallback_order(record: dict[str, Any], folder: Path | None = None) -> Path:
    folder = folder or fallback_dir()
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / f"{datetime.now(UTC):%Y-%m-%d}.jsonl"
    line = json.dumps({"saved_at": datetime.now(UTC).isoformat(), **record}, ensure_ascii=False)
    with path.open("a", encoding="utf-8") as f:
        f.write(line + "\n")
        f.flush()
        os.fsync(f.fileno())
    return path
