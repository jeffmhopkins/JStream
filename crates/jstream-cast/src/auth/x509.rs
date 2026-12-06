//! The parts of an X.509 certificate that Cast device authentication reads, from its
//! DER: the signed part and its signature, issuer and subject (compared as their DER),
//! validity, the RSA public key, and the key usage and basic constraints extensions.
//!
//! Only what Cast chains use is accepted: RSA keys, and RSA PKCS #1 v1.5 signatures with
//! SHA-1, SHA-256, SHA-384 or SHA-512. Anything else, and any DER this reader can't
//! walk, is an error, never a default.

use super::{AuthError, SignatureAlgorithm};

/// `rsaEncryption` (1.2.840.113549.1.1.1).
const RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
/// The RSA PKCS #1 v1.5 signature OIDs (1.2.840.113549.1.1.x).
const SHA1_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x05];
const SHA256_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const SHA384_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const SHA512_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
/// Key usage (2.5.29.15), basic constraints (2.5.29.19).
const KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
const BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13];
/// Name constraints (2.5.29.30), which nothing here checks, so a chain with them is
/// refused.
const NAME_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x1e];

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OCTET_STRING: u8 = 0x04;
const NULL: u8 = 0x05;
const OID: u8 = 0x06;
const BOOLEAN: u8 = 0x01;
const UTC_TIME: u8 = 0x17;
const GENERALIZED_TIME: u8 = 0x18;
/// `[0]`, `[1]`, `[2]` and `[3]` in a `TBSCertificate`.
const VERSION: u8 = 0xa0;
const ISSUER_UID: u8 = 0x81;
const SUBJECT_UID: u8 = 0x82;
const EXTENSIONS: u8 = 0xa3;

/// A certificate, as far as device authentication reads it. Borrowed from its DER.
#[derive(Clone, Debug)]
pub(crate) struct Certificate<'a> {
    /// The signed `TBSCertificate`, whole.
    pub tbs: &'a [u8],
    /// How the issuer signed it.
    pub signed_with: SignatureAlgorithm,
    /// The issuer's signature over `tbs`.
    pub signature: &'a [u8],
    /// The issuer's and subject's names, as DER.
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    /// Validity, in seconds since the Unix epoch.
    pub not_before: i64,
    pub not_after: i64,
    /// The RSA public key, as the `RSAPublicKey` DER in its `subjectPublicKeyInfo`.
    pub public_key: &'a [u8],
    /// The key usage extension's bits (bit 0 first), when it has one.
    pub key_usage: Option<KeyUsage>,
    /// The basic constraints extension, when it has one.
    pub basic_constraints: Option<BasicConstraints>,
    /// Whether it has a critical extension other than key usage and basic constraints,
    /// which nothing here understands.
    pub unknown_critical: bool,
    /// Whether it has name constraints, critical or not.
    pub name_constraints: bool,
}

/// Key usage bits device authentication reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyUsage {
    pub digital_signature: bool,
    pub key_cert_sign: bool,
}

/// A basic constraints extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BasicConstraints {
    pub ca: bool,
    pub path_len: Option<u8>,
}

fn bad(what: &'static str) -> AuthError {
    AuthError::Certificate(what)
}

/// A DER reader over one level of TLVs.
#[derive(Clone, Copy)]
struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }

    /// The next TLV: its tag, its contents, and the whole TLV's bytes.
    fn next(&mut self) -> Result<(u8, &'a [u8], &'a [u8]), AuthError> {
        let all = self.0;
        let (&tag, rest) = all.split_first().ok_or(bad("ends early"))?;
        if tag & 0x1f == 0x1f {
            return Err(bad("uses a long-form tag"));
        }
        let (&first, mut rest) = rest.split_first().ok_or(bad("ends early"))?;
        let len = if first < 0x80 {
            usize::from(first)
        } else {
            let n = usize::from(first & 0x7f);
            if n == 0 || n > 4 {
                return Err(bad("has a length it can't read"));
            }
            let (bytes, after) = rest.split_at_checked(n).ok_or(bad("ends early"))?;
            rest = after;
            bytes.iter().fold(0, |len, &b| len << 8 | usize::from(b))
        };
        let header = all.len() - rest.len();
        let (contents, after) = rest.split_at_checked(len).ok_or(bad("ends early"))?;
        self.0 = after;
        Ok((tag, contents, &all[..header + len]))
    }

    /// The next TLV's contents, which must have `tag`.
    fn expect(&mut self, tag: u8, what: &'static str) -> Result<&'a [u8], AuthError> {
        match self.next()? {
            (t, contents, _) if t == tag => Ok(contents),
            _ => Err(bad(what)),
        }
    }

    /// The next TLV, whole, which must have `tag`.
    fn expect_whole(&mut self, tag: u8, what: &'static str) -> Result<&'a [u8], AuthError> {
        match self.next()? {
            (t, _, whole) if t == tag => Ok(whole),
            _ => Err(bad(what)),
        }
    }

    fn done(&self, what: &'static str) -> Result<(), AuthError> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(bad(what))
        }
    }
}

