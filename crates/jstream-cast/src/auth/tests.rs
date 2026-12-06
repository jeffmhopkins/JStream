//! Device authentication without crypto: the signature checks are stubbed, so these
//! pin the message formats and what the chain check refuses. `jstream-outputs` checks
//! real signatures (`cast/channel.rs`).

use super::*;

const TEST_ROOT: &[u8] = include_bytes!("testdata/root.der");
const TEST_INTERMEDIATE: &[u8] = include_bytes!("testdata/inter.der");
const TEST_DEVICE: &[u8] = include_bytes!("testdata/device.der");
/// A TLS certificate valid from 2027-01-01 to 2027-01-03.
const PEER: &[u8] = include_bytes!("testdata/peer.der");
/// 2027-01-02T00:00:00Z.
const NOW: i64 = 1_798_848_000;
const NONCE: [u8; NONCE_LEN] = *b"0123456789abcdef";

fn any_signature(_: SignatureAlgorithm, _: &[u8], _: &[u8], _: &[u8]) -> bool {
    true
}

fn response() -> AuthResponse {
    AuthResponse {
        signature: vec![1; 256],
        device_certificate: TEST_DEVICE.to_vec(),
        intermediates: vec![TEST_INTERMEDIATE.to_vec()],
        sender_nonce: NONCE.to_vec(),
        signature_algorithm: Some(SignatureAlgorithm::RsaPkcs1Sha256),
    }
}

fn check(response: &AuthResponse, roots: &[&[u8]], now: i64) -> Result<(), AuthError> {
    authenticate(
        &response.to_message("sender-0"),
        PEER,
        &NONCE,
        now,
        roots,
        &any_signature,
    )
}

#[test]
fn the_challenge_carries_the_nonce_and_asks_for_sha_256() {
    let message = challenge(&NONCE);
    assert_eq!(message.namespace, NS_DEVICE_AUTH);
    assert_eq!(
        (message.source.as_str(), message.destination.as_str()),
        (SENDER_0, RECEIVER_0)
    );
    let Payload::Binary(body) = &message.payload else {
        panic!("binary");
    };
    // DeviceAuthMessage { challenge (1) { sender_nonce (2), hash_algorithm (3) = SHA256 } }
    let mut expected = vec![0x0a, 20, 0x12, 16];
    expected.extend_from_slice(&NONCE);
    expected.extend_from_slice(&[0x18, 1]);
    assert_eq!(body, &expected);
    // And it survives the wire.
    assert_eq!(CastMessage::decode(&message.encode()), Ok(message));
}

#[test]
fn a_response_round_trips() {
    let response = response();
    assert_eq!(
        read_response(&response.to_message("sender-0")),
        Ok(response)
    );
}

#[test]
fn a_chain_to_a_given_root_is_accepted_and_the_signature_decides() {
    assert_eq!(check(&response(), &[TEST_ROOT], NOW), Ok(()));
    // What the device signs: the echoed nonce, then the TLS certificate, with its key.
    let device = x509::parse(TEST_DEVICE).expect("parses");
    let signed = std::cell::RefCell::new(Vec::new());
    let verify = |alg: SignatureAlgorithm, key: &[u8], message: &[u8], _: &[u8]| {
        signed
            .borrow_mut()
            .push((alg, key.to_vec(), message.to_vec()));
        message.starts_with(&NONCE) == (key == device.public_key)
    };
    let result = authenticate(
        &response().to_message("sender-0"),
        PEER,
        &NONCE,
        NOW,
        &[TEST_ROOT],
        &verify,
    );
    assert_eq!(result, Ok(()));
    let last = signed.borrow().last().cloned().expect("verified");
    assert_eq!(last.0, SignatureAlgorithm::RsaPkcs1Sha256);
    assert_eq!(last.1, device.public_key);
    assert_eq!(last.2, [&NONCE[..], PEER].concat());
    // A signature that doesn't verify, there or anywhere in the chain, fails.
    let reply = response().to_message("sender-0");
    let no_answer = |_: SignatureAlgorithm, _: &[u8], m: &[u8], _: &[u8]| !m.starts_with(&NONCE);
    assert_eq!(
        authenticate(&reply, PEER, &NONCE, NOW, &[TEST_ROOT], &no_answer),
        Err(AuthError::Signature)
    );
    let no_chain = |_: SignatureAlgorithm, _: &[u8], m: &[u8], _: &[u8]| m.starts_with(&NONCE);
    assert!(matches!(
        authenticate(&reply, PEER, &NONCE, NOW, &[TEST_ROOT], &no_chain),
        Err(AuthError::Untrusted(_))
    ));
}

