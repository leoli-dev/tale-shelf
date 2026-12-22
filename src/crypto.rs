//! 语音服务凭据信封格式 v1。此处不处理数据库、HTTP、服务商逻辑或回退。
use aes_gcm::{
    aead::{AeadInOut, KeyInit},
    Aes256Gcm, Nonce, Tag,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand_core::{OsRng, RngCore};
use serde::{
    de::{Error as _, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use std::{
    collections::BTreeMap,
    fmt,
    fs::OpenOptions,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::Path,
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroize;

const MAX_FILE: u64 = 64 * 1024;
const MAX_VERSIONS: usize = 32;
const MAX_VERSION: u64 = 9_007_199_254_740_991;
const MAX_SECRET_BYTES: usize = 4096 * 4;
const ENVELOPE_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    MissingOrUnreadable,
    InvalidRing,
    MissingVersion,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoError {
    Unavailable(Unavailable),
    InvalidInput,
    UnsupportedEnvelope,
    RandomUnavailable,
    AuthenticationFailed,
}
impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("credential cryptography unavailable or invalid")
    }
}
impl std::error::Error for CryptoError {}

struct UniqueKeys(BTreeMap<String, String>);
impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeysVisitor;
        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = UniqueKeys;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a unique version map")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut keys = BTreeMap::new();
                while let Some((name, value)) = map.next_entry::<String, String>()? {
                    if keys.len() >= MAX_VERSIONS || keys.insert(name, value).is_some() {
                        return Err(M::Error::custom("invalid version map"));
                    }
                }
                Ok(UniqueKeys(keys))
            }
        }
        deserializer.deserialize_map(KeysVisitor)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRing {
    schema_version: u64,
    active_version: u64,
    keys: UniqueKeys,
}

pub struct MasterKeyRing {
    active: u64,
    keys: BTreeMap<u64, [u8; 32]>,
}

/// 只初始化全新的密钥环。写入失败可能留下不完整的文件，需检查后再处理。
pub fn initialize_file(path: &Path) -> Result<(), &'static str> {
    let failure = "could not initialize master keyring";
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name =
        std::ffi::CString::new(path.file_name().ok_or(failure)?.as_bytes()).map_err(|_| failure)?;
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(parent)
        .map_err(|_| failure)?;
    let mut key = [0u8; 32];
    OsRng.try_fill_bytes(&mut key).map_err(|_| failure)?;
    let contents = serde_json::json!({"schema_version":1,"active_version":1,"keys":{"1":STANDARD.encode(key)}});
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(failure);
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| failure)?;
    serde_json::to_writer(&mut file, &contents).map_err(|_| failure)?;
    file.write_all(b"\n").map_err(|_| failure)?;
    file.sync_all().map_err(|_| failure)?;
    directory.sync_all().map_err(|_| failure)?;
    Ok(())
}
impl fmt::Debug for MasterKeyRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKeyRing([REDACTED])")
    }
}
impl MasterKeyRing {
    pub(crate) fn active_version(&self) -> i64 {
        self.active as i64
    }

