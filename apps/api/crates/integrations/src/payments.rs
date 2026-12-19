//! Payments: Paystack (subscriptions and payment links) and Yoco (payment links).
//!
//! Card details never pass through Voxen. We create a checkout on the provider's
//! own page, send the customer the link, and learn the result from a signed webhook.

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::{Sha256, Sha512};
use std::sync::{Arc, Mutex};

use crate::ProviderError;

/// A hosted checkout the customer opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    /// Provider's id for it (Paystack reference / Yoco checkout id).
    pub provider_ref: String,
    pub url: String,
}

/// What to charge.
#[derive(Debug, Clone)]
pub struct CheckoutReq {
    /// Our own unique reference; the provider echoes it back.
    pub reference: String,
    pub amount_cents: i64,
    /// Paystack needs an email for every transaction.
    pub email: String,
    /// Where the customer lands after paying.
    pub return_url: String,
    /// Echoed back in webhooks (e.g. `{"kind": "payment_link", "id": ...}`).
    pub metadata: Value,
    /// Paystack plan code, for subscriptions.
    pub plan: Option<String>,
}

// ---------- Paystack ----------

#[derive(Debug, Clone)]
pub struct Paystack {
    pub secret_key: String,
    pub base_url: String,
    http: reqwest::Client,
}

impl Paystack {
    #[must_use]
    pub fn new(secret_key: &str) -> Self {
        Self {
            secret_key: secret_key.into(),
            base_url: "https://api.paystack.co".into(),
            http: reqwest::Client::new(),
        }
    }

    /// Starts a transaction and returns the hosted payment page.
    ///
    /// # Errors
    /// Network failure or Paystack refusing the request.
    pub async fn initialize(&self, req: &CheckoutReq) -> Result<Checkout, ProviderError> {
        let mut body = json!({
            "email": req.email,
            "amount": req.amount_cents, // ZAR in cents
            "currency": "ZAR",
            "reference": req.reference,
            "callback_url": req.return_url,
            "metadata": req.metadata,
            "channels": ["card", "eft", "bank_transfer"],
        });
        if let Some(plan) = &req.plan {
            body["plan"] = json!(plan);
        }
        let res = self
            .http
            .post(format!("{}/transaction/initialize", self.base_url))
            .bearer_auth(&self.secret_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| ProviderError::from_reqwest(&e))?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ProviderError::Auth(
                "Paystack refused the secret key".into(),
            ));
        }
        if !status.is_success() {
            return Err(ProviderError::from_status(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Permanent(format!("Paystack sent bad JSON: {e}")))?;
        let url = v["data"]["authorization_url"].as_str();
        let reference = v["data"]["reference"].as_str();
        match (url, reference) {
            (Some(url), Some(r)) => Ok(Checkout {
                provider_ref: r.into(),
                url: url.into(),
            }),
            _ => Err(ProviderError::Permanent(
                "Paystack didn't return a payment page".into(),
            )),
        }
    }
}

/// Checks `x-paystack-signature`: hex HMAC-SHA512 of the raw body with the secret key.
#[must_use]
pub fn paystack_signature_ok(secret_key: &str, body: &[u8], signature: &str) -> bool {
    let Ok(sig) = hex::decode(signature.trim()) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(secret_key.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&sig).is_ok()
}

