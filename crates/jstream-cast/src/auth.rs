//! Cast device authentication: the challenge a sender sends on a new channel, and the
//! check of the device's answer, as Chromium's Open Screen library does it.
//!
//! The sender sends a `DeviceAuthMessage` with a challenge on
//! [`NS_DEVICE_AUTH`] ([`challenge`]). The device answers with its device certificate,
//! the intermediates that chain it to one of Google's Cast root CAs, and an RSA
//! signature by the device key over the challenge's nonce followed by the TLS
//! certificate the device presented on this connection. So only a device holding a
//! device key Google's roots vouch for can answer for this TLS connection.
//! [`authenticate`] checks it:
//!
//! - the TLS certificate is valid now and expires within [`MAX_PEER_CERT_LIFETIME`]
//!   (devices make a new one often; the answer signs it, so its validity is the
//!   answer's);
//! - the echoed nonce, when the device echoes one, is the challenge's;
//! - the device certificate is valid now, has the digital signature key usage, and
//!   chains to one of the `roots` through the intermediates given: each certificate
//!   signed by the next, every issuer valid now (a root at any time), a CA by its basic
//!   constraints, allowed to sign certificates by its key usage when it has one, within
//!   every path length constraint, with no critical extension nothing here reads and
//!   no name constraints;
//! - the signature over nonce and TLS certificate verifies with the device key.
//!
//! Signatures are RSA PKCS #1 v1.5, with SHA-1 accepted as Cast chains still use it;
//! keys must be at least 2048 bits. The caller verifies them ([`VerifySignature`]), so
//! this crate stays free of crypto and I/O. Google's revocation list is not checked,
//! as Open Screen leaves it optional by default.
//!
//! The roots are Google's public Cast root certificates, [`CAST_ROOT_CA`] and
//! [`EUREKA_ROOT_CA`], as Chromium's BSD-licensed Open Screen library carries them
//! (`cast/common/certificate/cast_root_ca_cert_der-inc.h` and
//! `eureka_root_ca_der-inc.h`).

use std::fmt;

use crate::frame::{CastMessage, FrameError, Payload, put_bytes, put_enum, varint};

mod x509;

/// The device authentication namespace.
pub const NS_DEVICE_AUTH: &str = "urn:x-cast:com.google.cast.tp.deviceauth";
/// The platform sender and receiver, which device authentication runs between.
pub const SENDER_0: &str = "sender-0";
pub use crate::session::RECEIVER_0;

/// The challenge nonce's length, in bytes.
pub const NONCE_LEN: usize = 16;

/// The longest a device's TLS certificate may still be valid for, in seconds (four
/// days, as Open Screen allows).
pub const MAX_PEER_CERT_LIFETIME: i64 = 4 * 86_400;

/// The most intermediates an answer may carry.
pub const MAX_INTERMEDIATES: usize = 8;

/// Google's Cast Root CA (Mountain View, `OU=Cast`), DER.
pub const CAST_ROOT_CA: &[u8] = include_bytes!("auth/roots/cast-root-ca.der");
/// Google's Eureka Root CA (`OU=Google TV`), which older devices chain to, DER.
pub const EUREKA_ROOT_CA: &[u8] = include_bytes!("auth/roots/eureka-root-ca.der");
/// The roots a Cast device's certificate must chain to.
pub const CAST_ROOTS: [&[u8]; 2] = [CAST_ROOT_CA, EUREKA_ROOT_CA];

/// An RSA PKCS #1 v1.5 signature and its digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureAlgorithm {
    /// With SHA-1, which Cast certificates and older devices' answers still use.
    RsaPkcs1Sha1,
    /// With SHA-256.
    RsaPkcs1Sha256,
    /// With SHA-384.
    RsaPkcs1Sha384,
    /// With SHA-512.
    RsaPkcs1Sha512,
}

/// Verifies `signature` over `message` with the RSA public key `key` (the
/// `RSAPublicKey` DER from a certificate) by `algorithm`, refusing keys under 2048
/// bits. Supplied by the caller, which has the crypto.
pub type VerifySignature<'a> = &'a dyn Fn(SignatureAlgorithm, &[u8], &[u8], &[u8]) -> bool;

