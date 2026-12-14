import pytest

from voice_agent.config import Settings
from voice_agent.main import build_server


@pytest.fixture(autouse=True)
def _no_env(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in ("LIVEKIT_URL", "LIVEKIT_API_KEY", "LIVEKIT_API_SECRET"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setitem(Settings.model_config, "env_file", None)


def test_missing_keys_are_reported() -> None:
    s = Settings()
    assert not s.livekit_configured
    assert "LIVEKIT_URL" in s.missing_for_calls()


def test_configured_when_all_livekit_keys_set(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("LIVEKIT_URL", "wss://example.livekit.cloud")
    monkeypatch.setenv("LIVEKIT_API_KEY", "test-key")
    monkeypatch.setenv("LIVEKIT_API_SECRET", "test-secret")
    s = Settings()
    assert s.livekit_configured
    assert build_server(s) is not None