/// Signs a body the way Paystack does (tests).
#[must_use]
pub fn paystack_sign(secret_key: &str, body: &[u8]) -> String {
    let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(secret_key.as_bytes()) else {
        return String::new();
    };
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

// ---------- Yoco ----------

#[derive(Debug, Clone)]
pub struct Yoco {
    pub secret_key: String,
    pub base_url: String,
    http: reqwest::Client,
}

impl Yoco {
    #[must_use]
    pub fn new(secret_key: &str) -> Self {
        Self {
            secret_key: secret_key.into(),
            base_url: "https://payments.yoco.com/api".into(),
            http: reqwest::Client::new(),
        }
    }

    /// Creates a hosted checkout.
    ///
    /// # Errors
    /// Network failure or Yoco refusing the request.
    pub async fn create_checkout(&self, req: &CheckoutReq) -> Result<Checkout, ProviderError> {
        let res = self
            .http
            .post(format!("{}/checkouts", self.base_url))
            .bearer_auth(&self.secret_key)
            .header("Idempotency-Key", &req.reference)
            .json(&json!({
                "amount": req.amount_cents,
                "currency": "ZAR",
                "successUrl": req.return_url,
                "cancelUrl": req.return_url,
                "externalId": req.reference,
                "metadata": req.metadata,
            }))
            .send()
            .await
            .map_err(|e| ProviderError::from_reqwest(&e))?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::Auth("Yoco refused the secret key".into()));
        }
        if !status.is_success() {
            return Err(ProviderError::from_status(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Permanent(format!("Yoco sent bad JSON: {e}")))?;
        match (v["id"].as_str(), v["redirectUrl"].as_str()) {
            (Some(id), Some(url)) => Ok(Checkout {
                provider_ref: id.into(),
                url: url.into(),
            }),
            _ => Err(ProviderError::Permanent(
                "Yoco didn't return a checkout page".into(),
            )),
        }
    }
}

/// Checks a Yoco webhook (Standard Webhooks): `webhook-signature` holds one or more
/// `v1,<base64 HMAC-SHA256 of "{id}.{timestamp}.{body}">`; the secret is `whsec_<base64>`.
/// Rejects timestamps more than 5 minutes from `now`.
#[must_use]
pub fn yoco_signature_ok(
    secret: &str,
    id: &str,
    timestamp: &str,
    body: &[u8],
    signatures: &str,
    now: i64,
) -> bool {
    let Ok(ts) = timestamp.parse::<i64>() else {
        return false;
    };
    if (now - ts).abs() > 300 {
        return false;
    }
    let expected = yoco_sign(secret, id, timestamp, body);
    signatures.split(' ').any(|s| {
        s.strip_prefix("v1,")
            .is_some_and(|sig| constant_eq(sig.as_bytes(), expected.as_bytes()))
    })
}

/// Signs like Yoco (tests). Returns the base64 signature without the `v1,` prefix.
#[must_use]
pub fn yoco_sign(secret: &str, id: &str, timestamp: &str, body: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = b64
        .decode(secret.strip_prefix("whsec_").unwrap_or(secret))
        .unwrap_or_default();
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&key) else {
        return String::new();
    };
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    b64.encode(mac.finalize().into_bytes())
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------- fake ----------

/// Records checkouts instead of creating them (tests and development without keys).
#[derive(Debug, Clone, Default)]
pub struct FakePayments(pub Arc<Mutex<Vec<CheckoutReq>>>);

impl FakePayments {
    /// # Panics
    /// Never: a poisoned lock is recovered.
    pub fn created(&self) -> Vec<CheckoutReq> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn create(&self, req: &CheckoutReq, base: &str) -> Checkout {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(req.clone());
        Checkout {
            provider_ref: format!("fake-{}", req.reference),
            url: format!("{base}/pay/fake/{}", req.reference),
        }
    }
}

/// Which provider makes payment links.
#[derive(Debug, Clone)]
pub enum PaymentLinks {
    Yoco(Yoco),
    Paystack(Paystack),
    /// Pretend links that point back at the API's own `/pay/fake/...` page.
    Fake(FakePayments, String),
}

impl PaymentLinks {
    #[must_use]
    pub fn provider(&self) -> &'static str {
        match self {
            Self::Yoco(_) => "yoco",
            Self::Paystack(_) => "paystack",
            Self::Fake(..) => "fake",
        }
    }

    /// # Errors
    /// The provider refused or couldn't be reached.
    pub async fn create(&self, req: &CheckoutReq) -> Result<Checkout, ProviderError> {
        match self {
            Self::Yoco(y) => y.create_checkout(req).await,
            Self::Paystack(p) => p.initialize(req).await,
            Self::Fake(f, base) => Ok(f.create(req, base)),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn paystack_signatures() {
        let body = br#"{"event":"charge.success"}"#;
        let sig = paystack_sign("sk_test_x", body);
        assert!(paystack_signature_ok("sk_test_x", body, &sig));
        assert!(!paystack_signature_ok("sk_test_y", body, &sig));
        assert!(!paystack_signature_ok("sk_test_x", b"{}", &sig));
    }

    #[test]
    fn yoco_signatures() {
        let secret = "whsec_c2VjcmV0LWtleS1mb3ItdGVzdHM=";
        let body = br#"{"type":"payment.succeeded"}"#;
        let sig = yoco_sign(secret, "evt_1", "1700000000", body);
        let header = format!("v1,bogus v1,{sig}");
        assert!(yoco_signature_ok(
            secret,
            "evt_1",
            "1700000000",
            body,
            &header,
            1_700_000_100
        ));
        assert!(!yoco_signature_ok(
            secret,
            "evt_2",
            "1700000000",
            body,
            &header,
            1_700_000_100
        ));
        // Too old: replayed.
        assert!(!yoco_signature_ok(
            secret,
            "evt_1",
            "1700000000",
            body,
            &header,
            1_700_001_000
        ));
    }

    fn req() -> CheckoutReq {
        CheckoutReq {
            reference: "pl_123".into(),
            amount_cents: 12_345,
            email: "a@example.test".into(),
            return_url: "http://localhost:3000/paid".into(),
            metadata: json!({"kind": "payment_link"}),
            plan: None,
        }
    }

    #[tokio::test]
    async fn paystack_initialize() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transaction/initialize"))
            .and(header("authorization", "Bearer sk_test_x"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": true,
                "data": {"authorization_url": "https://checkout.paystack.com/abc", "reference": "pl_123"}
            })))
            .mount(&server)
            .await;
        let mut p = Paystack::new("sk_test_x");
        p.base_url = server.uri();
        let c = p.initialize(&req()).await.unwrap();
        assert_eq!(c.url, "https://checkout.paystack.com/abc");
        assert_eq!(c.provider_ref, "pl_123");
    }

    #[tokio::test]
    async fn yoco_checkout_and_bad_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/checkouts"))
            .and(header("authorization", "Bearer sk_live_ok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id": "ch_1", "redirectUrl": "https://c.yoco.com/checkout/ch_1"}),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/checkouts"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let mut y = Yoco::new("sk_live_ok");
        y.base_url = server.uri();
        assert_eq!(
            y.create_checkout(&req()).await.unwrap().provider_ref,
            "ch_1"
        );
        let mut bad = Yoco::new("nope");
        bad.base_url = server.uri();
        assert!(matches!(
            bad.create_checkout(&req()).await,
            Err(ProviderError::Auth(_))
        ));
    }
}
