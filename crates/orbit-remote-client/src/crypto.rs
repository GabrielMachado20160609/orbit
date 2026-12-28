//! End-to-end cryptography, keypair identities, and relay challenge-response
//! authentication for Orbit Remote.
//!
//! # Cryptographic design
//!
//! - **Identity keys**: Each desktop and mobile device holds a static X25519
//!   keypair ([`KeypairIdentity`]). Its public identifier is derived as the
//!   first 16 bytes (32 hex chars) of `SHA-256("orbit-id-v1" || public_key)`.
//! - **Relay authentication (proof of possession)**: Upon connecting to the
//!   relay, the server sends a fresh ephemeral X25519 public key and 32-byte
//!   random nonce. The client proves possession of its static X25519 private
//!   key by computing `HKDF-SHA256(ikm = X25519(client_static, relay_eph),
//!   salt = nonce, info = "orbit-relay-auth-v1" || role || client_pub ||
//!   relay_eph_pub)`. The relay verifies in constant time.
//! - **End-to-end session encryption**: For every device connection, desktop
//!   and device combine both their static X25519 shared secret (authenticating
//!   both peers; the mobile device receives the desktop's public key out-of-band
//!   via the pairing QR fragment `#...`, preventing relay MITM) and fresh
//!   per-session ephemeral X25519 keys (providing forward secrecy and fresh
//!   nonces on every reconnect):
//!   - `ikm = DH(static) || DH(ephemeral)`
//!   - `salt = SHA-256("orbit-e2ee-salt-v1" || desktop_pub || device_pub || desktop_eph || device_eph)`
//!   - Directional keys + 4-byte nonce prefixes derived via HKDF-SHA256
//!     (`"orbit-e2ee-v1-d2m"` and `"orbit-e2ee-v1-m2d"`).
//!   - AEAD: `ChaCha20-Poly1305` with 12-byte nonce (`nonce_prefix || counter_le`)
//!     and AAD binding protocol version, direction, session keys, and counter.
//!   - Replay protection: 64-slot sliding window updated only after AEAD
//!     authentication succeeds.

use std::fmt;

use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD as BASE64_URL};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use orbit_core::remote::RemoteMessage;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const ID_DOMAIN: &[u8] = b"orbit-id-v1";
const SAFETY_DOMAIN: &[u8] = b"orbit-safety-v1";
const RELAY_AUTH_DOMAIN: &[u8] = b"orbit-relay-auth-v1";
const E2EE_SALT_DOMAIN: &[u8] = b"orbit-e2ee-salt-v1";
const E2EE_AAD_DOMAIN: &[u8] = b"orbit-e2ee-aad-v1";
const E2EE_INFO_D2M: &[u8] = b"orbit-e2ee-v1-d2m";
const E2EE_INFO_M2D: &[u8] = b"orbit-e2ee-v1-m2d";
/// Domain separator for the device-side pairing proof.
pub const PAIRING_PROOF_DOMAIN: &[u8] = b"orbit-pairing-proof-v1";
const WIRE_COUNTER_LEN: usize = 8;
const AEAD_TAG_LEN: usize = 16;

/// Errors returned by cryptographic and identity operations.
#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid base64 encoding: {0}")]
    InvalidBase64(String),
    #[error("invalid key length: expected {expected} bytes, got {actual}")]
    InvalidKeyLength { expected: usize, actual: usize },
    #[error("non-contributory X25519 shared secret rejected")]
    WeakSharedSecret,
    #[error("key derivation failed")]
    KeyDerivationFailed,
    #[error("authentication proof verification failed")]
    InvalidProof,
    #[error("encryption failed")]
    EncryptionFailed,
    #[error("decryption failed (wrong key, tampered data, or wrong session)")]
    DecryptionFailed,
    #[error("malformed ciphertext payload")]
    MalformedCiphertext,
    #[error("replayed or out-of-window message counter ({0})")]
    ReplayDetected(u64),
    #[error("message counter exhausted")]
    CounterOverflow,
    #[error("message serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Role of a peer when authenticating to the relay or establishing an E2EE session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRole {
    Desktop,
    Device,
}

impl PeerRole {
    fn tag_bytes(self) -> &'static [u8] {
        match self {
            Self::Desktop => b"desktop",
            Self::Device => b"device",
        }
    }
}

/// Persistent static X25519 identity for a desktop host or mobile device.
///
/// Serializes safely with `serde` (secret key encoded as base64url, alongside
/// public key and derived id for convenience) so host apps can persist it.
#[derive(Clone)]
pub struct KeypairIdentity {
    secret: Zeroizing<[u8; 32]>,
    public: [u8; 32],
    id: String,
}

