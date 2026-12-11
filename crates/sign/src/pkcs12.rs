//! PKCS #12 digital ID files (RFC 7292): `.p12` / `.pfx`, as Acrobat, OpenSSL, macOS Keychain
//! and Windows export them.
//!
//! Reading supports PBES2 (PBKDF2 with HMAC-SHA-1/256/384/512; AES-128/192/256-CBC or
//! 3DES-CBC) and the legacy PKCS #12 PBE schemes (SHA-1 with 3DES or RC2), and checks the MAC.
//! Files that aren't clean DER still open: trailing whitespace, PEM armour or a bare
//! base64 body (#159).
//! Writing uses PBES2 AES-256-CBC with PBKDF2-HMAC-SHA-256 and an HMAC-SHA-256 MAC, OpenSSL 3's
//! algorithms, at [`WRITE_ROUNDS`] rather than OpenSSL's 2048. Opening stops at a fixed amount
//! of key-derivation work, whatever the file asks for.
//!
//! The envelope is read as BER, not DER: Windows writes `.p12` files with indefinite lengths and
//! the AuthenticatedSafe split into OCTET STRING segments, and nothing in the envelope is signed
//! over its own bytes. The certificates inside it are still read as strict DER, which is how they
//! were signed.

use std::borrow::Cow;

use base64::Engine as _;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, InnerIvInit, KeyIvInit};
use hmac::Mac;
use zeroize::Zeroizing;

use crate::SignError;
use crate::der::{self, Tlv, tag};
use crate::keys::{DigestAlg, PrivateKey};
use crate::x509::Certificate;

const DATA: &str = "1.2.840.113549.1.7.1";
const ENCRYPTED_DATA: &str = "1.2.840.113549.1.7.6";
const KEY_BAG: &str = "1.2.840.113549.1.12.10.1.1";
const SHROUDED_KEY_BAG: &str = "1.2.840.113549.1.12.10.1.2";
const CERT_BAG: &str = "1.2.840.113549.1.12.10.1.3";
const X509_CERT: &str = "1.2.840.113549.1.9.22.1";
const FRIENDLY_NAME: &str = "1.2.840.113549.1.9.20";
const LOCAL_KEY_ID: &str = "1.2.840.113549.1.9.21";
const PBES2: &str = "1.2.840.113549.1.5.13";
const PBKDF2: &str = "1.2.840.113549.1.5.12";
const HMAC_SHA1: &str = "1.2.840.113549.2.7";
const HMAC_SHA256: &str = "1.2.840.113549.2.9";
const HMAC_SHA384: &str = "1.2.840.113549.2.10";
const HMAC_SHA512: &str = "1.2.840.113549.2.11";
const AES128_CBC: &str = "2.16.840.1.101.3.4.1.2";
const AES192_CBC: &str = "2.16.840.1.101.3.4.1.22";
const AES256_CBC: &str = "2.16.840.1.101.3.4.1.42";
const DES_EDE3_CBC: &str = "1.2.840.113549.3.7";
const PBE_SHA_3DES: &str = "1.2.840.113549.1.12.1.3";
const PBE_SHA_2DES: &str = "1.2.840.113549.1.12.1.4";
const PBE_SHA_RC2_128: &str = "1.2.840.113549.1.12.1.5";
const PBE_SHA_RC2_40: &str = "1.2.840.113549.1.12.1.6";

/// Key-derivation rounds for new files: OWASP's figure for PBKDF2-HMAC-SHA-256. The MAC uses the
/// same count, because checking it alone tells whether a guessed password is right (#1847).
pub const WRITE_ROUNDS: u32 = 600_000;

/// The shortest password a new digital ID may have (NIST SP 800-63B). Opening an existing file
/// takes any password, so nobody is locked out of an ID made before this minimum.
pub const MIN_PASSWORD_CHARS: usize = 8;

/// The most key-derivation work one [`open`] does, in hash blocks summed over every derivation
/// in the file. The file names its own iteration counts, so without a budget a crafted file
/// hangs the caller on the password check (#1847). A file written by [`write`] needs about
/// 2 million; real files from other tools need far less.
const OPEN_BUDGET: u64 = 10_000_000;

/// What is left of [`OPEN_BUDGET`] while one file is opened.
struct Budget(u64);

impl Budget {
    /// Spend `rounds` iterations to derive `len` bytes with `alg`, and return them as the `u32`
    /// the derivation takes, or refuse the file if the budget runs out.
    fn spend(&mut self, alg: DigestAlg, rounds: u64, len: usize) -> Result<u32, SignError> {
        // Every derivation hashes at least once, and repeats the rounds for each output block.
        let blocks = len.div_ceil(alg.digest(&[]).len().max(1)).max(1) as u64;
        let cost = rounds.max(1).saturating_mul(blocks);
        match (self.0.checked_sub(cost), u32::try_from(rounds)) {
            (Some(left), Ok(rounds)) => {
                self.0 = left;
                Ok(rounds)
            }
            _ => {
                Err(SignError::Unsupported(format!("PKCS #12 files that need more than {OPEN_BUDGET} rounds of key derivation ({rounds} asked for)")))
            }
        }
    }
}

/// What a digital ID file holds: the signing key, its certificate and any others (issuers).
#[derive(Debug)]
pub struct DigitalId {
    pub key: PrivateKey,
    pub certificate: Certificate,
    /// The other certificates in the file (the chain), without the signer's.
    pub chain: Vec<Certificate>,
    pub friendly_name: Option<String>,
}

fn bad(what: &str) -> SignError {
    SignError::Malformed(format!("PKCS #12: {what}"))
}

/// The password as a BMPString with its terminating NUL (RFC 7292 Appendix B.1).
fn bmp(password: &str) -> Zeroizing<Vec<u8>> {
    let mut v = Zeroizing::new(password.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>());
    v.extend([0, 0]);
    v
}