    pub(crate) fn contains_version(&self, version: u64) -> bool {
        self.keys.contains_key(&version)
    }
    pub fn load(path: &Path) -> Result<Self, Unavailable> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| Unavailable::MissingOrUnreadable)?;
        let metadata = file
            .metadata()
            .map_err(|_| Unavailable::MissingOrUnreadable)?;
        if !metadata.is_file() || metadata.mode() & 0o077 != 0 {
            return Err(Unavailable::InvalidRing);
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Unavailable::MissingOrUnreadable)?;
        Self::parse(&bytes)
    }
    fn parse(bytes: &[u8]) -> Result<Self, Unavailable> {
        if bytes.len() as u64 > MAX_FILE {
            return Err(Unavailable::InvalidRing);
        }
        let raw: RawRing = serde_json::from_slice(bytes).map_err(|_| Unavailable::InvalidRing)?;
        if raw.schema_version != 1
            || !(1..=MAX_VERSION).contains(&raw.active_version)
            || raw.keys.0.is_empty()
        {
            return Err(Unavailable::InvalidRing);
        }
        let mut keys = BTreeMap::new();
        for (text, encoded) in raw.keys.0 {
            let version: u64 = text.parse().map_err(|_| Unavailable::InvalidRing)?;
            if !(1..=MAX_VERSION).contains(&version) || version.to_string() != text {
                return Err(Unavailable::InvalidRing);
            }
            let decoded = STANDARD
                .decode(&encoded)
                .map_err(|_| Unavailable::InvalidRing)?;
            let key: [u8; 32] = decoded
                .as_slice()
                .try_into()
                .map_err(|_| Unavailable::InvalidRing)?;
            if STANDARD.encode(key) != encoded
                || keys
                    .values()
                    .any(|existing: &[u8; 32]| bool::from(existing.ct_eq(&key)))
                || keys.insert(version, key).is_some()
            {
                return Err(Unavailable::InvalidRing);
            }
        }
        if !keys.contains_key(&raw.active_version) {
            return Err(Unavailable::InvalidRing);
        }
        Ok(Self {
            active: raw.active_version,
            keys,
        })
    }
    pub fn encrypt(
        &self,
        identity: &CredentialIdentity<'_>,
        plaintext: &[u8],
    ) -> Result<EncryptedCredential, CryptoError> {
        if plaintext.is_empty() || plaintext.len() > MAX_SECRET_BYTES {
            return Err(CryptoError::InvalidInput);
        }
        let mut nonce = [0u8; 12];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| CryptoError::RandomUnavailable)?;
        self.encrypt_with_nonce(identity, plaintext, nonce)
    }
    fn encrypt_with_nonce(
        &self,
        identity: &CredentialIdentity<'_>,
        plaintext: &[u8],
        nonce: [u8; 12],
    ) -> Result<EncryptedCredential, CryptoError> {
        if plaintext.is_empty() || plaintext.len() > MAX_SECRET_BYTES {
            return Err(CryptoError::InvalidInput);
        }
        let key = self
            .keys
            .get(&self.active)
            .ok_or(CryptoError::Unavailable(Unavailable::MissingVersion))?;
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::InvalidInput)?;
        let mut ciphertext = plaintext.to_vec();
        let nonce_value = Nonce::from(nonce);
        let tag = cipher
            .encrypt_inout_detached(
                &nonce_value,
                &identity.aad(),
                ciphertext.as_mut_slice().into(),
            )
            .map_err(|_| CryptoError::InvalidInput)?;
        Ok(EncryptedCredential {
            envelope_version: ENVELOPE_VERSION,
            key_version: self.active,
            nonce,
            auth_tag: tag.into(),
            ciphertext,
        })
    }
    pub fn decrypt(
        &self,
        identity: &CredentialIdentity<'_>,
        envelope: &EncryptedCredential,
    ) -> Result<SecretBytes, CryptoError> {
        if envelope.envelope_version != ENVELOPE_VERSION {
            return Err(CryptoError::UnsupportedEnvelope);
        }
        if envelope.ciphertext.is_empty() || envelope.ciphertext.len() > MAX_SECRET_BYTES {
            return Err(CryptoError::InvalidInput);
        }
        let key = self
            .keys
            .get(&envelope.key_version)
            .ok_or(CryptoError::Unavailable(Unavailable::MissingVersion))?;
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::InvalidInput)?;
        let mut plaintext = envelope.ciphertext.clone();
        let nonce_value = Nonce::from(envelope.nonce);
        let tag_value = Tag::from(envelope.auth_tag);
        let decrypted = cipher
            .decrypt_inout_detached(
                &nonce_value,
                &identity.aad(),
                plaintext.as_mut_slice().into(),
                &tag_value,
            )
            .map_err(|_| CryptoError::AuthenticationFailed);
        if let Err(error) = decrypted {
            plaintext.zeroize();
            return Err(error);
        }
        Ok(SecretBytes(plaintext))
    }
}

// UUIDs, provider, region and secret_version are fixed per provider secret version.
// Caller validates policy, owns authorization, and must not log this context.
pub struct CredentialIdentity<'a> {
    credential_id: Uuid,
    credential_version_id: Uuid,
    provider: &'a str,
    region: &'a str,
    secret_version: u64,
}
impl<'a> CredentialIdentity<'a> {
    pub fn new(
        credential_id: Uuid,
        credential_version_id: Uuid,
        provider: &'a str,
        region: &'a str,
        secret_version: u64,
    ) -> Result<Self, CryptoError> {
        if credential_id.get_version_num() != 4
            || credential_version_id.get_version_num() != 4
            || credential_id.get_variant() != uuid::Variant::RFC4122
            || credential_version_id.get_variant() != uuid::Variant::RFC4122
            || provider.is_empty()
            || provider.len() > 4096
            || region.len() > 64 * 1024
            || !(1..=MAX_VERSION).contains(&secret_version)
        {
            return Err(CryptoError::InvalidInput);
        }
        Ok(Self {
            credential_id,
            credential_version_id,
            provider,
            region,
            secret_version,
        })
    }
    fn aad(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Aad<'a> {
            credential_id: String,
            credential_version_id: String,
            envelope_version: u32,
            provider: &'a str,
            region: &'a str,
            secret_version: u64,
        }
        serde_json::to_vec(&Aad {
            credential_id: self.credential_id.to_string(),
            credential_version_id: self.credential_version_id.to_string(),
            envelope_version: ENVELOPE_VERSION,
            provider: self.provider,
            region: self.region,
            secret_version: self.secret_version,
        })
        .expect("fixed AAD serializes")
    }
}

