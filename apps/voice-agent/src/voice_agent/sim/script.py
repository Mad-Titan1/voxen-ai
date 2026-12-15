"""The YAML format for one scripted caller. See tests/sim-calls/README.md."""

from __future__ import annotations

from pathlib import Path
from typing import Literal

import yaml
from pydantic import BaseModel, ConfigDict, Field

Outcome = Literal["awaiting_confirmation", "on_hold", "handoff", "no_order"]


class Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", frozen=True)


class Say(Strict):
    """The caller asks for a product."""

    say: str
    qty: int = 1
    want: str | None = None  # SKU the caller means; None = nonsense the agent can't match
    alt_say: str | None = None  # said if the agent didn't understand the first time
    accept_substitute: bool = False


class Change(Strict):
    change_line: int
    qty: int


class Remove(Strict):
    remove_line: int


class Usual(Strict):
    usual: Literal[True] = True


class AskPrice(Strict):
    """The caller only wants a price. The quoted price is checked against the oracle."""

    ask_price: str  # spoken product name
    want: str


Step = Say | Change | Remove | Usual | AskPrice


class ExpectedLine(Strict):
    sku: str
    qty: int


class Expect(Strict):
    outcome: Outcome
    hold_reason: str | None = None
    handoff_reason: str | None = None
    lines: list[ExpectedLine] = Field(default_factory=list[ExpectedLine])


class Script(Strict):
    id: str
    category: str
    description: str = ""
    caller: str | None  # E.164, or None for a withheld number
    account_code: str | None = None  # said when the number isn't recognised
    language: Literal["en-ZA", "af-ZA", "zu-ZA"] = "en-ZA"
    steps: list[Step]
    end: Literal["submit", "hang_up"] = "submit"
    expect: Expect


def load_scripts(folder: Path) -> list[Script]:
    scripts: list[Script] = []
    for path in sorted(folder.rglob("*.yaml")):
        data = yaml.safe_load(path.read_text(encoding="utf-8"))
        scripts.append(Script.model_validate(data))
    ids = [s.id for s in scripts]
    dupes = {i for i in ids if ids.count(i) > 1}
    if dupes:
        raise ValueError(f"duplicate script ids: {sorted(dupes)}")
    return scripts