/// The PKCS #12 key derivation function (RFC 7292 Appendix B.2).
fn pkcs12_kdf(alg: DigestAlg, password: &[u8], salt: &[u8], id: u8, iterations: u32, n: usize) -> Zeroizing<Vec<u8>> {
    // Callers only pass the SHA-1/SHA-2 digests PKCS #12 files use (`open` restricts the MAC digest).
    let (u, v) = match alg {
        DigestAlg::Sha1 => (20, 64),
        DigestAlg::Sha224 => (28, 64),
        DigestAlg::Sha256 => (32, 64),
        DigestAlg::Sha384 => (48, 128),
        DigestAlg::Sha512 => (64, 128),
        _ => return Zeroizing::new(Vec::new()),
    };
    let _ = u;
    let fill = |s: &[u8]| -> Zeroizing<Vec<u8>> {
        if s.is_empty() {
            return Zeroizing::new(Vec::new());
        }
        let len = v * s.len().div_ceil(v);
        Zeroizing::new(s.iter().cycle().take(len).copied().collect())
    };
    let d = vec![id; v];
    let mut i = Zeroizing::new([fill(salt).as_slice(), fill(password).as_slice()].concat());
    let mut out = Zeroizing::new(Vec::with_capacity(n));
    while out.len() < n {
        let mut a = Zeroizing::new(alg.digest(&[&d, &i]));
        for _ in 1..iterations.max(1) {
            a = Zeroizing::new(alg.digest(&[&a]));
        }
        let b = Zeroizing::new(a.iter().cycle().take(v).copied().collect::<Vec<u8>>());
        for chunk in i.chunks_mut(v) {
            // chunk = (chunk + b + 1) mod 2^(8v)
            let mut carry = 1u16;
            for k in (0..v).rev() {
                let s = chunk[k] as u16 + b[k] as u16 + carry;
                chunk[k] = s as u8;
                carry = s >> 8;
            }
        }
        out.extend_from_slice(&a);
    }
    out.truncate(n);
    out
}

#[derive(Clone, Copy)]
enum Cipher {
    Aes128,
    Aes192,
    Aes256,
    TripleDes,
    Rc2(usize),
}

impl Cipher {
    fn key_len(self) -> usize {
        match self {
            Cipher::Aes128 => 16,
            Cipher::Aes192 => 24,
            Cipher::Aes256 => 32,
            Cipher::TripleDes => 24,
            Cipher::Rc2(bits) => bits / 8,
        }
    }

    fn decrypt(self, key: &[u8], iv: &[u8], ct: &[u8]) -> Result<Zeroizing<Vec<u8>>, SignError> {
        let wrong = || SignError::WrongPassword;
        let r = match self {
            Cipher::Aes128 => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv).map_err(|_| wrong())?.decrypt_padded_vec::<Pkcs7>(ct),
            Cipher::Aes192 => cbc::Decryptor::<aes::Aes192>::new_from_slices(key, iv).map_err(|_| wrong())?.decrypt_padded_vec::<Pkcs7>(ct),
            Cipher::Aes256 => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv).map_err(|_| wrong())?.decrypt_padded_vec::<Pkcs7>(ct),
            Cipher::TripleDes => cbc::Decryptor::<des::TdesEde3>::new_from_slices(key, iv).map_err(|_| wrong())?.decrypt_padded_vec::<Pkcs7>(ct),
            Cipher::Rc2(bits) => {
                let c = rc2::Rc2::new_with_eff_key_len(key, bits);
                cbc::Decryptor::<rc2::Rc2>::inner_iv_slice_init(c, iv).map_err(|_| wrong())?.decrypt_padded_vec::<Pkcs7>(ct)
            }
        };
        r.map(Zeroizing::new).map_err(|_| wrong())
    }
}

fn hmac(alg: DigestAlg, key: &[u8], data: &[u8]) -> Result<Vec<u8>, SignError> {
    fn run<D: hmac::EagerHash>(key: &[u8], data: &[u8]) -> Result<Vec<u8>, SignError>
    where
        hmac::Hmac<D>: hmac::KeyInit + Mac,
    {
        // HMAC takes any key length, so this never fails in practice.
        let mut m = <hmac::Hmac<D> as hmac::KeyInit>::new_from_slice(key).map_err(|_| bad("MAC key"))?;
        m.update(data);
        Ok(m.finalize().into_bytes().to_vec())
    }
    match alg {
        DigestAlg::Sha1 => run::<sha1::Sha1>(key, data),
        DigestAlg::Sha224 => run::<sha2::Sha224>(key, data),
        DigestAlg::Sha256 => run::<sha2::Sha256>(key, data),
        DigestAlg::Sha384 => run::<sha2::Sha384>(key, data),
        DigestAlg::Sha512 => run::<sha2::Sha512>(key, data),
        other => Err(SignError::Unsupported(format!("{} in a PKCS #12 MAC", other.name()))),
    }
}

fn verify_hmac(alg: DigestAlg, key: &[u8], data: &[u8], expected: &[u8]) -> Result<(), SignError> {
    fn run<D: hmac::EagerHash>(key: &[u8], data: &[u8], expected: &[u8]) -> Result<(), SignError>
    where
        hmac::Hmac<D>: hmac::KeyInit + Mac,
    {
        // HMAC takes any key length, so this never fails in practice.
        let mut m = <hmac::Hmac<D> as hmac::KeyInit>::new_from_slice(key).map_err(|_| bad("MAC key"))?;
        m.update(data);
        m.verify_slice(expected).map_err(|_| SignError::WrongPassword)
    }
    match alg {
        DigestAlg::Sha1 => run::<sha1::Sha1>(key, data, expected),
        DigestAlg::Sha224 => run::<sha2::Sha224>(key, data, expected),
        DigestAlg::Sha256 => run::<sha2::Sha256>(key, data, expected),
        DigestAlg::Sha384 => run::<sha2::Sha384>(key, data, expected),
        DigestAlg::Sha512 => run::<sha2::Sha512>(key, data, expected),
        other => Err(SignError::Unsupported(format!("{} in a PKCS #12 MAC", other.name()))),
    }
}

fn pbkdf2(prf: DigestAlg, password: &[u8], salt: &[u8], rounds: u32, len: usize) -> Result<Zeroizing<Vec<u8>>, SignError> {
    let mut out = Zeroizing::new(vec![0u8; len]);
    match prf {
        DigestAlg::Sha1 => pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, salt, rounds, &mut out),
        DigestAlg::Sha224 => pbkdf2::pbkdf2_hmac::<sha2::Sha224>(password, salt, rounds, &mut out),
        DigestAlg::Sha256 => pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password, salt, rounds, &mut out),
        DigestAlg::Sha384 => pbkdf2::pbkdf2_hmac::<sha2::Sha384>(password, salt, rounds, &mut out),
        DigestAlg::Sha512 => pbkdf2::pbkdf2_hmac::<sha2::Sha512>(password, salt, rounds, &mut out),
        other => return Err(SignError::Unsupported(format!("PBKDF2 with {}", other.name()))),
    }
    Ok(out)
}

