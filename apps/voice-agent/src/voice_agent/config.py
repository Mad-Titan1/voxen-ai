"""Settings from environment variables (see the repo's .env.example)."""

from __future__ import annotations

from pathlib import Path

from pydantic_settings import BaseSettings, SettingsConfigDict

_REPO_ROOT_ENV = Path(__file__).resolve().parents[4] / ".env"


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_file=(_REPO_ROOT_ENV, ".env"), extra="ignore")

    app_name: str = "Voxen"
    app_env: str = "development"
    sentry_dsn: str = ""
    api_base_url: str = "http://localhost:8080"
    agent_service_token: str = ""

    livekit_url: str = ""
    livekit_api_key: str = ""
    livekit_api_secret: str = ""

    # Phone number the test calls "dial" (the seed's Mzansi Traders number).
    default_dialled_number: str = "+27100000001"

    speech_provider: str = "cloudflare"  # cloudflare | azure
    cloudflare_account_id: str = ""
    cloudflare_api_token: str = ""
    cloudflare_stt_model: str = "@cf/deepgram/nova-3"
    cloudflare_tts_model: str = "@cf/deepgram/aura-2-en"
    cloudflare_tts_voice: str = "aura-2-thalia-en"
    # Words the recogniser should expect (brands, slang). Phase 3 loads these per supplier.
    stt_keyterms: tuple[str, ...] = ("Iwisa", "Sunfoil", "Handy Andy", "Knorrox", "Albany", "Joko", "spaza")

    azure_speech_key: str = ""
    azure_speech_region: str = ""

    llm_provider: str = "anthropic"
    llm_model: str = ""
    anthropic_api_key: str = ""
    google_api_key: str = ""
    openai_api_key: str = ""

    # A/B test: AB_PERCENT of calls use these instead (see variants.py).
    ab_percent: float = 0
    ab_llm_provider: str = ""
    ab_llm_model: str = ""
    ab_speech_provider: str = ""

    @property
    def livekit_configured(self) -> bool:
        return bool(self.livekit_url and self.livekit_api_key and self.livekit_api_secret)

    def missing_for_calls(self) -> list[str]:
        """Env vars still needed before real calls can work (phase 2)."""
        needed = {
            "LIVEKIT_URL": self.livekit_url,
            "LIVEKIT_API_KEY": self.livekit_api_key,
            "LIVEKIT_API_SECRET": self.livekit_api_secret,
            "AGENT_SERVICE_TOKEN": self.agent_service_token,
        }
        if self.speech_provider == "cloudflare":
            needed["CLOUDFLARE_ACCOUNT_ID"] = self.cloudflare_account_id
            needed["CLOUDFLARE_API_TOKEN"] = self.cloudflare_api_token
        else:
            needed["AZURE_SPEECH_KEY"] = self.azure_speech_key
            needed["AZURE_SPEECH_REGION"] = self.azure_speech_region
        llm_key = {
            "anthropic": ("ANTHROPIC_API_KEY", self.anthropic_api_key),
            "google": ("GOOGLE_API_KEY", self.google_api_key),
            "openai": ("OPENAI_API_KEY", self.openai_api_key),
        }.get(self.llm_provider)
        if llm_key:
            needed[llm_key[0]] = llm_key[1]
        return [name for name, value in needed.items() if not value]