/// Alias for the desktop host's persistent identity.
pub type DesktopIdentity = KeypairIdentity;

/// Alias for a mobile device's persistent identity.
pub type DeviceIdentity = KeypairIdentity;

impl KeypairIdentity {
    /// Generates a fresh random static X25519 identity using the OS CSPRNG.
    pub fn generate() -> Self {
        let secret = StaticSecret::random_from_rng(OsRng);
        Self::from_secret_bytes(secret.to_bytes())
    }

    /// Reconstructs an identity from its raw 32-byte X25519 private key.
    pub fn from_secret_bytes(bytes: [u8; 32]) -> Self {
        let static_secret = StaticSecret::from(bytes);
        let public = PublicKey::from(&static_secret).to_bytes();
        let id = derive_identity_id(&public);
        Self {
            secret: Zeroizing::new(static_secret.to_bytes()),
            public,
            id,
        }
    }

    /// Raw 32-byte X25519 secret key bytes.
    pub fn secret_bytes(&self) -> [u8; 32] {
        *self.secret
    }

    /// Raw 32-byte X25519 public key bytes.
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.public
    }

    /// URL-safe unpadded base64 representation of the public key.
    pub fn public_key_b64(&self) -> String {
        encode_key_b64(&self.public)
    }

    /// Stable 32-char lowercase hex identifier derived from the public key.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Computes a proof-of-possession token for a relay challenge.
    pub fn prove_relay_challenge(
        &self,
        relay_ephemeral_pub: &[u8; 32],
        nonce: &[u8; 32],
        role: PeerRole,
    ) -> Result<[u8; 32], CryptoError> {
        compute_auth_proof(&self.secret, &self.public, relay_ephemeral_pub, nonce, role)
    }
}

impl PartialEq for KeypairIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.public == other.public
            && bool::from(self.secret.as_slice().ct_eq(other.secret.as_slice()))
    }
}

impl Eq for KeypairIdentity {}

impl fmt::Debug for KeypairIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeypairIdentity")
            .field("id", &self.id)
            .field("public_key", &self.public_key_b64())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct IdentityRepr {
    version: u32,
    secret_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

impl Serialize for KeypairIdentity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let repr = IdentityRepr {
            version: 1,
            secret_key: encode_key_b64(&self.secret),
            public_key: Some(self.public_key_b64()),
            id: Some(self.id.clone()),
        };
        repr.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for KeypairIdentity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let repr = IdentityRepr::deserialize(deserializer)?;
        if repr.version != 1 {
            return Err(serde::de::Error::custom(format!(
                "unsupported identity version {}",
                repr.version
            )));
        }
        let secret = decode_key_b64(&repr.secret_key).map_err(serde::de::Error::custom)?;
        let identity = Self::from_secret_bytes(secret);
        if let Some(expected_pub) = repr.public_key {
            if expected_pub != identity.public_key_b64() {
                return Err(serde::de::Error::custom(
                    "public_key does not match secret_key",
                ));
            }
        }
        if let Some(expected_id) = repr.id {
            if expected_id != identity.id {
                return Err(serde::de::Error::custom("id does not match public_key"));
            }
        }
        Ok(identity)
    }
}

/// Ephemeral per-connection X25519 keypair (never persisted).
pub struct EphemeralKeypair {
    secret: Zeroizing<[u8; 32]>,
    public: [u8; 32],
}

impl EphemeralKeypair {
    /// Generates a fresh ephemeral X25519 keypair.
    pub fn generate() -> Self {
        let secret = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&secret).to_bytes();
        Self {
            secret: Zeroizing::new(secret.to_bytes()),
            public,
        }
    }

    /// Raw 32-byte secret key.
    pub fn secret_bytes(&self) -> &[u8; 32] {
        &self.secret
    }

    /// Raw 32-byte public key.
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.public
    }

    /// URL-safe unpadded base64 encoding of the ephemeral public key.
    pub fn public_key_b64(&self) -> String {
        encode_key_b64(&self.public)
    }
}

/// Derives the stable peer ID (32 lowercase hex chars) from a 32-byte public key.
pub fn derive_identity_id(public_key: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(ID_DOMAIN);
    hasher.update(public_key);
    let digest = hasher.finalize();
    hex_encode(&digest[..16])
}

