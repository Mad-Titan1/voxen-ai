"""Settings from environment variables (see the repo's .env.example)."""

from __future__ import annotations

from pathlib import Path

from pydantic_settings import BaseSettings, SettingsConfigDict

_REPO_ROOT_ENV = Path(__file__).resolve().parents[4] / ".env"


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_file=(_REPO_ROOT_ENV, ".env"), extra="ignore")

    app_name: str = "Voxen"
    api_base_url: str = "http://localhost:8080"
    agent_service_token: str = ""

    livekit_url: str = ""
    livekit_api_key: str = ""
    livekit_api_secret: str = ""

    azure_speech_key: str = ""
    azure_speech_region: str = ""

    llm_provider: str = "anthropic"
    llm_model: str = ""

    @property
    def livekit_configured(self) -> bool:
        return bool(self.livekit_url and self.livekit_api_key and self.livekit_api_secret)

    def missing_for_calls(self) -> list[str]:
        """Env vars still needed before real calls can work (phase 2)."""
        needed = {
            "LIVEKIT_URL": self.livekit_url,
            "LIVEKIT_API_KEY": self.livekit_api_key,
            "LIVEKIT_API_SECRET": self.livekit_api_secret,
            "AZURE_SPEECH_KEY": self.azure_speech_key,
            "AZURE_SPEECH_REGION": self.azure_speech_region,
            "AGENT_SERVICE_TOKEN": self.agent_service_token,
        }
        return [name for name, value in needed.items() if not value]