/// The signature algorithm an `AlgorithmIdentifier`'s contents name.
fn signature_algorithm(contents: &[u8]) -> Result<SignatureAlgorithm, AuthError> {
    let mut d = Der(contents);
    let oid = d.expect(OID, "has a malformed signature algorithm")?;
    // The parameters are NULL or absent.
    if !d.is_empty() {
        d.expect(NULL, "has signature parameters")?;
        d.done("has signature parameters")?;
    }
    Ok(match oid {
        SHA1_WITH_RSA => SignatureAlgorithm::RsaPkcs1Sha1,
        SHA256_WITH_RSA => SignatureAlgorithm::RsaPkcs1Sha256,
        SHA384_WITH_RSA => SignatureAlgorithm::RsaPkcs1Sha384,
        SHA512_WITH_RSA => SignatureAlgorithm::RsaPkcs1Sha512,
        _ => return Err(bad("is signed with an algorithm Cast doesn't use")),
    })
}

/// A BIT STRING's bytes, which must have no unused bits.
fn whole_bits(contents: &[u8]) -> Result<&[u8], AuthError> {
    match contents.split_first() {
        Some((0, bits)) => Ok(bits),
        _ => Err(bad("has a bit string with unused bits")),
    }
}

/// A `Time` (UTCTime or GeneralizedTime, in UTC to the second) as Unix seconds.
fn time(tag: u8, contents: &[u8]) -> Result<i64, AuthError> {
    let text = std::str::from_utf8(contents).map_err(|_| bad("has a malformed time"))?;
    let digits = text.strip_suffix('Z').ok_or(bad("has a time not in UTC"))?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad("has a malformed time"));
    }
    let num = |s: &str| s.parse::<i64>().map_err(|_| bad("has a malformed time"));
    let (year, rest) = match (tag, digits.len()) {
        (UTC_TIME, 12) => {
            let yy = num(&digits[..2])?;
            (if yy < 50 { 2000 + yy } else { 1900 + yy }, &digits[2..])
        }
        (GENERALIZED_TIME, 14) => (num(&digits[..4])?, &digits[4..]),
        _ => return Err(bad("has a malformed time")),
    };
    let (month, day) = (num(&rest[..2])?, num(&rest[2..4])?);
    let (hour, minute, second) = (num(&rest[4..6])?, num(&rest[6..8])?, num(&rest[8..10])?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(bad("has a malformed time"));
    }
    Ok(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Days from 1970-01-01 to the given proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses `der` as one certificate, with nothing after it.
pub(crate) fn parse(der: &[u8]) -> Result<Certificate<'_>, AuthError> {
    let mut outer = Der(der);
    let cert = outer.expect(SEQUENCE, "isn't a certificate")?;
    outer.done("has bytes after it")?;
    let mut cert = Der(cert);
    let tbs = cert.expect_whole(SEQUENCE, "has no signed part")?;
    let outer_algorithm = cert.expect(SEQUENCE, "has no signature algorithm")?;
    let signature = whole_bits(cert.expect(BIT_STRING, "has no signature")?)?;
    cert.done("has bytes after its signature")?;

    let mut t = Der(Der(tbs).expect(SEQUENCE, "has no signed part")?);
    if t.peek() == Some(VERSION) {
        let mut version = Der(t.expect(VERSION, "has a malformed version")?);
        let v = version.expect(INTEGER, "has a malformed version")?;
        version.done("has a malformed version")?;
        if v != [2] {
            return Err(bad("isn't X.509 version 3"));
        }
    }
    t.expect(INTEGER, "has no serial number")?;
    let inner_algorithm = t.expect(SEQUENCE, "has no signature algorithm")?;
    // The algorithm signed over must be the one the signature says it is.
    if inner_algorithm != outer_algorithm {
        return Err(bad("names two signature algorithms"));
    }
    let signed_with = signature_algorithm(outer_algorithm)?;
    let issuer = t.expect_whole(SEQUENCE, "has no issuer")?;
    let mut validity = Der(t.expect(SEQUENCE, "has no validity")?);
    let (tag, contents, _) = validity.next()?;
    let not_before = time(tag, contents)?;
    let (tag, contents, _) = validity.next()?;
    let not_after = time(tag, contents)?;
    validity.done("has a malformed validity")?;
    let subject = t.expect_whole(SEQUENCE, "has no subject")?;

    let mut spki = Der(t.expect(SEQUENCE, "has no public key")?);
    let mut algorithm = Der(spki.expect(SEQUENCE, "has a malformed public key")?);
    if algorithm.expect(OID, "has a malformed public key")? != RSA_ENCRYPTION {
        return Err(bad("has a key that isn't RSA"));
    }
    let public_key = whole_bits(spki.expect(BIT_STRING, "has a malformed public key")?)?;
    spki.done("has a malformed public key")?;

    let mut key_usage = None;
    let mut basic_constraints = None;
    let mut unknown_critical = false;
    let mut name_constraints = false;
    while let Some(tag) = t.peek() {
        let contents = match tag {
            ISSUER_UID | SUBJECT_UID => {
                t.next()?;
                continue;
            }
            EXTENSIONS => t.expect(EXTENSIONS, "has malformed extensions")?,
            _ => return Err(bad("has a field it can't read")),
        };
        let mut list = Der(contents);
        let mut extensions = Der(list.expect(SEQUENCE, "has malformed extensions")?);
        list.done("has malformed extensions")?;
        while !extensions.is_empty() {
            let mut ext = Der(extensions.expect(SEQUENCE, "has a malformed extension")?);
            let oid = ext.expect(OID, "has a malformed extension")?;
            let critical = if ext.peek() == Some(BOOLEAN) {
                ext.expect(BOOLEAN, "has a malformed extension")? == [0xff]
            } else {
                false
            };
            let value = ext.expect(OCTET_STRING, "has a malformed extension")?;
            ext.done("has a malformed extension")?;
            match oid {
                KEY_USAGE => {
                    if key_usage.is_some() {
                        return Err(bad("has two key usage extensions"));
                    }
                    key_usage = Some(parse_key_usage(value)?);
                }
                BASIC_CONSTRAINTS => {
                    if basic_constraints.is_some() {
                        return Err(bad("has two basic constraints extensions"));
                    }
                    basic_constraints = Some(parse_basic_constraints(value)?);
                }
                NAME_CONSTRAINTS => name_constraints = true,
                _ => unknown_critical |= critical,
            }
        }
    }
    Ok(Certificate {
        tbs,
        signed_with,
        signature,
        issuer,
        subject,
        not_before,
        not_after,
        public_key,
        key_usage,
        basic_constraints,
        unknown_critical,
        name_constraints,
    })
}

