"""A scripted English order in text, no LiveKit or speech keys needed.

Runs the same tools the LLM uses against the real API, the way a caller
ordering three products would. `make text-call` (API must be running).
"""

from __future__ import annotations

import asyncio
import sys

from voice_agent.api_client import ApiClient
from voice_agent.config import Settings
from voice_agent.tools import CallState, CallTools

SCRIPT: list[tuple[str, int]] = [
    ("coke two litre", 2),
    ("iwisa ten kilo", 3),
    ("sunlight liquid seven fifty", 4),
]


async def run(caller: str) -> int:
    s = Settings()
    api = ApiClient(s.api_base_url, s.agent_service_token)
    try:
        start = await api.start_call(s.default_dialled_number, caller)
        print("AGENT:", start["greeting"])
        state = CallState(call_id=str(start["call_id"]), from_e164=caller)
        tools = CallTools(api, state)
        who = await api.identify(state.call_id, caller)
        tools.apply_identity(who)
        print("AGENT:", who["say"])
        for spoken, qty in SCRIPT:
            print(f"CALLER: {qty} {spoken}")
            found = await tools.search_products(spoken)
            print("  search:", found.splitlines()[0])
            if not state.last_matches:
                print("AGENT: no match, would ask the caller")
                continue
            # A real call asks when not confident; the script takes the top option.
            print("AGENT:", await tools.add_line(str(state.last_matches[0]["product_id"]), qty, spoken))
        print("AGENT:", (await tools.read_back_order()).splitlines()[0])
        print("CALLER: yes, that's right")
        print("AGENT:", await tools.submit_order())
        await api.end_call(state.call_id, "order", "Scripted text call")
        return 0
    finally:
        await api.aclose()


def main() -> None:
    caller = sys.argv[1] if len(sys.argv) > 1 else "+27710000003"
    sys.exit(asyncio.run(run(caller)))


if __name__ == "__main__":
    main()