/// Decrypt `ct` with the password-based scheme `alg` (an AlgorithmIdentifier).
fn pbe_decrypt(alg: &Tlv<'_>, password: &str, ct: &[u8], budget: &mut Budget) -> Result<Zeroizing<Vec<u8>>, SignError> {
    let parts = alg.children()?;
    let o = parts.first().ok_or_else(|| bad("algorithm"))?.oid()?;
    let params = parts.get(1).ok_or_else(|| bad("algorithm parameters"))?;
    match o.as_str() {
        PBES2 => {
            let p = params.children()?;
            let [kdf, scheme] = p.as_slice() else { return Err(bad("PBES2 parameters")) };
            let kdf = kdf.children()?;
            if kdf.first().map(|o| o.oid()).transpose()?.as_deref() != Some(PBKDF2) {
                return Err(SignError::Unsupported("PBES2 key derivation other than PBKDF2".into()));
            }
            let kp = kdf.get(1).ok_or_else(|| bad("PBKDF2 parameters"))?.children()?;
            let salt = kp.first().ok_or_else(|| bad("salt"))?.octets("salt")?;
            let rounds = kp.get(1).ok_or_else(|| bad("iterations"))?.u64()?;
            let prf = match kp
                .iter()
                .skip(2)
                .find(|t| t.tag == tag::SEQUENCE)
                .and_then(|a| a.children().ok())
                .and_then(|a| a.first().and_then(|o| o.oid().ok()))
            {
                None => DigestAlg::Sha1,
                Some(o) => match o.as_str() {
                    HMAC_SHA1 => DigestAlg::Sha1,
                    HMAC_SHA256 => DigestAlg::Sha256,
                    HMAC_SHA384 => DigestAlg::Sha384,
                    HMAC_SHA512 => DigestAlg::Sha512,
                    other => return Err(SignError::Unsupported(format!("PBKDF2 PRF {other}"))),
                },
            };
            let sc = scheme.children()?;
            let cipher = match sc.first().map(|o| o.oid()).transpose()?.as_deref() {
                Some(AES128_CBC) => Cipher::Aes128,
                Some(AES192_CBC) => Cipher::Aes192,
                Some(AES256_CBC) => Cipher::Aes256,
                Some(DES_EDE3_CBC) => Cipher::TripleDes,
                other => return Err(SignError::Unsupported(format!("PBES2 cipher {}", other.unwrap_or("?")))),
            };
            let iv = sc.get(1).ok_or_else(|| bad("IV"))?.octets("IV")?;
            let rounds = budget.spend(prf, rounds, cipher.key_len())?;
            let key = pbkdf2(prf, password.as_bytes(), &salt, rounds, cipher.key_len())?;
            cipher.decrypt(&key, &iv, ct)
        }
        PBE_SHA_3DES | PBE_SHA_2DES | PBE_SHA_RC2_128 | PBE_SHA_RC2_40 => {
            let p = params.children()?;
            let salt = p.first().ok_or_else(|| bad("salt"))?.octets("salt")?;
            let rounds = p.get(1).ok_or_else(|| bad("iterations"))?.u64()?;
            let (cipher, key_len, iv_len) = match o.as_str() {
                PBE_SHA_3DES => (Cipher::TripleDes, 24, 8),
                PBE_SHA_2DES => (Cipher::TripleDes, 16, 8),
                PBE_SHA_RC2_128 => (Cipher::Rc2(128), 16, 8),
                _ => (Cipher::Rc2(40), 5, 8),
            };
            let pw = bmp(password);
            // Two derivations from the same count: the key, then the IV.
            let rounds = budget.spend(DigestAlg::Sha1, rounds, key_len)?;
            budget.spend(DigestAlg::Sha1, u64::from(rounds), iv_len)?;
            let mut key = pkcs12_kdf(DigestAlg::Sha1, &pw, &salt, 1, rounds, key_len);
            if key.len() == 16 && matches!(cipher, Cipher::TripleDes) {
                // Two-key 3DES: K1 K2 K1.
                key.extend_from_within(..8);
            }
            let iv = pkcs12_kdf(DigestAlg::Sha1, &pw, &salt, 2, rounds, iv_len);
            cipher.decrypt(&key, &iv, ct)
        }
        other => Err(SignError::Unsupported(format!("PKCS #12 encryption {other}"))),
    }
}

struct Bag {
    kind: BagKind,
    local_key_id: Option<Vec<u8>>,
    friendly_name: Option<String>,
}

enum BagKind {
    Key(Zeroizing<Vec<u8>>),
    Cert(Vec<u8>),
}

fn bags(safe_contents: &[u8], password: &str, out: &mut Vec<Bag>, budget: &mut Budget) -> Result<(), SignError> {
    for bag in Tlv::parse_all_ber(safe_contents)?.children()? {
        let f = bag.children()?;
        let Some(id) = f.first().and_then(|o| o.oid().ok()) else { continue };
        let Some(value) = f.get(1).filter(|v| v.tag == tag::ctx(0)).and_then(|v| v.inner().ok()) else { continue };
        let (mut local_key_id, mut friendly_name) = (None, None);
        if let Some(attrs) = f.get(2) {
            for a in attrs.children()? {
                let p = a.children()?;
                let v = p.get(1).and_then(|s| s.children().ok()).and_then(|s| s.into_iter().next());
                match (p.first().and_then(|o| o.oid().ok()).as_deref(), v) {
                    (Some(LOCAL_KEY_ID), Some(v)) => local_key_id = v.octets("local key id").ok().map(Cow::into_owned),
                    (Some(FRIENDLY_NAME), Some(v)) => friendly_name = v.text(),
                    _ => {}
                }
            }
        }
        let kind = match id.as_str() {
            KEY_BAG => BagKind::Key(Zeroizing::new(value.raw.to_vec())),
            SHROUDED_KEY_BAG => {
                let p = value.children()?;
                let [alg, data] = p.as_slice() else { return Err(bad("EncryptedPrivateKeyInfo")) };
                BagKind::Key(pbe_decrypt(alg, password, &data.octets("encrypted private key")?, budget)?)
            }
            CERT_BAG => {
                let p = value.children()?;
                if p.first().and_then(|o| o.oid().ok()).as_deref() != Some(X509_CERT) {
                    continue;
                }
                let Some(c) = p.get(1).and_then(|c| c.inner().ok()).and_then(|c| c.octets("certificate").ok()) else { continue };
                BagKind::Cert(c.into_owned())
            }
            _ => continue,
        };
        out.push(Bag { kind, local_key_id, friendly_name });
    }
    Ok(())
}

