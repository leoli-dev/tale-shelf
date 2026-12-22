//! 将信封元数据和密文一起保存，用附加认证数据（AAD）将每个值绑定到对应的服务商和版本 UUID。
use crate::crypto::{CredentialIdentity, EncryptedCredential, MasterKeyRing};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version_id: String,
    envelope_version: u32,
    key_version: u64,
    nonce: Vec<u8>,
    auth_tag: Vec<u8>,
    ciphertext: Vec<u8>,
}
pub fn encrypt(
    ring: &MasterKeyRing,
    id: Uuid,
    kind: &str,
    secret: &str,
) -> Result<Vec<u8>, crate::crypto::CryptoError> {
    let version_id = Uuid::new_v4();
    let identity = CredentialIdentity::new(id, version_id, kind, "", 1)?;
    let e = ring.encrypt(&identity, secret.as_bytes())?;
    serde_json::to_vec(&Stored {
        version_id: version_id.to_string(),
        envelope_version: e.envelope_version,
        key_version: e.key_version,
        nonce: e.nonce.to_vec(),
        auth_tag: e.auth_tag.to_vec(),
        ciphertext: e.ciphertext,
    })
    .map_err(|_| crate::crypto::CryptoError::InvalidInput)
}
pub fn decrypt(
    ring: &MasterKeyRing,
    id: Uuid,
    kind: &str,
    bytes: &[u8],
) -> Result<Zeroizing<String>, crate::crypto::CryptoError> {
    let s: Stored =
        serde_json::from_slice(bytes).map_err(|_| crate::crypto::CryptoError::InvalidInput)?;
    let version_id =
        Uuid::parse_str(&s.version_id).map_err(|_| crate::crypto::CryptoError::InvalidInput)?;
    let identity = CredentialIdentity::new(id, version_id, kind, "", 1)?;
    let e = EncryptedCredential::from_parts(
        s.envelope_version,
        s.key_version,
        &s.nonce,
        &s.auth_tag,
        &s.ciphertext,
    )?;
    let secret = ring.decrypt(&identity, &e)?;
    Ok(Zeroizing::new(
        std::str::from_utf8(secret.as_bytes())
            .map_err(|_| crate::crypto::CryptoError::InvalidInput)?
            .to_owned(),
    ))
}