pub struct EncryptedCredential {
    pub envelope_version: u32,
    pub key_version: u64,
    pub nonce: [u8; 12],
    pub auth_tag: [u8; 16],
    pub ciphertext: Vec<u8>,
}
impl EncryptedCredential {
    pub fn from_parts(
        envelope_version: u32,
        key_version: u64,
        nonce: &[u8],
        auth_tag: &[u8],
        ciphertext: &[u8],
    ) -> Result<Self, CryptoError> {
        if envelope_version != ENVELOPE_VERSION {
            return Err(CryptoError::UnsupportedEnvelope);
        }
        if !(1..=MAX_VERSION).contains(&key_version)
            || ciphertext.is_empty()
            || ciphertext.len() > MAX_SECRET_BYTES
        {
            return Err(CryptoError::InvalidInput);
        }
        Ok(Self {
            envelope_version,
            key_version,
            nonce: nonce.try_into().map_err(|_| CryptoError::InvalidInput)?,
            auth_tag: auth_tag.try_into().map_err(|_| CryptoError::InvalidInput)?,
            ciphertext: ciphertext.to_vec(),
        })
    }
}
impl fmt::Debug for EncryptedCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EncryptedCredential([REDACTED])")
    }
}
pub struct SecretBytes(Vec<u8>);
impl SecretBytes {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}
impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn ring(active: u64, keys: &[(u64, u8)]) -> MasterKeyRing {
        let keys = keys
            .iter()
            .map(|(version, byte)| format!("\"{version}\":\"{}\"", STANDARD.encode([*byte; 32])))
            .collect::<Vec<_>>()
            .join(",");
        MasterKeyRing::parse(
            format!("{{\"schema_version\":1,\"active_version\":{active},\"keys\":{{{keys}}}}}")
                .as_bytes(),
        )
        .unwrap()
    }
    fn ids() -> (Uuid, Uuid) {
        (
            Uuid::parse_str("01234567-89ab-4def-8123-456789abcdef").unwrap(),
            Uuid::parse_str("fedcba98-7654-4321-8abc-123456789012").unwrap(),
        )
    }
    fn identity<'a>(provider: &'a str, region: &'a str, version: u64) -> CredentialIdentity<'a> {
        let (id, ver) = ids();
        CredentialIdentity::new(id, ver, provider, region, version).unwrap()
    }
    #[test]
    fn aad_region_accepts_empty_and_bounded_http_input() {
        let (id, version) = ids();
        assert!(CredentialIdentity::new(id, version, "minimax", "", 1).is_ok());
        assert!(CredentialIdentity::new(id, version, "minimax", &"a".repeat(65536), 1).is_ok());
        assert!(CredentialIdentity::new(id, version, "minimax", &"a".repeat(65537), 1).is_err());
    }
    fn create_private(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn initialize_only_new_private_ring_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        initialize_file(&one).unwrap();
        initialize_file(&two).unwrap();
        assert_eq!(
            std::fs::metadata(&one).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let before = std::fs::read(&one).unwrap();
        assert!(initialize_file(&one).is_err());
        assert_eq!(std::fs::read(&one).unwrap(), before);
        assert_ne!(before, std::fs::read(&two).unwrap());
        assert!(initialize_file(&dir.path().join("missing/ring")).is_err());
        let id = identity("minimax", "global", 1);
        let a = MasterKeyRing::load(&one).unwrap();
        let b = MasterKeyRing::load(&one).unwrap();
        let ciphertext = a.encrypt(&id, b"synthetic").unwrap();
        assert_eq!(
            b.decrypt(&id, &ciphertext).unwrap().as_bytes(),
            b"synthetic"
        );
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&one, &link).unwrap();
        assert!(initialize_file(&link).is_err());
        assert_eq!(std::fs::read(&one).unwrap(), before);
    }

    #[test]
    fn master_ring_strict_bounded_private_and_separate_from_hmac() {
        let key = STANDARD.encode([7u8; 32]);
        let valid =
            format!("{{\"schema_version\":1,\"active_version\":1,\"keys\":{{\"1\":\"{key}\"}}}}");
        assert!(MasterKeyRing::parse(valid.as_bytes()).is_ok());
        for invalid in [
            valid.replace(
                "\"schema_version\":1",
                "\"schema_version\":1,\"schema_version\":1",
            ),
            valid.replace(
                &format!("\"1\":\"{key}\""),
                &format!("\"1\":\"{key}\",\"1\":\"{key}\""),
            ),
            valid.replace("\"1\":", "\"01\":"),
            valid.replace("\"1\":", "\"0\":"),
            valid.replace("\"1\":", "\"9007199254740992\":"),
            valid.replace("\"active_version\":1", "\"active_version\":2"),
            valid.replace(&key, "abcd"),
            valid.replace(&key, &STANDARD.encode([7u8; 31])),
            valid.replace("\"keys\":", "\"purpose\":\"idempotency-hmac\",\"keys\":"),
        ] {
            assert!(MasterKeyRing::parse(invalid.as_bytes()).is_err());
        }
        assert!(MasterKeyRing::parse(&vec![b' '; MAX_FILE as usize + 1]).is_err());
        let mut padded = valid.as_bytes().to_vec();
        padded.resize(MAX_FILE as usize, b' ');
        assert!(MasterKeyRing::parse(&padded).is_ok());
        let versions: Vec<_> = (1..=33)
            .map(|i| format!("\"{i}\":\"{}\"", STANDARD.encode([i as u8; 32])))
            .collect::<Vec<_>>();
        let max_allowed = format!(
            "{{\"schema_version\":1,\"active_version\":1,\"keys\":{{{}}}}}",
            versions[..32].join(",")
        );
        assert!(MasterKeyRing::parse(max_allowed.as_bytes()).is_ok());
        let too_many = format!(
            "{{\"schema_version\":1,\"active_version\":1,\"keys\":{{{}}}}}",
            versions.join(",")
        );
        assert!(MasterKeyRing::parse(too_many.as_bytes()).is_err());
        let reused = format!("{{\"schema_version\":1,\"active_version\":1,\"keys\":{{\"1\":\"{key}\",\"2\":\"{key}\"}}}}");
        assert!(MasterKeyRing::parse(reused.as_bytes()).is_err());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("master");
        create_private(&path, valid.as_bytes());
        assert!(MasterKeyRing::load(&path).is_ok());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            MasterKeyRing::load(&path).unwrap_err(),
            Unavailable::InvalidRing
        );
        assert_eq!(
            MasterKeyRing::load(&temp.path().join("missing")).unwrap_err(),
            Unavailable::MissingOrUnreadable
        );
        let hmac_path = temp.path().join("hmac");
        let hmac = format!("{{\"format_version\":1,\"purpose\":\"idempotency-hmac\",\"active_version\":1,\"keys\":{{\"1\":\"{key}\"}}}}");
        create_private(&hmac_path, hmac.as_bytes());
        assert!(MasterKeyRing::load(&hmac_path).is_err());
        assert_eq!(
            format!("{:?}", ring(1, &[(1, 7)])),
            "MasterKeyRing([REDACTED])"
        );
        assert!(!format!("{:?}", Unavailable::InvalidRing).contains(&key));
    }

    #[test]
    fn fixed_vector_and_aad_serialization_match() {
        let id = identity("minimax", "global", 7);
        let aad = "{\"credential_id\":\"01234567-89ab-4def-8123-456789abcdef\",\"credential_version_id\":\"fedcba98-7654-4321-8abc-123456789012\",\"envelope_version\":1,\"provider\":\"minimax\",\"region\":\"global\",\"secret_version\":7}";
        assert_eq!(id.aad(), aad.as_bytes());
        let ring = ring(1, &[(1, 7)]);
        let value = ring
            .encrypt_with_nonce(&id, b"synthetic credential", [9; 12])
            .unwrap();
        assert_eq!(
            value
                .ciphertext
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect::<String>(),
            "54fceae0d695b508c342a84a838ec6b1a0d9029f"
        );
        assert_eq!(
            value
                .auth_tag
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect::<String>(),
            "2d6080aaa7d547c6060f475cc0dbf2af"
        );
        assert!(ring.decrypt(&id, &value).unwrap().as_bytes() == b"synthetic credential");
    }

    #[test]
    fn aad_and_ciphertext_tampering_fail_closed_and_are_redacted() {
        let (cred, version) = ids();
        let other = Uuid::new_v4();
        let id = identity("minimax", "global", 7);
        let ring = ring(1, &[(1, 7)]);
        let value = ring.encrypt(&id, b"fixture credential secret").unwrap();
        for changed in [
            CredentialIdentity::new(other, version, "minimax", "global", 7).unwrap(),
            CredentialIdentity::new(cred, other, "minimax", "global", 7).unwrap(),
            CredentialIdentity::new(cred, version, "xai", "global", 7).unwrap(),
            CredentialIdentity::new(cred, version, "minimax", "other", 7).unwrap(),
            CredentialIdentity::new(cred, version, "minimax", "global", 8).unwrap(),
        ] {
            assert!(matches!(
                ring.decrypt(&changed, &value),
                Err(CryptoError::AuthenticationFailed)
            ));
        }
        let mut tampered =
            EncryptedCredential::from_parts(1, 1, &value.nonce, &value.auth_tag, &value.ciphertext)
                .unwrap();
        tampered.auth_tag[0] ^= 1;
        assert!(matches!(
            ring.decrypt(&id, &tampered),
            Err(CryptoError::AuthenticationFailed)
        ));
        tampered.auth_tag[0] ^= 1;
        tampered.ciphertext[0] ^= 1;
        assert!(matches!(
            ring.decrypt(&id, &tampered),
            Err(CryptoError::AuthenticationFailed)
        ));
        tampered.ciphertext[0] ^= 1;
        tampered.nonce[0] ^= 1;
        assert!(matches!(
            ring.decrypt(&id, &tampered),
            Err(CryptoError::AuthenticationFailed)
        ));
        assert!(matches!(
            ring.encrypt(&id, &[]),
            Err(CryptoError::InvalidInput)
        ));
        assert!(matches!(
            ring.encrypt(&id, &vec![0; MAX_SECRET_BYTES + 1]),
            Err(CryptoError::InvalidInput)
        ));
        assert!(format!("{value:?}").contains("REDACTED"));
        assert!(format!("{:?}", ring.decrypt(&id, &value).unwrap()).contains("REDACTED"));
        assert!(!format!(
            "{} {:?}",
            CryptoError::AuthenticationFailed,
            CryptoError::AuthenticationFailed
        )
        .contains("fixture credential secret"));
        assert!(EncryptedCredential::from_parts(1, 1, &[0; 11], &[0; 16], b"x").is_err());
        assert!(EncryptedCredential::from_parts(1, 1, &[0; 12], &[0; 15], b"x").is_err());
        assert!(EncryptedCredential::from_parts(2, 1, &[0; 12], &[0; 16], b"x").is_err());
    }

    #[test]
    fn reload_and_rotation_keep_old_key_and_random_nonce() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ring");
        let key1 = STANDARD.encode([7; 32]);
        let key2 = STANDARD.encode([8; 32]);
        create_private(
            &path,
            format!("{{\"schema_version\":1,\"active_version\":1,\"keys\":{{\"1\":\"{key1}\"}}}}")
                .as_bytes(),
        );
        let original = MasterKeyRing::load(&path).unwrap();
        let id = identity("minimax", "global", 7);
        let first = original.encrypt(&id, b"fixture").unwrap();
        let second = original.encrypt(&id, b"fixture").unwrap();
        assert_ne!(first.nonce, second.nonce);
        create_private(&path,format!("{{\"schema_version\":1,\"active_version\":2,\"keys\":{{\"1\":\"{key1}\",\"2\":\"{key2}\"}}}}").as_bytes());
        let rotated = MasterKeyRing::load(&path).unwrap();
        assert!(rotated.decrypt(&id, &first).unwrap().as_bytes() == b"fixture");
        assert_eq!(rotated.encrypt(&id, b"fixture").unwrap().key_version, 2);
        create_private(
            &path,
            format!("{{\"schema_version\":1,\"active_version\":2,\"keys\":{{\"2\":\"{key2}\"}}}}")
                .as_bytes(),
        );
        assert!(matches!(
            MasterKeyRing::load(&path).unwrap().decrypt(&id, &first),
            Err(CryptoError::Unavailable(Unavailable::MissingVersion))
        ));
    }

    #[test]
    fn external_readonly_secret_ring() {
        let Some(path) = std::env::var_os("C11A_SYNTHETIC_RING") else {
            return;
        };
        let ring = MasterKeyRing::load(Path::new(&path)).unwrap();
        let id = identity("minimax", "global", 7);
        let encrypted = ring.encrypt(&id, b"container fixture").unwrap();
        assert!(ring.decrypt(&id, &encrypted).unwrap().as_bytes() == b"container fixture");
    }
}
