// SPDX-License-Identifier: GPL-3.0-only
//! Xbox request signing using the P-256 private key delivered by the launcher.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use p256::ecdsa::{Signature, SigningKey as P256SigningKey, signature::hazmat::PrehashSigner};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

use crate::abi::HResult;
use crate::abi::{E_FAIL, E_INVALIDARG};

const WINDOWS_TO_UNIX_EPOCH_SECONDS: u64 = 11_644_473_600;
const FILETIME_TICKS_PER_SECOND: u64 = 10_000_000;
#[cfg(test)]
const DEFAULT_POLICY_VERSION: u32 = 1;
const SIGNATURE_BYTES: usize = 64;
const HEADER_BYTES: usize = 4 + 8 + SIGNATURE_BYTES;
const BCRYPT_ECDSA_PRIVATE_P256_MAGIC: u32 = 0x3253_4345;
const BCRYPT_ECC_KEY_SIZE: usize = 32;
const BCRYPT_P256_PRIVATE_BLOB_SIZE: usize = 8 + 3 * BCRYPT_ECC_KEY_SIZE;

pub struct SigningKey {
    inner: P256SigningKey,
}

impl SigningKey {
    /// Imports a `BCRYPT_ECCPRIVATE_BLOB` produced by the launcher's
    /// `bcrypt_private_blob` (magic, cbKey, X, Y, D).
    pub fn from_bcrypt_blob(mut blob: Vec<u8>) -> Result<Self, String> {
        if blob.len() != BCRYPT_P256_PRIVATE_BLOB_SIZE {
            blob.zeroize();
            return Err("invalid P-256 private key blob length".to_string());
        }
        let magic = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]);
        let key_size = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]);
        if magic != BCRYPT_ECDSA_PRIVATE_P256_MAGIC
            || key_size as usize != BCRYPT_ECC_KEY_SIZE
        {
            blob.zeroize();
            return Err("unexpected P-256 private key blob header".to_string());
        }
        let private_start = 8 + 2 * BCRYPT_ECC_KEY_SIZE;
        let mut scalar = [0u8; BCRYPT_ECC_KEY_SIZE];
        scalar.copy_from_slice(&blob[private_start..private_start + BCRYPT_ECC_KEY_SIZE]);
        blob.zeroize();
        let inner = P256SigningKey::from_slice(&scalar)
            .map_err(|_| "invalid P-256 private scalar".to_string());
        scalar.zeroize();
        inner.map(|inner| Self { inner })
    }

    /// Signs an Xbox Live policy request. The format matches the Windows
    /// runtime's `Signature` header: policy version, Windows FILETIME,
    /// uppercase method, request target, authorization, optional policy header
    /// values, and the (bounded) body, each terminated by a NUL byte.
    pub fn sign_request(
        &self,
        version: u32,
        method: &str,
        request_target: &str,
        authorization: &str,
        policy_header_values: &[&str],
        body: &[u8],
    ) -> Result<String, HResult> {
        if method.is_empty()
            || request_target.is_empty()
            || !method.is_ascii()
            || !request_target.is_ascii()
        {
            return Err(E_INVALIDARG);
        }
        let timestamp = current_filetime();
        let mut method_upper = method.as_bytes().to_ascii_uppercase();

        let mut hash = Sha256::new();
        hash.update(version.to_be_bytes());
        hash.update([0]);
        hash.update(timestamp.to_be_bytes());
        hash.update([0]);
        hash.update(&method_upper);
        hash.update([0]);
        hash.update(request_target.as_bytes());
        hash.update([0]);
        hash.update(authorization.as_bytes());
        hash.update([0]);
        for value in policy_header_values {
            hash.update(value.as_bytes());
            hash.update([0]);
        }
        hash.update(body);
        hash.update([0]);
        method_upper.zeroize();

        let digest = hash.finalize();
        let signature: Signature = self
            .inner
            .sign_prehash(&digest[..])
            .map_err(|_| E_FAIL)?;
        let mut header = [0u8; HEADER_BYTES];
        header[..4].copy_from_slice(&version.to_be_bytes());
        header[4..12].copy_from_slice(&timestamp.to_be_bytes());
        header[12..].copy_from_slice(&signature.to_bytes()[..]);
        let encoded = Zeroizing::new(STANDARD.encode(header));
        header.zeroize();
        Ok(encoded.to_string())
    }
}

fn current_filetime() -> u64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    WINDOWS_TO_UNIX_EPOCH_SECONDS
        .saturating_add(duration.as_secs())
        .saturating_mul(FILETIME_TICKS_PER_SECOND)
        .saturating_add(u64::from(duration.subsec_nanos()) / 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_key() -> SigningKey {
        let mut blob = Vec::with_capacity(BCRYPT_P256_PRIVATE_BLOB_SIZE);
        blob.extend_from_slice(&BCRYPT_ECDSA_PRIVATE_P256_MAGIC.to_le_bytes());
        blob.extend_from_slice(&(BCRYPT_ECC_KEY_SIZE as u32).to_le_bytes());
        // Public coordinates are not needed for signing; fill with non-zero bytes.
        blob.extend_from_slice(&[1u8; BCRYPT_ECC_KEY_SIZE]);
        blob.extend_from_slice(&[2u8; BCRYPT_ECC_KEY_SIZE]);
        blob.extend_from_slice(&[3u8; BCRYPT_ECC_KEY_SIZE]);
        SigningKey::from_bcrypt_blob(blob).expect("fixture key should import")
    }

    #[test]
    fn rejects_malformed_private_blob() {
        assert!(SigningKey::from_bcrypt_blob(vec![0u8; 10]).is_err());
    }

    #[test]
    fn signature_header_has_expected_shape() {
        let key = fixture_key();
        let encoded = key
            .sign_request(DEFAULT_POLICY_VERSION, "POST", "/xsts/authorize", "", &[], b"{}")
            .expect("signing should succeed");
        let decoded = STANDARD.decode(encoded).expect("base64 header");
        assert_eq!(decoded.len(), HEADER_BYTES);
        assert_eq!(&decoded[..4], &1u32.to_be_bytes());
    }
}