/// Why a device didn't prove it is a Cast device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// The answer isn't a device authentication response.
    Reply(&'static str),
    /// The device answered with an error of this type (`AuthError.error_type`).
    Device(u64),
    /// The device's TLS certificate is unreadable, not valid now, or valid too long.
    PeerCertificate(&'static str),
    /// The device echoed a nonce that isn't the challenge's.
    Nonce,
    /// A certificate in its answer is unreadable or not what Cast uses.
    Certificate(&'static str),
    /// Its certificates don't chain to a Cast root as they must.
    Untrusted(&'static str),
    /// The signature over the nonce and TLS certificate doesn't verify.
    Signature,
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reply(what) => write!(f, "its authentication answer {what}"),
            Self::Device(kind) => write!(f, "it answered the challenge with error {kind}"),
            Self::PeerCertificate(what) => write!(f, "its TLS certificate {what}"),
            Self::Nonce => f.write_str("it answered a different challenge"),
            Self::Certificate(what) => write!(f, "a certificate it sent {what}"),
            Self::Untrusted(what) => write!(f, "its certificate {what}"),
            Self::Signature => f.write_str("its signature over this connection doesn't verify"),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<FrameError> for AuthError {
    fn from(_: FrameError) -> Self {
        Self::Reply("is malformed")
    }
}

/// The challenge to send on a new channel, with `nonce` (fresh and random for each
/// channel), asking for a SHA-256 signature.
pub fn challenge(nonce: &[u8; NONCE_LEN]) -> CastMessage {
    let mut challenge = Vec::with_capacity(4 + NONCE_LEN);
    put_bytes(&mut challenge, 2, nonce);
    put_enum(&mut challenge, 3, 1);
    let mut message = Vec::with_capacity(challenge.len() + 2);
    put_bytes(&mut message, 1, &challenge);
    CastMessage {
        source: SENDER_0.into(),
        destination: RECEIVER_0.into(),
        namespace: NS_DEVICE_AUTH.into(),
        payload: Payload::Binary(message),
    }
}

/// A device's answer to the challenge, as read from its `AuthResponse`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthResponse {
    /// The device key's signature over the nonce and TLS certificate.
    pub signature: Vec<u8>,
    /// The device certificate, DER.
    pub device_certificate: Vec<u8>,
    /// The intermediates that chain it to a root, DER.
    pub intermediates: Vec<Vec<u8>>,
    /// The nonce it echoed, empty when it echoed none.
    pub sender_nonce: Vec<u8>,
    /// The signature's digest: SHA-1 (the default) or SHA-256.
    pub signature_algorithm: Option<SignatureAlgorithm>,
}

impl AuthResponse {
    /// The protobuf `DeviceAuthMessage` carrying this response: how a device answers,
    /// for tests and fake devices.
    pub fn to_message(&self, to: &str) -> CastMessage {
        let mut response = Vec::new();
        put_bytes(&mut response, 1, &self.signature);
        put_bytes(&mut response, 2, &self.device_certificate);
        for intermediate in &self.intermediates {
            put_bytes(&mut response, 3, intermediate);
        }
        if !self.sender_nonce.is_empty() {
            put_bytes(&mut response, 5, &self.sender_nonce);
        }
        if self.signature_algorithm == Some(SignatureAlgorithm::RsaPkcs1Sha256) {
            put_enum(&mut response, 6, 1);
        }
        let mut message = Vec::new();
        put_bytes(&mut message, 2, &response);
        CastMessage {
            source: RECEIVER_0.into(),
            destination: to.into(),
            namespace: NS_DEVICE_AUTH.into(),
            payload: Payload::Binary(message),
        }
    }
}

/// The length-delimited fields and varints of one protobuf message, in order.
fn fields(mut buf: &[u8]) -> Result<Vec<(u64, Field<'_>)>, AuthError> {
    let mut out = Vec::new();
    while !buf.is_empty() {
        let key = varint(&mut buf)?;
        let field = key >> 3;
        match key & 7 {
            0 => out.push((field, Field::Varint(varint(&mut buf)?))),
            2 => {
                let len = usize::try_from(varint(&mut buf)?)
                    .map_err(|_| AuthError::Reply("is malformed"))?;
                let (bytes, rest) = buf
                    .split_at_checked(len)
                    .ok_or(AuthError::Reply("is malformed"))?;
                buf = rest;
                out.push((field, Field::Bytes(bytes)));
            }
            1 => buf = buf.get(8..).ok_or(AuthError::Reply("is malformed"))?,
            5 => buf = buf.get(4..).ok_or(AuthError::Reply("is malformed"))?,
            _ => return Err(AuthError::Reply("is malformed")),
        }
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

/// Reads a device's answer: a binary `DeviceAuthMessage` on [`NS_DEVICE_AUTH`].
///
/// # Errors
/// [`AuthError::Reply`] when it isn't one, has no response or names an unknown
/// algorithm, and [`AuthError::Device`] when the device answered with an error.
pub fn read_response(reply: &CastMessage) -> Result<AuthResponse, AuthError> {
    if reply.namespace != NS_DEVICE_AUTH {
        return Err(AuthError::Reply("is on another namespace"));
    }
    let Payload::Binary(body) = &reply.payload else {
        return Err(AuthError::Reply("isn't binary"));
    };
    let mut response = None;
    for (field, value) in fields(body)? {
        match (field, value) {
            (2, Field::Bytes(bytes)) => response = Some(bytes),
            (3, Field::Bytes(error)) => {
                let kind = fields(error)?
                    .into_iter()
                    .find_map(|(f, v)| match (f, v) {
                        (1, Field::Varint(kind)) => Some(kind),
                        _ => None,
                    })
                    .unwrap_or(0);
                return Err(AuthError::Device(kind));
            }
            _ => {}
        }
    }
    let response = response.ok_or(AuthError::Reply("has no response"))?;
    let mut out = AuthResponse::default();
    let (mut signature, mut certificate) = (false, false);
    for (field, value) in fields(response)? {
        match (field, value) {
            (1, Field::Bytes(bytes)) => {
                out.signature = bytes.to_vec();
                signature = true;
            }
            (2, Field::Bytes(bytes)) => {
                out.device_certificate = bytes.to_vec();
                certificate = true;
            }
            (3, Field::Bytes(bytes)) => {
                if out.intermediates.len() == MAX_INTERMEDIATES {
                    return Err(AuthError::Reply("has too many certificates"));
                }
                out.intermediates.push(bytes.to_vec());
            }
            // RSASSA-PKCS1v15 (1), or unspecified (0); PSS is not used by Cast devices.
            (4, Field::Varint(0 | 1)) => {}
            (4, Field::Varint(_)) => {
                return Err(AuthError::Reply(
                    "names a signature scheme Cast doesn't use",
                ));
            }
            (5, Field::Bytes(bytes)) => out.sender_nonce = bytes.to_vec(),
            (6, Field::Varint(0)) => {
                out.signature_algorithm = Some(SignatureAlgorithm::RsaPkcs1Sha1)
            }
            (6, Field::Varint(1)) => {
                out.signature_algorithm = Some(SignatureAlgorithm::RsaPkcs1Sha256);
            }
            (6, Field::Varint(_)) => return Err(AuthError::Reply("names an unknown digest")),
            _ => {}
        }
    }
    if !signature || out.signature.is_empty() {
        return Err(AuthError::Reply("has no signature"));
    }
    if !certificate {
        return Err(AuthError::Reply("has no device certificate"));
    }
    Ok(out)
}

/// Checks a device's answer to [`challenge`]`(nonce)` on a connection whose TLS
/// certificate is `peer_certificate` (DER), at `now` (Unix seconds), against `roots`
/// (normally [`CAST_ROOTS`]). See the module docs for what is checked.
///
/// # Errors
/// Why the device didn't prove it is a Cast device.
pub fn authenticate(
    reply: &CastMessage,
    peer_certificate: &[u8],
    nonce: &[u8; NONCE_LEN],
    now: i64,
    roots: &[&[u8]],
    verify: VerifySignature<'_>,
) -> Result<(), AuthError> {
    let response = read_response(reply)?;
    let (not_before, not_after) = x509::validity(peer_certificate)
        .map_err(|_| AuthError::PeerCertificate("is unreadable"))?;
    if now < not_before {
        return Err(AuthError::PeerCertificate("isn't valid yet"));
    }
    if not_after < now {
        return Err(AuthError::PeerCertificate("has expired"));
    }
    if not_after > now.saturating_add(MAX_PEER_CERT_LIFETIME) {
        return Err(AuthError::PeerCertificate("is valid for too long"));
    }
    if !response.sender_nonce.is_empty() && response.sender_nonce != nonce {
        return Err(AuthError::Nonce);
    }
    let device = verify_chain(&response, now, roots, verify)?;
    let mut signed = Vec::with_capacity(response.sender_nonce.len() + peer_certificate.len());
    signed.extend_from_slice(&response.sender_nonce);
    signed.extend_from_slice(peer_certificate);
    let algorithm = response
        .signature_algorithm
        .unwrap_or(SignatureAlgorithm::RsaPkcs1Sha1);
    if verify(algorithm, device.public_key, &signed, &response.signature) {
        Ok(())
    } else {
        Err(AuthError::Signature)
    }
}

/// Checks that each of `roots` is a certificate this module reads, signed by its own
/// key: a check of the embedded roots, and of `verify` against them.
///
/// # Errors
/// [`AuthError::Certificate`] for a root it can't read, [`AuthError::Untrusted`] for
/// one whose signature doesn't verify with its own key.
pub fn check_roots(roots: &[&[u8]], verify: VerifySignature<'_>) -> Result<(), AuthError> {
    for der in roots {
        let root = x509::parse(der)?;
        if root.subject != root.issuer
            || !verify(root.signed_with, root.public_key, root.tbs, root.signature)
        {
            return Err(AuthError::Untrusted("isn't signed by its own key"));
        }
    }
    Ok(())
}

/// The device certificate, once it is shown to chain to one of `roots` (module docs).
fn verify_chain<'a>(
    response: &'a AuthResponse,
    now: i64,
    roots: &'a [&'a [u8]],
    verify: VerifySignature<'_>,
) -> Result<x509::Certificate<'a>, AuthError> {
    let device = x509::parse(&response.device_certificate)?;
    if now < device.not_before || device.not_after < now {
        return Err(AuthError::Untrusted("isn't valid now"));
    }
    if !device
        .key_usage
        .is_some_and(|usage| usage.digital_signature)
    {
        return Err(AuthError::Untrusted("may not sign"));
    }
    let intermediates = response
        .intermediates
        .iter()
        .map(|der| x509::parse(der))
        .collect::<Result<Vec<_>, _>>()?;
    // A root that can't be read is no root.
    let roots: Vec<_> = roots
        .iter()
        .filter_map(|der| x509::parse(der).ok())
        .collect();
    let signs = |issuer: &x509::Certificate<'_>, subject: &x509::Certificate<'_>| {
        issuer.subject == subject.issuer
            && verify(
                subject.signed_with,
                issuer.public_key,
                subject.tbs,
                subject.signature,
            )
    };
    // From the device certificate up, each certificate's issuer: a root ends the path.
    let mut path = vec![device.clone()];
    let mut used = vec![false; intermediates.len()];
    let root = loop {
        let current = path.last().ok_or(AuthError::Untrusted("has no path"))?;
        if let Some(root) = roots.iter().find(|root| signs(root, current)) {
            break root.clone();
        }
        let next = (0..intermediates.len())
            .find(|&i| !used[i] && signs(&intermediates[i], current))
            .ok_or(AuthError::Untrusted("doesn't chain to a Cast root"))?;
        used[next] = true;
        path.push(intermediates[next].clone());
    };
    // The issuers, from the root down: what each may sign (Open Screen's checks).
    let mut issuers = path[1..].to_vec();
    issuers.push(root);
    let mut max_path_len = issuers.len() - 1;
    for (depth, issuer) in issuers.iter().rev().enumerate() {
        let is_root = depth == 0;
        if !is_root {
            if now < issuer.not_before || issuer.not_after < now {
                return Err(AuthError::Untrusted(
                    "chains through a certificate not valid now",
                ));
            }
            if issuer.subject != issuer.issuer {
                if max_path_len == 0 {
                    return Err(AuthError::Untrusted("chains through too many certificates"));
                }
                max_path_len -= 1;
            }
        }
        if issuer.key_usage.is_some_and(|usage| !usage.key_cert_sign) {
            return Err(AuthError::Untrusted(
                "chains through a key that may not sign certificates",
            ));
        }
        let Some(constraints) = issuer.basic_constraints.filter(|c| c.ca) else {
            return Err(AuthError::Untrusted(
                "chains through a certificate that isn't a CA",
            ));
        };
        if let Some(limit) = constraints.path_len {
            max_path_len = max_path_len.min(usize::from(limit));
        }
        if issuer.unknown_critical {
            return Err(AuthError::Untrusted(
                "chains through a critical extension it can't check",
            ));
        }
        if issuer.name_constraints {
            return Err(AuthError::Untrusted(
                "chains through name constraints it can't check",
            ));
        }
    }
    Ok(device)
}

#[cfg(test)]
mod tests;