/// Computes a human-readable safety number (e.g. `1234-5678-9012-3456`) from
/// the desktop and device static public keys for optional out-of-band verification.
pub fn safety_number(desktop_pub: &[u8; 32], device_pub: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(SAFETY_DOMAIN);
    hasher.update(desktop_pub);
    hasher.update(device_pub);
    let digest = hasher.finalize();
    let mut groups = Vec::with_capacity(4);
    for chunk in digest[..16].as_chunks::<4>().0 {
        let val = u32::from_be_bytes(*chunk) % 10_000;
        groups.push(format!("{val:04}"));
    }
    groups.join("-")
}

/// Generates a random 32-byte challenge nonce.
pub fn random_nonce_32() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    OsRng.fill_bytes(&mut nonce);
    nonce
}

/// Encodes a 32-byte key/nonce/proof using URL-safe unpadded base64.
pub fn encode_key_b64(bytes: &[u8; 32]) -> String {
    BASE64_URL.encode(bytes)
}

/// Decodes a 32-byte key/nonce/proof from URL-safe (or standard) base64.
pub fn decode_key_b64(encoded: &str) -> Result<[u8; 32], CryptoError> {
    let trimmed = encoded.trim();
    let decoded = BASE64_URL
        .decode(trimmed)
        .or_else(|_| BASE64_STD.decode(trimmed))
        .map_err(|e| CryptoError::InvalidBase64(e.to_string()))?;
    if decoded.len() != 32 {
        return Err(CryptoError::InvalidKeyLength {
            expected: 32,
            actual: decoded.len(),
        });
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&decoded);
    Ok(out)
}

fn x25519_shared(
    secret_bytes: &[u8; 32],
    peer_pub_bytes: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let secret = StaticSecret::from(*secret_bytes);
    let peer_pub = PublicKey::from(*peer_pub_bytes);
    let shared = secret.diffie_hellman(&peer_pub);
    if !shared.was_contributory() {
        return Err(CryptoError::WeakSharedSecret);
    }
    Ok(Zeroizing::new(shared.to_bytes()))
}

fn derive_auth_proof_from_shared(
    shared: &[u8; 32],
    client_pub: &[u8; 32],
    relay_eph_pub: &[u8; 32],
    nonce: &[u8; 32],
    role: PeerRole,
) -> Result<[u8; 32], CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(nonce), shared);
    let mut info = Vec::with_capacity(RELAY_AUTH_DOMAIN.len() + 7 + 64);
    info.extend_from_slice(RELAY_AUTH_DOMAIN);
    info.extend_from_slice(role.tag_bytes());
    info.extend_from_slice(client_pub);
    info.extend_from_slice(relay_eph_pub);
    let mut out = [0u8; 32];
    hk.expand(&info, &mut out)
        .map_err(|_| CryptoError::KeyDerivationFailed)?;
    Ok(out)
}

/// Computes the client's proof-of-possession response to a relay challenge.
pub fn compute_auth_proof(
    client_static_secret: &[u8; 32],
    client_static_pub: &[u8; 32],
    relay_ephemeral_pub: &[u8; 32],
    nonce: &[u8; 32],
    role: PeerRole,
) -> Result<[u8; 32], CryptoError> {
    let shared = x25519_shared(client_static_secret, relay_ephemeral_pub)?;
    derive_auth_proof_from_shared(&shared, client_static_pub, relay_ephemeral_pub, nonce, role)
}

/// Verifies a client's proof-of-possession response on the relay in constant time.
pub fn verify_auth_proof(
    relay_ephemeral_secret: &[u8; 32],
    relay_ephemeral_pub: &[u8; 32],
    client_static_pub: &[u8; 32],
    nonce: &[u8; 32],
    role: PeerRole,
    proof: &[u8; 32],
) -> Result<(), CryptoError> {
    let shared = x25519_shared(relay_ephemeral_secret, client_static_pub)?;
    let expected = derive_auth_proof_from_shared(
        &shared,
        client_static_pub,
        relay_ephemeral_pub,
        nonce,
        role,
    )?;
    if bool::from(expected.ct_eq(proof)) {
        Ok(())
    } else {
        Err(CryptoError::InvalidProof)
    }
}

/// Sliding-window anti-replay filter (64-message window).
#[derive(Debug, Default, Clone)]
struct ReplayFilter {
    highest: u64,
    bitmap: u64,
}

impl ReplayFilter {
    fn check(&self, counter: u64) -> Result<(), CryptoError> {
        if counter == 0 {
            return Err(CryptoError::ReplayDetected(0));
        }
        if counter > self.highest {
            return Ok(());
        }
        let delta = self.highest - counter;
        if delta >= 64 {
            return Err(CryptoError::ReplayDetected(counter));
        }
        if (self.bitmap >> delta) & 1 != 0 {
            return Err(CryptoError::ReplayDetected(counter));
        }
        Ok(())
    }

