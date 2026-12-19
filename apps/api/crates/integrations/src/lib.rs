//! Clients for outside services. Each one has a real implementation and a fake
//! one; the fake is used whenever the keys are missing, so nothing crashes in
//! development and tests never touch the network.

pub mod accounting;
pub mod crypto;
pub mod email;
pub mod payments;
pub mod whatsapp;

/// Why a provider call failed.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// Worth retrying later (timeouts, 5xx, rate limits).
    #[error("temporary failure: {0}")]
    Temporary(String),
    /// Retrying won't help (bad number, template not approved, bad key).
    #[error("permanent failure: {0}")]
    Permanent(String),
    /// The login or token was refused: someone has to connect again.
    #[error("not authorised: {0}")]
    Auth(String),
}

impl ProviderError {
    #[must_use]
    pub fn is_temporary(&self) -> bool {
        matches!(self, Self::Temporary(_))
    }

    pub(crate) fn from_status(status: reqwest::StatusCode, body: &str) -> Self {
        let msg = format!(
            "HTTP {status}: {}",
            body.chars().take(300).collect::<String>()
        );
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            Self::Temporary(msg)
        } else {
            Self::Permanent(msg)
        }
    }

    pub(crate) fn from_reqwest(e: &reqwest::Error) -> Self {
        Self::Temporary(e.to_string())
    }
}

pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .unwrap_or_default()
}