#[test]
fn a_device_without_a_cast_root_is_refused() {
    // The test chain against Google's roots.
    assert_eq!(
        check(&response(), &CAST_ROOTS, NOW),
        Err(AuthError::Untrusted("doesn't chain to a Cast root"))
    );
    // Without its intermediate.
    let mut missing = response();
    missing.intermediates.clear();
    assert_eq!(
        check(&missing, &[TEST_ROOT], NOW),
        Err(AuthError::Untrusted("doesn't chain to a Cast root"))
    );
    // A CA certificate presented as the device's: it may not sign.
    let mut ca = response();
    ca.device_certificate = TEST_INTERMEDIATE.to_vec();
    ca.intermediates.clear();
    assert_eq!(
        check(&ca, &[TEST_ROOT], NOW),
        Err(AuthError::Untrusted("may not sign"))
    );
    // The device certificate as an intermediate: not a CA.
    let mut leaf_as_ca = response();
    leaf_as_ca.intermediates = vec![TEST_DEVICE.to_vec(), TEST_INTERMEDIATE.to_vec()];
    assert_eq!(
        check(&leaf_as_ca, &[TEST_ROOT], NOW),
        Ok(()),
        "an unused extra is ignored"
    );
}

#[test]
fn the_tls_certificate_must_be_valid_now_and_short_lived() {
    let day = 86_400;
    assert_eq!(
        check(&response(), &[TEST_ROOT], NOW - 2 * day),
        Err(AuthError::PeerCertificate("isn't valid yet"))
    );
    assert_eq!(
        check(&response(), &[TEST_ROOT], NOW + 2 * day),
        Err(AuthError::PeerCertificate("has expired"))
    );
    // The device certificate, valid for twenty years, as the TLS one.
    let reply = response().to_message("sender-0");
    assert_eq!(
        authenticate(
            &reply,
            TEST_DEVICE,
            &NONCE,
            NOW,
            &[TEST_ROOT],
            &any_signature
        ),
        Err(AuthError::PeerCertificate("is valid for too long"))
    );
    assert_eq!(
        authenticate(
            &reply,
            b"not a certificate",
            &NONCE,
            NOW,
            &[TEST_ROOT],
            &any_signature
        ),
        Err(AuthError::PeerCertificate("is unreadable"))
    );
}

#[test]
fn the_device_certificate_must_be_valid_now() {
    // 2047, after the test chain expires; the TLS certificate is checked first, so this
    // reads the chain directly.
    let response = response();
    let later = NOW + 21 * 365 * 86_400;
    assert!(matches!(
        verify_chain(&response, later, &[TEST_ROOT], &any_signature),
        Err(AuthError::Untrusted("isn't valid now"))
    ));
}

#[test]
fn an_echoed_nonce_must_be_the_challenge_s_and_none_is_allowed() {
    let mut other = response();
    other.sender_nonce = b"fedcba9876543210".to_vec();
    assert_eq!(check(&other, &[TEST_ROOT], NOW), Err(AuthError::Nonce));
    // Older devices echo none, and sign the TLS certificate alone.
    let mut none = response();
    none.sender_nonce.clear();
    assert_eq!(check(&none, &[TEST_ROOT], NOW), Ok(()));
}

#[test]
fn a_device_error_or_a_malformed_answer_is_refused() {
    // DeviceAuthMessage { error (3) { error_type (1) = NO_TLS (1) } }
    let error = CastMessage {
        source: RECEIVER_0.into(),
        destination: SENDER_0.into(),
        namespace: NS_DEVICE_AUTH.into(),
        payload: Payload::Binary(vec![0x1a, 2, 0x08, 1]),
    };
    assert_eq!(read_response(&error), Err(AuthError::Device(1)));
    let mut utf8 = error.clone();
    utf8.payload = Payload::Utf8("{}".into());
    assert_eq!(read_response(&utf8), Err(AuthError::Reply("isn't binary")));
    let mut other = error.clone();
    other.namespace = "urn:x-cast:com.google.cast.tp.heartbeat".into();
    assert_eq!(
        read_response(&other),
        Err(AuthError::Reply("is on another namespace"))
    );
    let mut unsigned = response();
    unsigned.signature.clear();
    assert_eq!(
        read_response(&unsigned.to_message("s")),
        Err(AuthError::Reply("has no signature"))
    );
    // Every truncation of a good answer is refused or read short, never a panic.
    let Payload::Binary(body) = response().to_message("s").payload else {
        panic!("binary");
    };
    for cut in 0..body.len() {
        let mut short = error.clone();
        short.payload = Payload::Binary(body[..cut].to_vec());
        assert!(read_response(&short).is_err(), "cut at {cut}");
    }
}

#[test]
fn every_issuer_must_be_a_ca_that_may_sign_certificates() {
    // The roots Google's devices chain to are CAs that may.
    for root in CAST_ROOTS {
        let root = x509::parse(root).expect("parses");
        assert!(root.basic_constraints.is_some_and(|c| c.ca));
        assert!(root.key_usage.is_none_or(|u| u.key_cert_sign));
    }
    // The test device's certificate as a root: not a CA.
    let mut response = response();
    response.intermediates.clear();
    response.device_certificate = TEST_DEVICE.to_vec();
    let fake_root = TEST_DEVICE;
    // Its issuer is the intermediate, so it chains to nothing given.
    assert_eq!(
        check(&response, &[fake_root], NOW),
        Err(AuthError::Untrusted("doesn't chain to a Cast root"))
    );
    // The intermediate as the root: a CA, path length 0, which signs the device.
    assert_eq!(check(&response, &[TEST_INTERMEDIATE], NOW), Ok(()));
}