    fn record(&mut self, counter: u64) {
        if counter > self.highest {
            let shift = counter - self.highest;
            if shift >= 64 {
                self.bitmap = 1;
            } else {
                self.bitmap = (self.bitmap << shift) | 1;
            }
            self.highest = counter;
        } else {
            let delta = self.highest - counter;
            if delta < 64 {
                self.bitmap |= 1u64 << delta;
            }
        }
    }
}

/// Bidirectional end-to-end encrypted session between one desktop and one device.
pub struct E2eeSession {
    send_cipher: ChaCha20Poly1305,
    recv_cipher: ChaCha20Poly1305,
    send_nonce_prefix: [u8; 4],
    recv_nonce_prefix: [u8; 4],
    send_dir_byte: u8,
    recv_dir_byte: u8,
    session_binding: [u8; 32],
    send_counter: u64,
    replay: ReplayFilter,
}

impl fmt::Debug for E2eeSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("E2eeSession")
            .field("send_counter", &self.send_counter)
            .field("recv_highest", &self.replay.highest)
            .finish()
    }
}

impl E2eeSession {
    /// Derives a bidirectional E2EE session from static + ephemeral X25519 keys.
    pub fn establish(
        role: PeerRole,
        local_static: &KeypairIdentity,
        local_ephemeral: &EphemeralKeypair,
        peer_static_pub: &[u8; 32],
        peer_ephemeral_pub: &[u8; 32],
    ) -> Result<Self, CryptoError> {
        let dh_static = x25519_shared(&local_static.secret, peer_static_pub)?;
        let dh_ephemeral = x25519_shared(local_ephemeral.secret_bytes(), peer_ephemeral_pub)?;

        let mut ikm = Zeroizing::new([0u8; 64]);
        ikm[..32].copy_from_slice(&*dh_static);
        ikm[32..].copy_from_slice(&*dh_ephemeral);

        let local_pub = local_static.public_key_bytes();
        let local_eph_pub = local_ephemeral.public_key_bytes();
        let (desktop_pub, device_pub, desktop_eph, device_eph) = match role {
            PeerRole::Desktop => (
                &local_pub,
                peer_static_pub,
                &local_eph_pub,
                peer_ephemeral_pub,
            ),
            PeerRole::Device => (
                peer_static_pub,
                &local_pub,
                peer_ephemeral_pub,
                &local_eph_pub,
            ),
        };

        let mut salt_hasher = Sha256::new();
        salt_hasher.update(E2EE_SALT_DOMAIN);
        salt_hasher.update(desktop_pub);
        salt_hasher.update(device_pub);
        salt_hasher.update(desktop_eph);
        salt_hasher.update(device_eph);
        let salt = salt_hasher.finalize();

        let mut bind_hasher = Sha256::new();
        bind_hasher.update(E2EE_AAD_DOMAIN);
        bind_hasher.update(desktop_pub);
        bind_hasher.update(device_pub);
        bind_hasher.update(desktop_eph);
        bind_hasher.update(device_eph);
        let binding_digest = bind_hasher.finalize();
        let mut session_binding = [0u8; 32];
        session_binding.copy_from_slice(&binding_digest);

        let hk = Hkdf::<Sha256>::new(Some(&salt), &*ikm);
        let mut d2m = Zeroizing::new([0u8; 36]);
        let mut m2d = Zeroizing::new([0u8; 36]);
        hk.expand(E2EE_INFO_D2M, &mut *d2m)
            .map_err(|_| CryptoError::KeyDerivationFailed)?;
        hk.expand(E2EE_INFO_M2D, &mut *m2d)
            .map_err(|_| CryptoError::KeyDerivationFailed)?;

        let (send_mat, recv_mat, send_dir_byte, recv_dir_byte) = match role {
            PeerRole::Desktop => (&*d2m, &*m2d, 0x01u8, 0x02u8),
            PeerRole::Device => (&*m2d, &*d2m, 0x02u8, 0x01u8),
        };

        let send_cipher = ChaCha20Poly1305::new_from_slice(&send_mat[..32])
            .map_err(|_| CryptoError::KeyDerivationFailed)?;
        let recv_cipher = ChaCha20Poly1305::new_from_slice(&recv_mat[..32])
            .map_err(|_| CryptoError::KeyDerivationFailed)?;

        let mut send_nonce_prefix = [0u8; 4];
        send_nonce_prefix.copy_from_slice(&send_mat[32..36]);
        let mut recv_nonce_prefix = [0u8; 4];
        recv_nonce_prefix.copy_from_slice(&recv_mat[32..36]);

        Ok(Self {
            send_cipher,
            recv_cipher,
            send_nonce_prefix,
            recv_nonce_prefix,
            send_dir_byte,
            recv_dir_byte,
            session_binding,
            send_counter: 0,
            replay: ReplayFilter::default(),
        })
    }