fn normalize(bytes: &[u8]) -> Result<Cow<'_, [u8]>, SignError> {
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
    let end = bytes.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(0, |i| i + 1);
    let trimmed = bytes.get(start..end).unwrap_or(b""); // hostile input: no slicing by hand

    // 1. A DER file starts with a SEQUENCE tag: borrow, no work.
    if trimmed.first() == Some(&0x30) {
        return Ok(Cow::Borrowed(trimmed));
    }
    // 2. PEM armor: base64 body between the BEGIN/END lines.
    if trimmed.starts_with(b"-----BEGIN") {
        let body = pem_body(trimmed)?;
        return Ok(Cow::Owned(decode_base64(body)?));
    }
    // 3. Raw base64 text, armour or not (a real DER PFX always contains bytes
    //    outside the base64 alphabet, so this can't swallow a valid file).
    if trimmed.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/' || *b == b'=' || b.is_ascii_whitespace()) {
        return Ok(Cow::Owned(decode_base64(trimmed)?));
    }
    // 4. Not recognisable: hand the bytes to Tlv::parse_all for a clear error.
    Ok(Cow::Borrowed(trimmed))
}

fn decode_base64(input: &[u8]) -> Result<Vec<u8>, SignError> {
    let compact: Vec<u8> = input.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(&compact).map_err(|e| SignError::Malformed(format!("PKCS #12: base64: {e}")))
}

/// The base64 lines between "-----BEGIN …-----" and "-----END …-----".
fn pem_body(pem: &[u8]) -> Result<&[u8], SignError> {
    let text = std::str::from_utf8(pem).map_err(|_| bad("PEM file is not valid text"))?;
    let begin = text.find("-----BEGIN ").ok_or_else(|| bad("PEM file has no BEGIN marker"))?;
    let body_start = text[begin..].find('\n').map_or(text.len(), |i| begin + i + 1);
    let body_end = text.find("-----END ").filter(|end| *end >= body_start).ok_or_else(|| bad("PEM file has no END marker"))?;
    let body = text.as_bytes().get(body_start..body_end).ok_or_else(|| bad("PEM body"))?;
    if !body.iter().any(|b| !b.is_ascii_whitespace()) {
        return Err(bad("PEM file has an empty body"));
    }
    Ok(body)
}

/// Open a `.p12` / `.pfx` file. A wrong password is [`SignError::WrongPassword`].
pub fn open(bytes: &[u8], password: &str) -> Result<DigitalId, SignError> {
    let der = normalize(bytes)?;
    let pfx = Tlv::parse_all_ber(&der)
        .map_err(|e| match e {
            // Keep "not a PKCS #12 file" but carry the exact reason through.
            SignError::Malformed(why) => bad(&format!("not a PKCS #12 file: {why}")),
            e => e,
        })?
        .children()?;
    let auth_safe = pfx.get(1).ok_or_else(|| bad("authSafe"))?.children()?;
    if auth_safe.first().map(|o| o.oid()).transpose()?.as_deref() != Some(DATA) {
        return Err(SignError::Unsupported("public-key protected PKCS #12 files".into()));
    }
    let content = auth_safe.get(1).ok_or_else(|| bad("authSafe content"))?.inner()?.octets("authSafe")?;
    let mut budget = Budget(OPEN_BUDGET);
    // The MAC proves the password before anything is decrypted. It covers the contents of that
    // OCTET STRING — the segments joined, if the file is segmented, which is what wrote them.
    if let Some(mac) = pfx.get(2) {
        let m = mac.children()?;
        let digest_info = m.first().ok_or_else(|| bad("MacData"))?.children()?;
        let alg = digest_info.first().ok_or_else(|| bad("MAC algorithm"))?.children()?;
        let alg_oid = alg.first().ok_or_else(|| bad("MAC algorithm"))?.oid()?;
        let alg = DigestAlg::from_oid(&alg_oid)
            .filter(|d| matches!(d, DigestAlg::Sha1 | DigestAlg::Sha224 | DigestAlg::Sha256 | DigestAlg::Sha384 | DigestAlg::Sha512))
            .ok_or_else(|| SignError::Unsupported(format!("MAC digest {alg_oid}")))?;
        let expected = digest_info.get(1).ok_or_else(|| bad("MAC"))?.octets("MAC")?;
        let salt = m.get(1).ok_or_else(|| bad("MAC salt"))?.octets("MAC salt")?;
        let iterations = m.get(2).map(|i| i.u64()).transpose()?.unwrap_or(1);
        let key_len = alg.digest(&[]).len();
        let iterations = budget.spend(alg, iterations, key_len)?;
        let key = pkcs12_kdf(alg, &bmp(password), &salt, 3, iterations, key_len);
        verify_hmac(alg, &key, &content, &expected)?;
    }
    let mut all = Vec::new();
    for ci in Tlv::parse_all_ber(&content)?.children()? {
        let p = ci.children()?;
        let kind = p.first().ok_or_else(|| bad("ContentInfo"))?.oid()?;
        let body = p.get(1).ok_or_else(|| bad("ContentInfo content"))?.inner()?;
        match kind.as_str() {
            DATA => bags(&body.octets("SafeContents")?, password, &mut all, &mut budget)?,
            ENCRYPTED_DATA => {
                let ed = body.children()?;
                let eci = ed.get(1).ok_or_else(|| bad("EncryptedContentInfo"))?.children()?;
                let alg = eci.get(1).ok_or_else(|| bad("content encryption algorithm"))?;
                let ct: Cow<'_, [u8]> = match eci.get(2) {
                    Some(t) if t.tag == tag::ctx_prim(0) => Cow::Borrowed(t.value),
                    // Constructed form: the OCTET STRING segments, joined.
                    Some(t) if t.tag == tag::ctx(0) => {
                        let mut v = Vec::with_capacity(t.value.len());
                        for s in t.children()? {
                            v.extend_from_slice(&s.octets("encryptedContent")?);
                        }
                        Cow::Owned(v)
                    }
                    _ => return Err(bad("encryptedContent")),
                };
                let plain = pbe_decrypt(alg, password, &ct, &mut budget)?;
                bags(&plain, password, &mut all, &mut budget)?;
            }
            _ => {}
        }
    }
    let (key_bag, pkcs8) = all
        .iter()
        .find_map(|b| match &b.kind {
            BagKind::Key(k) => Some((b, k)),
            _ => None,
        })
        .ok_or_else(|| bad("no private key"))?;
    let key = PrivateKey::from_pkcs8(pkcs8)?;
    let certs: Vec<(Certificate, &Bag)> = all
        .iter()
        .filter_map(|b| match &b.kind {
            BagKind::Cert(c) => Certificate::parse(c).ok().map(|c| (c, b)),
            _ => None,
        })
        .collect();
    // The signer's certificate: the same local key id, else the one with the key's public key.
    let idx = certs
        .iter()
        .position(|(_, b)| key_bag.local_key_id.is_some() && b.local_key_id == key_bag.local_key_id)
        .or_else(|| certs.iter().position(|(c, _)| &c.public_key == key.public_key()))
        .ok_or_else(|| bad("no certificate for the private key"))?;
    let friendly_name = key_bag.friendly_name.clone().or_else(|| certs[idx].1.friendly_name.clone());
    let mut certs: Vec<Certificate> = certs.into_iter().map(|(c, _)| c).collect();
    let certificate = certs.remove(idx);
    if &certificate.public_key != key.public_key() {
        return Err(bad("the certificate does not match the private key"));
    }
    Ok(DigitalId { key, certificate, chain: certs, friendly_name })
}