/// The validity of the certificate `der`, in Unix seconds, whatever its key and
/// signature: for the TLS certificate a device presents, which is checked only for its
/// lifetime.
pub(crate) fn validity(der: &[u8]) -> Result<(i64, i64), AuthError> {
    let mut outer = Der(der);
    let mut cert = Der(outer.expect(SEQUENCE, "isn't a certificate")?);
    outer.done("has bytes after it")?;
    let mut t = Der(cert.expect(SEQUENCE, "has no signed part")?);
    if t.peek() == Some(VERSION) {
        t.next()?;
    }
    t.expect(INTEGER, "has no serial number")?;
    t.expect(SEQUENCE, "has no signature algorithm")?;
    t.expect(SEQUENCE, "has no issuer")?;
    let mut validity = Der(t.expect(SEQUENCE, "has no validity")?);
    let (tag, contents, _) = validity.next()?;
    let not_before = time(tag, contents)?;
    let (tag, contents, _) = validity.next()?;
    let not_after = time(tag, contents)?;
    validity.done("has a malformed validity")?;
    Ok((not_before, not_after))
}

fn parse_key_usage(value: &[u8]) -> Result<KeyUsage, AuthError> {
    let mut d = Der(value);
    let bits = d.expect(BIT_STRING, "has a malformed key usage")?;
    d.done("has a malformed key usage")?;
    let first = match bits {
        [_unused] => 0,
        [_unused, first, ..] => *first,
        [] => return Err(bad("has a malformed key usage")),
    };
    // Bit 0 is the first byte's most significant bit.
    Ok(KeyUsage {
        digital_signature: first & 0x80 != 0,
        key_cert_sign: first & 0x04 != 0,
    })
}