    /// Encrypts raw plaintext bytes and returns a standard base64 wire payload
    /// (`counter_le || chacha20poly1305_ciphertext_with_tag`).
    pub fn encrypt_bytes(&mut self, plaintext: &[u8]) -> Result<String, CryptoError> {
        let counter = self
            .send_counter
            .checked_add(1)
            .ok_or(CryptoError::CounterOverflow)?;
        let nonce_bytes = build_nonce(&self.send_nonce_prefix, counter);
        let aad = build_aad(self.send_dir_byte, &self.session_binding, counter);

        let ct = self
            .send_cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| CryptoError::EncryptionFailed)?;

        self.send_counter = counter;

        let mut framed = Vec::with_capacity(WIRE_COUNTER_LEN + ct.len());
        framed.extend_from_slice(&counter.to_le_bytes());
        framed.extend_from_slice(&ct);
        Ok(BASE64_STD.encode(framed))
    }

    /// Decrypts a base64 wire payload produced by the peer's [`Self::encrypt_bytes`].
    ///
    /// Rejects replays, wrong keys, tampered ciphertexts, and cross-direction
    /// reflections. The anti-replay window is updated only after AEAD verification
    /// succeeds.
    pub fn decrypt_bytes(&mut self, ciphertext_b64: &str) -> Result<Vec<u8>, CryptoError> {
        let raw = BASE64_STD
            .decode(ciphertext_b64.trim())
            .map_err(|e| CryptoError::InvalidBase64(e.to_string()))?;
        if raw.len() < WIRE_COUNTER_LEN + AEAD_TAG_LEN {
            return Err(CryptoError::MalformedCiphertext);
        }
        let mut counter_bytes = [0u8; 8];
        counter_bytes.copy_from_slice(&raw[..WIRE_COUNTER_LEN]);
        let counter = u64::from_le_bytes(counter_bytes);

        self.replay.check(counter)?;

        let nonce_bytes = build_nonce(&self.recv_nonce_prefix, counter);
        let aad = build_aad(self.recv_dir_byte, &self.session_binding, counter);
        let plaintext = self
            .recv_cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &raw[WIRE_COUNTER_LEN..],
                    aad: &aad,
                },
            )
            .map_err(|_| CryptoError::DecryptionFailed)?;

        self.replay.record(counter);
        Ok(plaintext)
    }

    /// Serializes and encrypts a [`RemoteMessage`].
    pub fn encrypt_message(&mut self, message: &RemoteMessage) -> Result<String, CryptoError> {
        let json = serde_json::to_vec(message)?;
        self.encrypt_bytes(&json)
    }

    /// Decrypts and deserializes a [`RemoteMessage`].
    pub fn decrypt_message(&mut self, ciphertext_b64: &str) -> Result<RemoteMessage, CryptoError> {
        let plaintext = self.decrypt_bytes(ciphertext_b64)?;
        Ok(serde_json::from_slice(&plaintext)?)
    }
}

fn build_nonce(prefix: &[u8; 4], counter: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..4].copy_from_slice(prefix);
    nonce[4..].copy_from_slice(&counter.to_le_bytes());
    nonce
}

/// Generates a fresh random 32-byte pairing secret.
///
/// The desktop keeps this secret locally and only reveals it to the mobile
/// device through the QR-code URL fragment (`&ps=...`); it is never sent to
/// the relay.
pub fn generate_pairing_secret() -> Zeroizing<[u8; 32]> {
    let mut secret = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(secret.as_mut());
    secret
}

/// Normalizes a human-entered pairing code (`ab12-cd34` -> `AB12CD34`).
pub fn normalize_pair_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Computes the device's keyed BLAKE3 proof, binding it to this offer and keys.
pub fn compute_pairing_proof(
    pairing_secret: &[u8; 32],
    desktop_pub: &[u8; 32],
    device_pub: &[u8; 32],
    device_ephemeral_pub: &[u8; 32],
    code: &str,
) -> [u8; 32] {
    let normalized_code = normalize_pair_code(code);
    let mut hasher = blake3::Hasher::new_keyed(pairing_secret);
    hasher.update(PAIRING_PROOF_DOMAIN);
    hasher.update(&(normalized_code.len() as u32).to_le_bytes());
    hasher.update(normalized_code.as_bytes());
    hasher.update(desktop_pub);
    hasher.update(device_pub);
    hasher.update(device_ephemeral_pub);
    *hasher.finalize().as_bytes()
}