fn random(n: usize) -> Result<Vec<u8>, SignError> {
    let mut v = vec![0u8; n];
    getrandom::fill(&mut v).map_err(|e| SignError::Crypto(format!("no randomness: {e}")))?;
    Ok(v)
}

/// Write a digital ID as a `.p12` protected by `password`.
pub fn write(id: &DigitalId, password: &str) -> Result<Vec<u8>, SignError> {
    let encrypt = |plain: &[u8]| -> Result<Vec<u8>, SignError> {
        let (salt, iv) = (random(16)?, random(16)?);
        let key = pbkdf2(DigestAlg::Sha256, password.as_bytes(), &salt, WRITE_ROUNDS, 32)?;
        let ct = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)
            .map_err(|_| SignError::Crypto("AES".into()))?
            .encrypt_padded_vec::<Pkcs7>(plain);
        let kdf = der::seq(&[
            &der::oid(PBKDF2),
            &der::seq(&[&der::octets(&salt), &der::int(WRITE_ROUNDS as u64), &der::seq(&[&der::oid(HMAC_SHA256), &der::null()])]),
        ]);
        let alg = der::seq(&[&der::oid(PBES2), &der::seq(&[&kdf, &der::seq(&[&der::oid(AES256_CBC), &der::octets(&iv)])])]);
        Ok(der::seq(&[&alg, &der::octets(&ct)]))
    };
    let local_id = DigestAlg::Sha1.digest(&[&id.certificate.raw]);
    let mut attrs: Vec<Vec<u8>> = vec![der::seq(&[&der::oid(LOCAL_KEY_ID), &der::set_of(&[&der::octets(&local_id)])])];
    if let Some(n) = &id.friendly_name {
        let v: Vec<u8> = n.encode_utf16().flat_map(u16::to_be_bytes).collect();
        attrs.push(der::seq(&[&der::oid(FRIENDLY_NAME), &der::set_of(&[&der::tlv(tag::BMP_STRING, &v)])]));
    }
    let attr_refs: Vec<&[u8]> = attrs.iter().map(Vec::as_slice).collect();
    let attr_set = der::set_of(&attr_refs);
    let cert_bag = |c: &Certificate, with_attrs: bool| {
        let value = der::explicit(0, &der::seq(&[&der::oid(X509_CERT), &der::explicit(0, &der::octets(&c.raw))]));
        if with_attrs { der::seq(&[&der::oid(CERT_BAG), &value, &attr_set]) } else { der::seq(&[&der::oid(CERT_BAG), &value]) }
    };
    let mut cert_bags = vec![cert_bag(&id.certificate, true)];
    cert_bags.extend(id.chain.iter().map(|c| cert_bag(c, false)));
    let certs_plain = der::seq(&cert_bags.iter().map(Vec::as_slice).collect::<Vec<_>>());
    let enc_certs = encrypt(&certs_plain)?;
    // EncryptedData: version 0, EncryptedContentInfo { data, algorithm, [0] IMPLICIT ct }.
    let enc_parts = Tlv::parse_all(&enc_certs)?.children()?;
    let eci = der::seq(&[&der::oid(DATA), enc_parts[0].raw, &der::tlv(tag::ctx_prim(0), enc_parts[1].value)]);
    let encrypted_data = der::seq(&[&der::int(0), &eci]);
    let ci_certs = der::seq(&[&der::oid(ENCRYPTED_DATA), &der::explicit(0, &encrypted_data)]);
    let key_bag = der::seq(&[&der::oid(SHROUDED_KEY_BAG), &der::explicit(0, &encrypt(id.key.pkcs8())?), &attr_set]);
    let ci_key = der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[&key_bag])))]);
    let auth_safe = der::seq(&[&ci_certs, &ci_key]);
    let salt = random(16)?;
    let mac_key = pkcs12_kdf(DigestAlg::Sha256, &bmp(password), &salt, 3, WRITE_ROUNDS, 32);
    let mac = hmac(DigestAlg::Sha256, &mac_key, &auth_safe)?;
    let mac_data = der::seq(&[&der::seq(&[&DigestAlg::Sha256.algorithm(), &der::octets(&mac)]), &der::octets(&salt), &der::int(WRITE_ROUNDS as u64)]);
    Ok(der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&auth_safe))]), &mac_data]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_budget_covers_every_derivation_in_a_file() {
        let mut budget = Budget(OPEN_BUDGET);
        // What a file from `write` needs: the MAC and two PBKDF2 derivations.
        for _ in 0..3 {
            assert_eq!(budget.spend(DigestAlg::Sha256, WRITE_ROUNDS.into(), 32).ok(), Some(WRITE_ROUNDS));
        }
        // Six million rounds fit once, but not twice.
        assert!(budget.spend(DigestAlg::Sha256, 6_000_000, 32).is_ok());
        assert!(budget.spend(DigestAlg::Sha256, 6_000_000, 32).is_err());
        // Each output block repeats the rounds: 24 bytes of SHA-1 are two blocks.
        let mut budget = Budget(OPEN_BUDGET);
        assert!(budget.spend(DigestAlg::Sha1, 6_000_000, 24).is_err());
        // Zero rounds still hashes once.
        assert_eq!(budget.spend(DigestAlg::Sha1, 0, 20).ok(), Some(0));
        assert_eq!(budget.0, OPEN_BUDGET - 1);
    }

    #[test]
    fn key_and_kdf_buffers_are_zeroizing() {
        let key = PrivateKey::generate_p256().unwrap();
        let _: &Zeroizing<Vec<u8>> = &key.pkcs8;
        let pw: Zeroizing<Vec<u8>> = bmp("secret12");
        assert_eq!(&*pw, &[0, b's', 0, b'e', 0, b'c', 0, b'r', 0, b'e', 0, b't', 0, b'1', 0, b'2', 0, 0]);
        let kdf: Zeroizing<Vec<u8>> = pkcs12_kdf(DigestAlg::Sha256, &pw, &[1, 2, 3, 4], 1, 1, 32);
        assert_eq!(kdf.len(), 32);
        let derived: Zeroizing<Vec<u8>> = pbkdf2(DigestAlg::Sha256, b"secret12", &[1, 2, 3, 4], 1, 32).unwrap();
        assert_eq!(derived.len(), 32);
    }

    #[test]
    fn verify_hmac_checks_mac_in_constant_time() {
        let key = b"test-pkcs12-mac-key";
        let data = b"authenticated-safe-bytes";
        for alg in [DigestAlg::Sha1, DigestAlg::Sha224, DigestAlg::Sha256, DigestAlg::Sha384, DigestAlg::Sha512] {
            let mac = hmac(alg, key, data).unwrap();
            assert!(verify_hmac(alg, key, data, &mac).is_ok());

            let mut flipped = mac.clone();
            flipped[0] ^= 1;
            assert!(matches!(verify_hmac(alg, key, data, &flipped), Err(SignError::WrongPassword)));

            assert!(matches!(verify_hmac(alg, key, data, &mac[..mac.len() - 1]), Err(SignError::WrongPassword)));
        }
        assert!(matches!(verify_hmac(DigestAlg::Sha3_256, key, data, &[]), Err(SignError::Unsupported(_))));
    }

    fn dyn_bytes(seed: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| std::hint::black_box(seed).wrapping_add(i as u8)).collect()
    }

    fn dyn_text(bytes: &[u8]) -> String {
        bytes.iter().map(|&b| char::from(std::hint::black_box(b))).collect()
    }

    fn encrypt_cipher(cipher: Cipher, key: &[u8], iv: &[u8], plain: &[u8]) -> Vec<u8> {
        match cipher {
            Cipher::Aes128 => cbc::Encryptor::<aes::Aes128>::new_from_slices(key, iv).expect("aes128").encrypt_padded_vec::<Pkcs7>(plain),
            Cipher::Aes192 => cbc::Encryptor::<aes::Aes192>::new_from_slices(key, iv).expect("aes192").encrypt_padded_vec::<Pkcs7>(plain),
            Cipher::Aes256 => cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv).expect("aes256").encrypt_padded_vec::<Pkcs7>(plain),
            Cipher::TripleDes => cbc::Encryptor::<des::TdesEde3>::new_from_slices(key, iv).expect("3des").encrypt_padded_vec::<Pkcs7>(plain),
            Cipher::Rc2(bits) => {
                let c = rc2::Rc2::new_with_eff_key_len(key, bits);
                cbc::Encryptor::<rc2::Rc2>::inner_iv_slice_init(c, iv).expect("rc2").encrypt_padded_vec::<Pkcs7>(plain)
            }
        }
    }

    fn test_pbes2_alg(kdf_oid: &str, prf: Option<&str>, cipher_oid: &str, salt: &[u8], iv: &[u8]) -> Vec<u8> {
        let mut kp = vec![der::octets(salt), der::int(1)];
        if let Some(p) = prf {
            kp.push(der::seq(&[&der::oid(p), &der::null()]));
        }
        let kp_refs: Vec<&[u8]> = kp.iter().map(Vec::as_slice).collect();
        let kdf = der::seq(&[&der::oid(kdf_oid), &der::seq(&kp_refs)]);
        let scheme = der::seq(&[&der::oid(cipher_oid), &der::octets(iv)]);
        der::seq(&[&der::oid(PBES2), &der::seq(&[&kdf, &scheme])])
    }

    #[test]
    fn kdf_cipher_and_pbe_decrypt_known_answers_and_errors() -> Result<(), SignError> {
        let pw = dyn_text(&[0x70, 0x77]);
        let salt2 = dyn_bytes(1, 2);
        let salt8 = dyn_bytes(1, 8);

        // pkcs12_kdf across SHA-224/384/512, unsupported digest, and empty salt.
        for alg in [DigestAlg::Sha224, DigestAlg::Sha384, DigestAlg::Sha512] {
            assert_eq!(pkcs12_kdf(alg, pw.as_bytes(), &salt2, 1, 1, 16).len(), 16);
        }
        assert!(pkcs12_kdf(DigestAlg::Sha3_256, pw.as_bytes(), &salt2[..1], 1, 1, 16).is_empty());
        assert_eq!(pkcs12_kdf(DigestAlg::Sha256, pw.as_bytes(), &[], 1, 1, 16).len(), 16);

        // Known-answer PBKDF2-HMAC derivation vectors (RFC 6070 / SHA-2 equivalents, c=1, dkLen=20).
        let kat_pw: Vec<u8> = [0x70u8, 0x61, 0x73, 0x73, 0x77, 0x6f, 0x72, 0x64].into_iter().map(std::hint::black_box).collect();
        let kat_salt: Vec<u8> = [0x73u8, 0x61, 0x6c, 0x74].into_iter().map(std::hint::black_box).collect();
        let pbkdf2_kats: [(DigestAlg, [u8; 20]); 5] = [
            (
                DigestAlg::Sha1,
                [0x0c, 0x60, 0xc8, 0x0f, 0x96, 0x1f, 0x0e, 0x71, 0xf3, 0xa9, 0xb5, 0x24, 0xaf, 0x60, 0x12, 0x06, 0x2f, 0xe0, 0x37, 0xa6],
            ),
            (
                DigestAlg::Sha224,
                [0x3c, 0x19, 0x8c, 0xbd, 0xb9, 0x46, 0x4b, 0x78, 0x57, 0x96, 0x6b, 0xd0, 0x5b, 0x7b, 0xc9, 0x2b, 0xc1, 0xcc, 0x4e, 0x6e],
            ),
            (
                DigestAlg::Sha256,
                [0x12, 0x0f, 0xb6, 0xcf, 0xfc, 0xf8, 0xb3, 0x2c, 0x43, 0xe7, 0x22, 0x52, 0x56, 0xc4, 0xf8, 0x37, 0xa8, 0x65, 0x48, 0xc9],
            ),
            (
                DigestAlg::Sha384,
                [0xc0, 0xe1, 0x4f, 0x06, 0xe4, 0x9e, 0x32, 0xd7, 0x3f, 0x9f, 0x52, 0xdd, 0xf1, 0xd0, 0xc5, 0xc7, 0x19, 0x16, 0x09, 0x23],
            ),
            (
                DigestAlg::Sha512,
                [0x86, 0x7f, 0x70, 0xcf, 0x1a, 0xde, 0x02, 0xcf, 0xf3, 0x75, 0x25, 0x99, 0xa3, 0xa5, 0x3d, 0xc4, 0xaf, 0x34, 0xc7, 0xa6],
            ),
        ];
        for (prf, expected) in pbkdf2_kats {
            assert_eq!(&*pbkdf2(prf, &kat_pw, &kat_salt, 1, 20)?, &expected);
        }

        // Cipher key_len and valid AES-192 round-trip.
        assert_eq!(Cipher::Aes192.key_len(), 24);
        assert_eq!(Cipher::TripleDes.key_len(), 24);
        assert_eq!(Cipher::Rc2(40).key_len(), 5);
        let plain = b"known-pkcs12-plaintext";
        let key24 = dyn_bytes(11, 24);
        let iv16 = dyn_bytes(21, 16);
        let iv8 = dyn_bytes(31, 8);
        let aes192_ct = encrypt_cipher(Cipher::Aes192, &key24, &iv16, plain);
        assert_eq!(&*Cipher::Aes192.decrypt(&key24, &iv16, &aes192_ct)?, plain);

        // Valid encrypted fixtures across supported PBES2 PRFs and ciphers.
        let mut budget = Budget(OPEN_BUDGET);
        let pbes2_cases = [
            (None, DigestAlg::Sha1, AES128_CBC, Cipher::Aes128, iv16.as_slice()),
            (Some(HMAC_SHA1), DigestAlg::Sha1, AES128_CBC, Cipher::Aes128, iv16.as_slice()),
            (Some(HMAC_SHA256), DigestAlg::Sha256, AES256_CBC, Cipher::Aes256, iv16.as_slice()),
            (Some(HMAC_SHA384), DigestAlg::Sha384, AES192_CBC, Cipher::Aes192, iv16.as_slice()),
            (Some(HMAC_SHA512), DigestAlg::Sha512, DES_EDE3_CBC, Cipher::TripleDes, iv8.as_slice()),
        ];
        for (prf_oid, prf_alg, cipher_oid, cipher, iv) in pbes2_cases {
            let key = pbkdf2(prf_alg, pw.as_bytes(), &salt8, 1, cipher.key_len())?;
            let ct = encrypt_cipher(cipher, &key, iv, plain);
            let alg = test_pbes2_alg(PBKDF2, prf_oid, cipher_oid, &salt8, iv);
            assert_eq!(&*pbe_decrypt(&Tlv::parse_all(&alg)?, &pw, &ct, &mut budget)?, plain);
        }

        // Valid encrypted fixtures for legacy PKCS #12 PBE (2-key 3DES and RC2-128).
        for (pbe_oid, cipher, key_len) in [(PBE_SHA_2DES, Cipher::TripleDes, 16), (PBE_SHA_RC2_128, Cipher::Rc2(128), 16)] {
            let bmp_pw = bmp(&pw);
            let mut key = pkcs12_kdf(DigestAlg::Sha1, &bmp_pw, &salt8, 1, 1, key_len);
            if key.len() == 16 && matches!(cipher, Cipher::TripleDes) {
                key.extend_from_within(..8);
            }
            let iv = pkcs12_kdf(DigestAlg::Sha1, &bmp_pw, &salt8, 2, 1, 8);
            let ct = encrypt_cipher(cipher, &key, &iv, plain);
            let alg = der::seq(&[&der::oid(pbe_oid), &der::seq(&[&der::octets(&salt8), &der::int(1)])]);
            assert_eq!(&*pbe_decrypt(&Tlv::parse_all(&alg)?, &pw, &ct, &mut budget)?, plain);
        }
        Ok(())
    }

    #[test]
    fn kdf_cipher_and_pbe_decrypt_error_classifications() -> Result<(), SignError> {
        let pw = dyn_text(&[0x70, 0x77]);
        let salt8 = dyn_bytes(1, 8);
        let kat_pw: Vec<u8> = [0x70u8, 0x61, 0x73, 0x73, 0x77, 0x6f, 0x72, 0x64].into_iter().map(std::hint::black_box).collect();
        let kat_salt: Vec<u8> = [0x73u8, 0x61, 0x6c, 0x74].into_iter().map(std::hint::black_box).collect();
        let key24 = dyn_bytes(11, 24);
        let iv16 = dyn_bytes(21, 16);
        let mut budget = Budget(OPEN_BUDGET);
        let mut corrupted = encrypt_cipher(Cipher::Aes192, &key24, &iv16, b"known-pkcs12-plaintext");
        *corrupted.last_mut().expect("non-empty ct") ^= 0x01;
        assert!(matches!(Cipher::Aes192.decrypt(&key24, &iv16, &corrupted), Err(SignError::WrongPassword)));
        assert!(matches!(hmac(DigestAlg::Sha3_256, &key24, b"d"), Err(SignError::Unsupported(_))));
        assert!(matches!(pbkdf2(DigestAlg::Sha3_256, &kat_pw, &kat_salt, 1, 16), Err(SignError::Unsupported(_))));
        assert!(matches!(
            pbe_decrypt(&Tlv::parse_all(&test_pbes2_alg("1.2.3.4", None, AES128_CBC, &salt8, &iv16))?, &pw, &corrupted, &mut budget),
            Err(SignError::Unsupported(_))
        ));
        assert!(matches!(
            pbe_decrypt(&Tlv::parse_all(&test_pbes2_alg(PBKDF2, Some("1.2.3.4"), AES128_CBC, &salt8, &iv16))?, &pw, &corrupted, &mut budget),
            Err(SignError::Unsupported(_))
        ));
        assert!(matches!(
            pbe_decrypt(&Tlv::parse_all(&test_pbes2_alg(PBKDF2, None, "1.2.3.4", &salt8, &iv16))?, &pw, &corrupted, &mut budget),
            Err(SignError::Unsupported(_))
        ));
        let valid_alg = test_pbes2_alg(PBKDF2, None, AES128_CBC, &salt8, &iv16);
        assert!(matches!(pbe_decrypt(&Tlv::parse_all(&valid_alg)?, &pw, &corrupted, &mut budget), Err(SignError::WrongPassword)));
        let unknown_pbe = der::seq(&[&der::oid("1.2.3.4"), &der::null()]);
        assert!(matches!(pbe_decrypt(&Tlv::parse_all(&unknown_pbe)?, &pw, &corrupted, &mut budget), Err(SignError::Unsupported(_))));
        Ok(())
    }

    #[test]
    fn bags_pem_and_open_edge_cases() -> Result<(), SignError> {
        let fixture_pw = dyn_text(&[0x74, 0x65, 0x73, 0x74]);
        let pw = dyn_text(&[0x70, 0x77]);
        let empty_pw = dyn_text(&[]);
        let salt8 = dyn_bytes(1, 8);
        let iv16 = dyn_bytes(2, 16);
        let p12 = open(include_bytes!("../tests/data/ec-p256.p12"), &fixture_pw)?;
        let other = open(include_bytes!("../tests/data/rsa-aes.p12"), &fixture_pw)?;
        let mut budget = Budget(OPEN_BUDGET);

        // bags: KEY_BAG, unknown attr OID, non-X509 CERT_BAG, unknown bag OID.
        let unknown_attr = der::set_of(&[&der::seq(&[&der::oid("1.2.3.4"), &der::set_of(&[&der::octets(&[1])])])]);
        let key_bag = der::seq(&[&der::oid(KEY_BAG), &der::explicit(0, p12.key.pkcs8()), &unknown_attr]);
        let non_x509_cert =
            der::seq(&[&der::oid(CERT_BAG), &der::explicit(0, &der::seq(&[&der::oid("1.2.3.4"), &der::explicit(0, &der::octets(&[1]))]))]);
        let unknown_bag = der::seq(&[&der::oid("1.2.3.4"), &der::explicit(0, &der::int(1))]);
        let mut out = Vec::new();
        bags(&der::seq(&[&key_bag, &non_x509_cert, &unknown_bag]), &pw, &mut out, &mut budget)?;
        assert_eq!(out.len(), 1);

        // pem_body with empty body.
        assert!(pem_body(b"-----BEGIN PKCS12-----\n   \n-----END PKCS12-----").is_err());

        // open: non-DATA authSafe, unsupported MAC digest, constructed [0] encryptedContent, missing encryptedContent, unknown ContentInfo.
        let non_data_pfx = der::seq(&[&der::int(3), &der::seq(&[&der::oid("1.2.3.4"), &der::explicit(0, &der::octets(&[]))])]);
        assert!(matches!(open(&non_data_pfx, &pw), Err(SignError::Unsupported(_))));

        let bad_mac = der::seq(&[&der::seq(&[&DigestAlg::Sha3_256.algorithm(), &der::octets(&dyn_bytes(4, 32))]), &der::octets(&salt8)]);
        let bad_mac_pfx = der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[])))]), &bad_mac]);
        assert!(matches!(open(&bad_mac_pfx, &pw), Err(SignError::Unsupported(_))));

        // EncryptedData with constructed [0] OCTET STRING segments (valid empty SafeContents -> Malformed "no private key", covering lines 452-457).
        let enc_alg = test_pbes2_alg(PBKDF2, None, AES128_CBC, &salt8, &iv16);
        let seg_key = pbkdf2(DigestAlg::Sha1, pw.as_bytes(), &salt8, 1, 16).unwrap();
        let seg_ct_raw = encrypt_cipher(Cipher::Aes128, &seg_key, &iv16, &der::seq(&[]));
        let seg_mid = seg_ct_raw.len() / 2;
        let seg_ct = der::tlv(tag::ctx(0), &[der::octets(&seg_ct_raw[..seg_mid]), der::octets(&seg_ct_raw[seg_mid..])].concat());
        let ed_seg = der::seq(&[&der::int(0), &der::seq(&[&der::oid(DATA), &enc_alg, &seg_ct])]);
        let ci_seg = der::seq(&[&der::oid(ENCRYPTED_DATA), &der::explicit(0, &ed_seg)]);
        let pfx_seg = der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[&ci_seg])))])]);
        assert!(matches!(open(&pfx_seg, &pw), Err(SignError::Malformed(_))));

        // EncryptedData missing encryptedContent -> Malformed.
        let ed_missing = der::seq(&[&der::int(0), &der::seq(&[&der::oid(DATA), &enc_alg])]);
        let ci_missing = der::seq(&[&der::oid(ENCRYPTED_DATA), &der::explicit(0, &ed_missing)]);
        let pfx_missing = der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[&ci_missing])))])]);
        assert!(matches!(open(&pfx_missing, &pw), Err(SignError::Malformed(_))));

        // Unknown ContentInfo + no private key -> Malformed("no private key").
        let ci_unknown = der::seq(&[&der::oid("1.2.3.4"), &der::explicit(0, &der::octets(&[]))]);
        let pfx_nokey = der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[&ci_unknown])))])]);
        assert!(matches!(open(&pfx_nokey, &pw), Err(SignError::Malformed(_))));

        // Key bag without local_key_id: matched by public key, missing cert error, and mismatched cert with same local_key_id.
        let cert_bag_plain = |c: &Certificate, attrs: Option<&[u8]>| {
            let val = der::explicit(0, &der::seq(&[&der::oid(X509_CERT), &der::explicit(0, &der::octets(&c.raw))]));
            match attrs {
                Some(a) => der::seq(&[&der::oid(CERT_BAG), &val, a]),
                None => der::seq(&[&der::oid(CERT_BAG), &val]),
            }
        };
        let wrap_bags = |bags_der: &[&[u8]]| {
            let ci = der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(bags_der)))]);
            der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[&ci])))])])
        };
        let pfx_by_pub = wrap_bags(&[&key_bag, &cert_bag_plain(&p12.certificate, None)]);
        assert_eq!(open(&pfx_by_pub, &empty_pw)?.certificate, p12.certificate);
        let pfx_no_cert = wrap_bags(&[&key_bag]);
        assert!(matches!(open(&pfx_no_cert, &empty_pw), Err(SignError::Malformed(_))));
        let lkid = der::set_of(&[&der::seq(&[&der::oid(LOCAL_KEY_ID), &der::set_of(&[&der::octets(&[9, 9])])])]);
        let key_with_id = der::seq(&[&der::oid(KEY_BAG), &der::explicit(0, p12.key.pkcs8()), &lkid]);
        let pfx_mismatch = wrap_bags(&[&key_with_id, &cert_bag_plain(&other.certificate, Some(&lkid))]);
        assert!(matches!(open(&pfx_mismatch, &empty_pw), Err(SignError::Malformed(_))));
        Ok(())
    }
}
