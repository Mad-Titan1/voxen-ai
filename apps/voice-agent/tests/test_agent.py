from voice_agent.agent import caller_context, render_instructions
from voice_agent.tools import CallState


def test_prompt_renders_with_business_and_caller() -> None:
    state = CallState(call_id="c", from_e164=None)
    text = render_instructions("Mzansi Traders", caller_context(state))
    assert "Mzansi Traders" in text
    assert "Not identified yet" in text
    assert "Never calculate or invent a price" in text
