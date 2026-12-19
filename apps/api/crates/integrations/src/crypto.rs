//! Small, boring crypto helpers: random tokens, hashing, encryption at rest
//! (AES-256-GCM with `ENCRYPTION_KEY`) and TOTP for two-factor sign-in.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// 256 random bits as 64 hex characters (from the OS random source).
#[must_use]
pub fn random_token() -> String {
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let c = uuid::Uuid::new_v4();
    let mut bytes = Vec::with_capacity(48);
    bytes.extend_from_slice(a.as_bytes());
    bytes.extend_from_slice(b.as_bytes());
    bytes.extend_from_slice(c.as_bytes());
    // v4 UUIDs carry 122 random bits each; hashing mixes 366 bits into 256.
    hex::encode(Sha256::digest(&bytes))
}

/// SHA-256 hex. Store this, never the token itself.
#[must_use]
pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("ENCRYPTION_KEY must be 32 bytes, base64-encoded (run `make secrets`)")]
    BadKey,
    #[error("could not decrypt: wrong key or damaged data")]
    Decrypt,
}

/// Encrypts secrets (OAuth tokens, TOTP seeds) before they go in the database.
#[derive(Clone)]
pub struct Sealer {
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealer(..)")
    }
}

impl Sealer {
    /// # Errors
    /// The key isn't 32 bytes of base64.
    pub fn from_base64(key: &str) -> Result<Self, CryptoError> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(key.trim())
            .map_err(|_| CryptoError::BadKey)?;
        let cipher = Aes256Gcm::new_from_slice(&raw).map_err(|_| CryptoError::BadKey)?;
        Ok(Self { cipher })
    }

    /// nonce (12 bytes) || ciphertext+tag.
    ///
    /// # Errors
    /// Never in practice; kept for the API's sake.
    pub fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let n = uuid::Uuid::new_v4();
        let nonce_bytes: [u8; 12] = n.as_bytes()[..12]
            .try_into()
            .map_err(|_| CryptoError::Decrypt)?;
        let nonce = Nonce::from(nonce_bytes);
        let mut out = nonce_bytes.to_vec();
        out.extend(
            self.cipher
                .encrypt(&nonce, plain)
                .map_err(|_| CryptoError::Decrypt)?,
        );
        Ok(out)
    }

    /// # Errors
    /// Wrong key or tampered data.
    pub fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if sealed.len() < 12 {
            return Err(CryptoError::Decrypt);
        }
        let (n, ct) = sealed.split_at(12);
        let nonce_bytes: [u8; 12] = n.try_into().map_err(|_| CryptoError::Decrypt)?;
        self.cipher
            .decrypt(&Nonce::from(nonce_bytes), ct)
            .map_err(|_| CryptoError::Decrypt)
    }
}

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding (what authenticator apps expect).
#[must_use]
pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buf: u32 = 0;
    let mut bits = 0;
    for &b in data {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(B32[((buf >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(B32[((buf << (5 - bits)) & 31) as usize]));
    }
    out
}

/// A new 160-bit TOTP secret.
#[must_use]
pub fn new_totp_secret() -> Vec<u8> {
    let mut v = uuid::Uuid::new_v4().as_bytes().to_vec();
    v.extend_from_slice(&uuid::Uuid::new_v4().as_bytes()[..4]);
    v
}

/// RFC 6238 code (SHA-1, 6 digits, 30 s) for a Unix time.
#[must_use]
pub fn totp_at(secret: &[u8], unix_secs: i64) -> String {
    let counter = u64::try_from(unix_secs.max(0) / 30).unwrap_or(0);
    let Ok(mut mac) = Hmac::<sha1::Sha1>::new_from_slice(secret) else {
        return String::new();
    };
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = usize::from(h[h.len() - 1] & 0x0f);
    let bin = (u32::from(h[off] & 0x7f) << 24)
        | (u32::from(h[off + 1]) << 16)
        | (u32::from(h[off + 2]) << 8)
        | u32::from(h[off + 3]);
    format!("{:06}", bin % 1_000_000)
}

/// Accepts the current code and one step either side (clock drift).
#[must_use]
pub fn totp_check(secret: &[u8], code: &str, unix_secs: i64) -> bool {
    let code = code.trim().replace(' ', "");
    code.len() == 6 && (-1..=1).any(|step| totp_at(secret, unix_secs + step * 30) == code)
}

/// `otpauth://` link for the QR code.
#[must_use]
pub fn totp_uri(secret: &[u8], issuer: &str, account: &str) -> String {
    let enc = |s: &str| {
        s.replace(' ', "%20")
            .replace(':', "%3A")
            .replace('@', "%40")
    };
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits=6&period=30",
        enc(issuer),
        enc(account),
        base32_encode(secret),
        enc(issuer)
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vectors() {
        // RFC 6238 appendix B, SHA-1 seed "12345678901234567890", last 6 digits.
        let secret = b"12345678901234567890";
        assert_eq!(totp_at(secret, 59), "287082");
        assert_eq!(totp_at(secret, 1_111_111_109), "081804");
        assert_eq!(totp_at(secret, 2_000_000_000), "279037");
        assert!(totp_check(secret, "287 082", 59 + 30));
        assert!(!totp_check(secret, "287082", 59 + 90));
    }

    #[test]
    fn base32() {
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32_encode(b"f"), "MY");
    }

    #[test]
    fn seal_round_trip() {
        let key = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
        let s = Sealer::from_base64(&key).unwrap();
        let sealed = s.seal(b"refresh-token").unwrap();
        assert_eq!(s.open(&sealed).unwrap(), b"refresh-token");
        let mut bad = sealed.clone();
        bad[20] ^= 1;
        assert!(s.open(&bad).is_err());
        assert!(Sealer::from_base64("short").is_err());
        assert_ne!(random_token(), random_token());
        assert_eq!(random_token().len(), 64);
    }
}
