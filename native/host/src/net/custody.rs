//! Sealed secret custody envelopes for warm bot migration.
//!
//! Law I8 (`no_secret_in_log_or_bundle`): secret values NEVER appear in `events.jsonl`,
//! ops, `jl` journal frames, or staged file bundles. Instead, a keeper machine seals each
//! secret value to the target machine's shared/derived key using AES-256-GCM with
//! length-prefixed AAD bound strictly to `(bid, term, name)` and a CSPRNG 96-bit nonce
//! (`seal_secret_random`), so a relay sees only ciphertext and a sealed envelope cannot
//! be replayed for another bot, lease term, or secret name.

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedCustodyEnvelope {
    pub bid: String,
    pub term: u64,
    pub name: String,
    /// 12-byte CSPRNG nonce, hex-encoded.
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

/// Length-prefixed AAD over `(bid, term, name)` — prevents delimiter ambiguity.
fn custody_aad(bid: &str, term: u64, name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + bid.len() + name.len());
    out.extend_from_slice(b"bp-custody-v1");
    out.extend_from_slice(&(bid.len() as u32).to_be_bytes());
    out.extend_from_slice(bid.as_bytes());
    out.extend_from_slice(&term.to_be_bytes());
    out.extend_from_slice(&(name.len() as u32).to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    out
}

/// Derive a 32-byte sealing key from a shared secret (e.g. X25519 ECDH output) and target `mid`.
pub fn derive_sealing_key(shared_secret: &[u8], target_mid: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"bp-custody-key-v1");
    h.update(&(shared_secret.len() as u32).to_be_bytes());
    h.update(shared_secret);
    h.update(&(target_mid.len() as u32).to_be_bytes());
    h.update(target_mid.as_bytes());
    h.finalize().into()
}

/// Production entrypoint: seal a secret value using a fresh OS CSPRNG 96-bit nonce.
pub fn seal_secret_random(
    key: &[u8; 32],
    bid: &str,
    term: u64,
    name: &str,
    plaintext: &[u8],
) -> Result<SealedCustodyEnvelope, CustodyError> {
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    seal_secret_with_nonce(key, &nonce, bid, term, name, plaintext)
}

/// Deterministic helper (for test vectors) taking an explicit 96-bit nonce.
pub fn seal_secret_with_nonce(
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
/// match both the envelope metadata and the authenticated length-prefixed AES-GCM AAD.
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
    fn sealed_custody_roundtrips_with_csprng_nonces_and_length_prefixed_aad() {
        let key = derive_sealing_key(b"shared-x25519-secret", "mid-target");
        let secret_val = b"sk-test-super-secret-value";

        let env1 = seal_secret_random(&key, "B01BOT", 5, "github-token", secret_val).unwrap();
        let env2 = seal_secret_random(&key, "B01BOT", 5, "github-token", secret_val).unwrap();
        // Fresh CSPRNG nonces must differ.
        assert_ne!(env1.nonce_hex, env2.nonce_hex);

        // Ciphertext must never contain plaintext secret (law I8).
        let json = serde_json::to_string(&env1).unwrap();
        assert!(!json.contains("sk-test-super-secret-value"));

        // Exact context opens cleanly.
        let pt = open_secret(&key, &env1, "B01BOT", 5, "github-token").unwrap();
        assert_eq!(pt, secret_val);

        // Length-prefixed AAD prevents `|` ambiguity between bid and name.
        assert_ne!(custody_aad("a|b", 1, "c"), custody_aad("a", 1, "b|c"));

        // Wrong term, bot, or name is rejected (ContextMismatch or AAD OpenFailed).
        assert_eq!(
            open_secret(&key, &env1, "B01BOT", 6, "github-token"),
            Err(CustodyError::ContextMismatch)
        );
        let mut forged_term = env1.clone();
        forged_term.term = 6;
        assert_eq!(
            open_secret(&key, &forged_term, "B01BOT", 6, "github-token"),
            Err(CustodyError::OpenFailed)
        );
    }
}