fn parse_basic_constraints(value: &[u8]) -> Result<BasicConstraints, AuthError> {
    let mut d = Der(value);
    let mut c = Der(d.expect(SEQUENCE, "has malformed basic constraints")?);
    d.done("has malformed basic constraints")?;
    let ca = if c.peek() == Some(BOOLEAN) {
        c.expect(BOOLEAN, "has malformed basic constraints")? == [0xff]
    } else {
        false
    };
    let path_len = if c.peek() == Some(INTEGER) {
        match c.expect(INTEGER, "has malformed basic constraints")? {
            [n] if *n < 0x80 => Some(*n),
            // Historically refused over 255 (and negative ones are malformed).
            _ => return Err(bad("has a path length it can't read")),
        }
    } else {
        None
    };
    c.done("has malformed basic constraints")?;
    Ok(BasicConstraints { ca, path_len })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_unix_seconds() {
        assert_eq!(time(UTC_TIME, b"700101000000Z"), Ok(0));
        assert_eq!(time(UTC_TIME, b"491231235959Z"), Ok(2_524_607_999));
        assert_eq!(
            time(GENERALIZED_TIME, b"20340328173426Z"),
            Ok(2_027_180_066)
        );
        for bad_time in [
            &b"700101000000"[..],
            b"7001010000Z",
            b"701301000000Z",
            b"70010100000aZ",
        ] {
            assert!(time(UTC_TIME, bad_time).is_err(), "{bad_time:?}");
        }
        assert!(time(GENERALIZED_TIME, b"700101000000Z").is_err());
    }

    #[test]
    fn the_cast_roots_parse() {
        for (der, name) in [
            (super::super::CAST_ROOT_CA, &b"Cast Root CA"[..]),
            (super::super::EUREKA_ROOT_CA, b"Eureka Root CA"),
        ] {
            let cert = parse(der).expect("parses");
            assert_eq!(cert.issuer, cert.subject, "self-issued");
            assert!(cert.subject.windows(name.len()).any(|w| w == name));
            assert_eq!(cert.signed_with, SignatureAlgorithm::RsaPkcs1Sha1);
            assert!(cert.basic_constraints.is_some_and(|c| c.ca));
            assert!(!cert.unknown_critical);
        }
        let cast = parse(super::super::CAST_ROOT_CA).expect("parses");
        assert_eq!(
            cast.basic_constraints,
            Some(BasicConstraints {
                ca: true,
                path_len: Some(2)
            })
        );
        assert_eq!(
            cast.key_usage,
            Some(KeyUsage {
                digital_signature: false,
                key_cert_sign: true
            })
        );
        // Not After: Mar 28 17:34:26 2034 GMT.
        assert_eq!(cast.not_after, 2_027_180_066);
    }

    #[test]
    fn broken_der_is_refused_everywhere() {
        let der = super::super::CAST_ROOT_CA;
        for cut in 0..der.len() {
            assert!(parse(&der[..cut]).is_err(), "cut at {cut}");
        }
        let mut long = der.to_vec();
        long.push(0);
        assert!(parse(&long).is_err());
        // Flipping any one byte never panics.
        for i in 0..der.len() {
            let mut flipped = der.to_vec();
            flipped[i] ^= 0xff;
            let _ = parse(&flipped);
        }
    }
}