/// Verifies a device pairing proof in constant time.
pub fn verify_pairing_proof(
    pairing_secret: &[u8; 32],
    desktop_pub: &[u8; 32],
    device_pub: &[u8; 32],
    device_ephemeral_pub: &[u8; 32],
    code: &str,
    proof: &[u8; 32],
) -> Result<(), CryptoError> {
    let expected = compute_pairing_proof(
        pairing_secret,
        desktop_pub,
        device_pub,
        device_ephemeral_pub,
        code,
    );
    if bool::from(expected.ct_eq(proof)) {
        Ok(())
    } else {
        Err(CryptoError::InvalidProof)
    }
}

fn build_aad(dir_byte: u8, session_binding: &[u8; 32], counter: u64) -> [u8; 41] {
    let mut aad = [0u8; 41];
    aad[0] = dir_byte;
    aad[1..33].copy_from_slice(session_binding);
    aad[33..41].copy_from_slice(&counter.to_le_bytes());
    aad
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixed_ephemeral(secret_bytes: [u8; 32]) -> EphemeralKeypair {
        let secret = StaticSecret::from(secret_bytes);
        EphemeralKeypair {
            public: PublicKey::from(&secret).to_bytes(),
            secret: Zeroizing::new(secret.to_bytes()),
        }
    }

    fn establish_pair() -> (E2eeSession, E2eeSession) {
        let desktop_id = DesktopIdentity::generate();
        let device_id = DeviceIdentity::generate();
        let desktop_eph = EphemeralKeypair::generate();
        let device_eph = EphemeralKeypair::generate();

        let desktop_sess = E2eeSession::establish(
            PeerRole::Desktop,
            &desktop_id,
            &desktop_eph,
            &device_id.public_key_bytes(),
            &device_eph.public_key_bytes(),
        )
        .unwrap();
        let device_sess = E2eeSession::establish(
            PeerRole::Device,
            &device_id,
            &device_eph,
            &desktop_id.public_key_bytes(),
            &desktop_eph.public_key_bytes(),
        )
        .unwrap();

        (desktop_sess, device_sess)
    }

    #[test]
    fn identity_serde_roundtrip_and_redacted_debug() {
        let id = DesktopIdentity::generate();
        let json = serde_json::to_string(&id).unwrap();
        let restored: DesktopIdentity = serde_json::from_str(&json).unwrap();
        assert_eq!(id, restored);
        assert_eq!(id.id().len(), 32);
        assert_eq!(id.public_key_b64(), restored.public_key_b64());

        let dbg = format!("{id:?}");
        assert!(dbg.contains("[REDACTED]"));
        assert!(!dbg.contains(&encode_key_b64(&id.secret_bytes())));
    }

    #[test]
    fn relay_auth_challenge_succeeds_and_rejects_wrong_key_or_role() {
        let client = DesktopIdentity::generate();
        let wrong_client = DesktopIdentity::generate();
        let relay_eph = EphemeralKeypair::generate();
        let nonce = random_nonce_32();

        let proof = client
            .prove_relay_challenge(&relay_eph.public_key_bytes(), &nonce, PeerRole::Desktop)
            .unwrap();

        assert!(verify_auth_proof(
            relay_eph.secret_bytes(),
            &relay_eph.public_key_bytes(),
            &client.public_key_bytes(),
            &nonce,
            PeerRole::Desktop,
            &proof,
        )
        .is_ok());

        // Wrong role must fail.
        assert!(verify_auth_proof(
            relay_eph.secret_bytes(),
            &relay_eph.public_key_bytes(),
            &client.public_key_bytes(),
            &nonce,
            PeerRole::Device,
            &proof,
        )
        .is_err());

        // Wrong static key claiming client's public key must fail.
        let forged = compute_auth_proof(
            &wrong_client.secret_bytes(),
            &client.public_key_bytes(),
            &relay_eph.public_key_bytes(),
            &nonce,
            PeerRole::Desktop,
        )
        .unwrap();
        assert!(verify_auth_proof(
            relay_eph.secret_bytes(),
            &relay_eph.public_key_bytes(),
            &client.public_key_bytes(),
            &nonce,
            PeerRole::Desktop,
            &forged,
        )
        .is_err());
    }

    #[test]
    fn e2ee_bidirectional_roundtrip_and_no_plaintext_leak() {
        let (mut desktop, mut device) = establish_pair();

        let secret_marker = "SUPER_SECRET_TERMINAL_OUTPUT_77412";
        let msg = RemoteMessage::TerminalOutput {
            session_id: "sess-1".to_string(),
            seq: 1,
            data: secret_marker.to_string(),
            is_base64: false,
        };
        let ct = desktop.encrypt_message(&msg).unwrap();
        assert!(!ct.contains(secret_marker));
        let decoded = device.decrypt_message(&ct).unwrap();
        assert_eq!(decoded, msg);

        let reply = RemoteMessage::Input {
            session_id: "sess-1".to_string(),
            data: "ls -la\n".to_string(),
        };
        let ct2 = device.encrypt_message(&reply).unwrap();
        let decoded2 = desktop.decrypt_message(&ct2).unwrap();
        assert_eq!(decoded2, reply);
    }

    #[test]
    fn e2ee_rejects_replay_and_out_of_window_messages() {
        let (mut desktop, mut device) = establish_pair();

        let ct1 = desktop.encrypt_bytes(b"first").unwrap();
        assert_eq!(device.decrypt_bytes(&ct1).unwrap(), b"first");

        // Exact replay must fail.
        let err = device.decrypt_bytes(&ct1).unwrap_err();
        assert!(matches!(err, CryptoError::ReplayDetected(1)));

        // Advance window past 64 messages; counter 2 becomes out of window.
        let ct2 = desktop.encrypt_bytes(b"second").unwrap();
        for i in 3..=70 {
            let ct = desktop
                .encrypt_bytes(format!("msg-{i}").as_bytes())
                .unwrap();
            assert!(device.decrypt_bytes(&ct).is_ok());
        }
        let err = device.decrypt_bytes(&ct2).unwrap_err();
        assert!(matches!(err, CryptoError::ReplayDetected(2)));
    }

    #[test]
    fn e2ee_rejects_wrong_key_tampering_and_reflection() {
        let (mut desktop, mut device) = establish_pair();
        let (_other_desktop, mut other_device) = establish_pair();

        let ct = desktop.encrypt_bytes(b"confidential").unwrap();

        // Wrong session key fails.
        assert!(matches!(
            other_device.decrypt_bytes(&ct),
            Err(CryptoError::DecryptionFailed)
        ));

        // Reflecting sender's own ciphertext back to sender fails (directional key + AAD).
        assert!(matches!(
            desktop.decrypt_bytes(&ct),
            Err(CryptoError::DecryptionFailed)
        ));

        // Tampering a byte fails and must NOT poison the replay window.
        let mut raw = BASE64_STD.decode(&ct).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = BASE64_STD.encode(raw);
        assert!(matches!(
            device.decrypt_bytes(&tampered),
            Err(CryptoError::DecryptionFailed)
        ));

        // Original valid ciphertext with the same counter still succeeds.
        assert_eq!(device.decrypt_bytes(&ct).unwrap(), b"confidential");
    }

    #[test]
    fn safety_number_is_deterministic_and_sensitive_to_keys() {
        let d1 = DesktopIdentity::generate();
        let m1 = DeviceIdentity::generate();
        let m2 = DeviceIdentity::generate();

        let sn1 = safety_number(&d1.public_key_bytes(), &m1.public_key_bytes());
        let sn2 = safety_number(&d1.public_key_bytes(), &m1.public_key_bytes());
        let sn3 = safety_number(&d1.public_key_bytes(), &m2.public_key_bytes());

        assert_eq!(sn1, sn2);
        assert_eq!(sn1.len(), 19); // XXXX-XXXX-XXXX-XXXX
        assert_ne!(sn1, sn3);
    }

    #[test]
    fn pairing_proof_binds_secret_keys_and_code() {
        let secret = generate_pairing_secret();
        let other = generate_pairing_secret();
        let (dk, dv, eph) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let proof = compute_pairing_proof(&secret, &dk, &dv, &eph, "ab12-cd34");
        assert!(verify_pairing_proof(&secret, &dk, &dv, &eph, "AB12CD34", &proof).is_ok());
        assert!(verify_pairing_proof(&other, &dk, &dv, &eph, "AB12CD34", &proof).is_err());
        assert!(verify_pairing_proof(&secret, &dk, &[9u8; 32], &eph, "AB12CD34", &proof).is_err());
        assert!(verify_pairing_proof(&secret, &dk, &dv, &[9u8; 32], "AB12CD34", &proof).is_err());
        assert!(verify_pairing_proof(&secret, &dk, &dv, &eph, "ZZ12CD34", &proof).is_err());
        assert!(verify_pairing_proof(&secret, &dk, &dv, &eph, "AB12CD34", &[0u8; 32]).is_err());
    }

    #[test]
    fn generate_web_crypto_vectors() {
        let desktop_secret = [1u8; 32];
        let device_secret = [2u8; 32];
        let desktop_eph_secret = [3u8; 32];
        let device_eph_secret = [4u8; 32];
        let relay_secret = [5u8; 32];
        let relay_nonce = [6u8; 32];
        let pairing_secret = [7u8; 32];

        let desktop = DesktopIdentity::from_secret_bytes(desktop_secret);
        let device = DeviceIdentity::from_secret_bytes(device_secret);
        let desktop_eph = fixed_ephemeral(desktop_eph_secret);
        let device_eph = fixed_ephemeral(device_eph_secret);
        let relay_eph = fixed_ephemeral(relay_secret);
        let auth_proof = compute_auth_proof(
            &device_secret,
            &device.public_key_bytes(),
            &relay_eph.public_key_bytes(),
            &relay_nonce,
            PeerRole::Device,
        )
        .unwrap();
        let pairing_proof = compute_pairing_proof(
            &pairing_secret,
            &desktop.public_key_bytes(),
            &device.public_key_bytes(),
            &device_eph.public_key_bytes(),
            "ab12-cd34",
        );

        let mut session = E2eeSession::establish(
            PeerRole::Desktop,
            &desktop,
            &desktop_eph,
            &device.public_key_bytes(),
            &device_eph.public_key_bytes(),
        )
        .unwrap();

        let static_dh = x25519_shared(&desktop_secret, &device.public_key_bytes()).unwrap();
        let ephemeral_dh =
            x25519_shared(&desktop_eph_secret, &device_eph.public_key_bytes()).unwrap();
        let mut ikm = Zeroizing::new([0u8; 64]);
        ikm[..32].copy_from_slice(&*static_dh);
        ikm[32..].copy_from_slice(&*ephemeral_dh);
        let mut salt_hasher = Sha256::new();
        salt_hasher.update(E2EE_SALT_DOMAIN);
        salt_hasher.update(desktop.public_key_bytes());
        salt_hasher.update(device.public_key_bytes());
        salt_hasher.update(desktop_eph.public_key_bytes());
        salt_hasher.update(device_eph.public_key_bytes());
        let salt = salt_hasher.finalize();
        let hk = Hkdf::<Sha256>::new(Some(&salt), &*ikm);
        let mut d2m = [0u8; 36];
        let mut m2d = [0u8; 36];
        hk.expand(E2EE_INFO_D2M, &mut d2m).unwrap();
        hk.expand(E2EE_INFO_M2D, &mut m2d).unwrap();
        let d2m_key: [u8; 32] = d2m[..32].try_into().unwrap();
        let m2d_key: [u8; 32] = m2d[..32].try_into().unwrap();

        let messages = [
            serde_json::to_vec(&RemoteMessage::Hello {
                version: 1,
                device_name: "Browser test".to_string(),
                capabilities: Vec::new(),
                app_version: None,
                host_kind: None,
            })
            .unwrap(),
            serde_json::to_vec(&RemoteMessage::ListWorkspaces).unwrap(),
        ];
        let ciphertexts = messages
            .iter()
            .map(|message| session.encrypt_bytes(message).unwrap())
            .collect::<Vec<_>>();

        let vectors = serde_json::json!({
            "inputs": {
                "desktop_secret": encode_key_b64(&desktop_secret),
                "device_secret": encode_key_b64(&device_secret),
                "desktop_ephemeral_secret": encode_key_b64(&desktop_eph_secret),
                "device_ephemeral_secret": encode_key_b64(&device_eph_secret),
                "relay_secret": encode_key_b64(&relay_secret),
                "relay_nonce": encode_key_b64(&relay_nonce),
                "pairing_secret": encode_key_b64(&pairing_secret),
                "pairing_code": "ab12-cd34"
            },
            "expected": {
                "desktop_id": desktop.id(),
                "device_id": device.id(),
                "safety_number": safety_number(&desktop.public_key_bytes(), &device.public_key_bytes()),
                "auth_proof": encode_key_b64(&auth_proof),
                "pairing_proof": encode_key_b64(&pairing_proof),
                "d2m_key": encode_key_b64(&d2m_key),
                "d2m_nonce_prefix": BASE64_STD.encode(&d2m[32..]),
                "m2d_key": encode_key_b64(&m2d_key),
                "m2d_nonce_prefix": BASE64_STD.encode(&m2d[32..]),
                "ciphertexts": ciphertexts
            }
        });

        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../orbit-relay/web/tests/vectors.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec_pretty(&vectors).unwrap()).unwrap();
    }
}
