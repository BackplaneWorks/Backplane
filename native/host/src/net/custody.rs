//! Sealed secret custody envelopes for warm bot migration.
//!
//! Law I8 (`no_secret_in_log_or_bundle`): secret values NEVER appear in `events.jsonl`,
//! ops, `jl` journal frames, or staged file bundles. Instead, a keeper machine seals each
//! secret value to the target machine's shared/derived key using AES-256-GCM with AAD bound
//! strictly to `bid|term|name`, so a relay sees only ciphertext and a sealed envelope cannot
//! be replayed for another bot, lease term, or secret name.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedCustodyEnvelope {
    pub bid: String,
    pub term: u64,
    pub name: String,
    /// 12-byte random/unique nonce, hex-encoded.
    pub nonce_hex: String,
    /// AES-256-GCM ciphertext + 16-byte authentication tag, hex-encoded.
    pub ciphertext_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustodyError {
    InvalidKey,
    InvalidNonce,
    SealFailed,
    OpenFailed,
    ContextMismatch,
}

fn custody_aad(bid: &str, term: u64, name: &str) -> Vec<u8> {
    format!("bp-custody-v1|{bid}|{term}|{name}").into_bytes()
}

/// Derive a 32-byte sealing key from a shared secret (e.g. X25519 ECDH output) and target `mid`.
pub fn derive_sealing_key(shared_secret: &[u8], target_mid: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"bp-custody-key-v1");
    h.update(shared_secret);
    h.update(target_mid.as_bytes());
    h.finalize().into()
}

/// Seal a secret value for `(bid, term, name)` using AES-256-GCM with strict AAD binding.
pub fn seal_secret(
    key: &[u8; 32],
    nonce: &[u8; 12],
    bid: &str,
    term: u64,
    name: &str,
    plaintext: &[u8],
) -> Result<SealedCustodyEnvelope, CustodyError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CustodyError::InvalidKey)?;
    let aad = custody_aad(bid, term, name);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| CustodyError::SealFailed)?;
    Ok(SealedCustodyEnvelope {
        bid: bid.to_string(),
        term,
        name: name.to_string(),
        nonce_hex: hex::encode(nonce),
        ciphertext_hex: hex::encode(ct),
    })
}

/// Open a sealed custody envelope, verifying that `(expected_bid, expected_term, expected_name)`
/// match both the envelope metadata and the authenticated AES-GCM AAD.
pub fn open_secret(
    key: &[u8; 32],
    env: &SealedCustodyEnvelope,
    expected_bid: &str,
    expected_term: u64,
    expected_name: &str,
) -> Result<Vec<u8>, CustodyError> {
    if env.bid != expected_bid || env.term != expected_term || env.name != expected_name {
        return Err(CustodyError::ContextMismatch);
    }
    let nonce_bytes = hex::decode(&env.nonce_hex).map_err(|_| CustodyError::InvalidNonce)?;
    if nonce_bytes.len() != 12 {
        return Err(CustodyError::InvalidNonce);
    }
    let ct = hex::decode(&env.ciphertext_hex).map_err(|_| CustodyError::OpenFailed)?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CustodyError::InvalidKey)?;
    let aad = custody_aad(expected_bid, expected_term, expected_name);
    cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload { msg: &ct, aad: &aad },
        )
        .map_err(|_| CustodyError::OpenFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_custody_roundtrips_and_binds_aad_to_bid_term_name() {
        let key = derive_sealing_key(b"shared-x25519-secret", "mid-target");
        let nonce = [7u8; 12];
        let secret_val = b"sk-test-super-secret-value";

        let env = seal_secret(&key, &nonce, "B01BOT", 5, "github-token", secret_val).unwrap();
        // Ciphertext must never contain plaintext secret (law I8).
        let json = serde_json::to_string(&env).unwrap();
        assert!(!json.contains("sk-test-super-secret-value"));

        // Exact context opens cleanly.
        let pt = open_secret(&key, &env, "B01BOT", 5, "github-token").unwrap();
        assert_eq!(pt, secret_val);

        // Wrong term, bot, or name is rejected (ContextMismatch or AAD OpenFailed).
        assert_eq!(
            open_secret(&key, &env, "B01BOT", 6, "github-token"),
            Err(CustodyError::ContextMismatch)
        );
        let mut forged_term = env.clone();
        forged_term.term = 6;
        assert_eq!(
            open_secret(&key, &forged_term, "B01BOT", 6, "github-token"),
            Err(CustodyError::OpenFailed)
        );
    }
}
