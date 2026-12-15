import pytest

from voice_agent.agent import LANGUAGES, caller_context, render_instructions
from voice_agent.config import Settings
from voice_agent.speech import build_speech
from voice_agent.tools import CallState
from voice_agent.variants import pick_variant


@pytest.mark.parametrize("language", LANGUAGES)
def test_prompt_renders_in_every_language(language: str) -> None:
    state = CallState(call_id="c", from_e164=None)
    text = render_instructions("Mzansi Traders", caller_context(state), language)
    assert "Mzansi Traders" in text
    assert "Never calculate or invent a price" in text
    assert "{" not in text


def test_afrikaans_and_zulu_prompts_say_so() -> None:
    assert "Afrikaans" in render_instructions("X", "y", "af-ZA")
    assert "isiZulu" in render_instructions("X", "y", "zu-ZA")


def _settings(monkeypatch: pytest.MonkeyPatch, **env: str) -> Settings:
    monkeypatch.setitem(Settings.model_config, "env_file", None)
    for k, v in env.items():
        monkeypatch.setenv(k, v)
    return Settings()


async def test_cloudflare_cannot_switch_to_afrikaans(monkeypatch: pytest.MonkeyPatch) -> None:
    speech = build_speech(_settings(monkeypatch, CLOUDFLARE_ACCOUNT_ID="a", CLOUDFLARE_API_TOKEN="t"))
    assert speech.set_language("en-ZA")
    assert not speech.set_language("af-ZA")


async def test_azure_switches_voice(monkeypatch: pytest.MonkeyPatch) -> None:
    speech = build_speech(
        _settings(monkeypatch, SPEECH_PROVIDER="azure", AZURE_SPEECH_KEY="k", AZURE_SPEECH_REGION="r")
    )
    assert speech.set_language("zu-ZA")


def test_ab_variant(monkeypatch: pytest.MonkeyPatch) -> None:
    s = _settings(monkeypatch, AB_PERCENT="30", AB_LLM_PROVIDER="google")
    assert pick_variant(s, roll=10)[0] == "B"
    assert pick_variant(s, roll=10)[1].llm_provider == "google"
    assert pick_variant(s, roll=50)[0] == "A"
    plain = _settings(monkeypatch, AB_PERCENT="100", AB_LLM_PROVIDER="")
    assert pick_variant(plain, roll=0)[0] == "A"
