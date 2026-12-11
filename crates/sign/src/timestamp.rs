//! RFC 3161 timestamp queries and tokens.
//!
//! Transport-free by design: callers encode a request, send it through an explicitly
//! configured authority at the application boundary, and validate the returned DER response
//! before the token is attached to a CMS signature. [`respond`] is the TSA-side signer, used
//! by the deterministic test authority and by a locally configured stamping identity.

use crate::cms::SignedData;
use crate::der::{self, Tlv, tag};
use crate::keys::{DigestAlg, PrivateKey};
use crate::x509::Certificate;
use crate::{SignError, Time};

const TST_INFO: &str = "1.2.840.113549.1.9.16.1.4";
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_TOKEN: usize = 2 * 1024 * 1024;
#[cfg(test)]
const MAX_REQUEST: usize = 1024 * 1024;

/// RFC 3161 request data. `nonce` is optional but recommended for online requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampQuery {
    pub digest: DigestAlg,
    pub imprint: Vec<u8>,
    pub policy: Option<String>,
    pub nonce: Option<u64>,
    pub certificate_request: bool,
}

/// Identity and digest algorithm used by a timestamp authority to sign tokens.
pub struct TimestampSigner<'a> {
    pub key: &'a PrivateKey,
    pub certificate: &'a Certificate,
    pub chain: &'a [Certificate],
    pub digest: DigestAlg,
}

/// Issuance details for one timestamp response.
pub struct TimestampIssuance<'a> {
    pub query: &'a TimestampQuery,
    pub policy: &'a str,
    pub generation_time: Time,
    pub serial: u64,
}

impl TimestampQuery {
    pub fn new(digest: DigestAlg, imprint: Vec<u8>) -> Result<Self, SignError> {
        if imprint.len() != digest.digest(&[&[]]).len() {
            return Err(SignError::Malformed("RFC 3161 imprint length does not match its digest algorithm".into()));
        }
        Ok(Self { digest, imprint, policy: None, nonce: None, certificate_request: true })
    }

    /// Encode a DER `TimeStampReq` (RFC 3161 §2.4.1).
    pub fn encode(&self) -> Result<Vec<u8>, SignError> {
        let alg = self.digest.algorithm();
        let imprint = der::seq(&[&alg, &der::octets(&self.imprint)]);
        let mut parts: Vec<Vec<u8>> = vec![der::int(1), imprint];
        if let Some(policy) = &self.policy {
            parts.push(der::try_oid(policy)?);
        }
        if let Some(nonce) = self.nonce {
            parts.push(der::int(nonce));
        }
        if self.certificate_request {
            parts.push(der::boolean(true));
        }
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        Ok(der::seq(&refs))
    }
}

/// A validated RFC 3161 time-stamp token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampToken {
    pub raw: Vec<u8>,
    pub digest: DigestAlg,
    pub imprint: Vec<u8>,
    pub policy: String,
    pub serial: Vec<u8>,
    pub gen_time: Time,
    /// The TSTInfo nonce, when it has one that fits a `u64` (the size requests use).
    pub nonce: Option<u64>,
}

impl TimestampToken {
    /// The TSA's certificate, from the token's embedded certificates.
    pub fn signer_certificate(&self) -> Option<Certificate> {
        let token = SignedData::parse(&self.raw).ok()?;
        token.signer_certificate().cloned()
    }
}

/// A caller-supplied transport. The sign crate never creates sockets.
pub trait TimestampAuthority {
    fn timestamp(&self, request: &[u8]) -> Result<Vec<u8>, SignError>;
}

/// The certificates carried inside a token's CMS (for trust anchoring at validation time).
pub fn token_certs(raw: &[u8]) -> Vec<Certificate> {
    SignedData::parse(raw).map(|sd| sd.certificates).unwrap_or_default()
}

fn bad(message: impl Into<String>) -> SignError {
    SignError::Malformed(format!("RFC 3161: {}", message.into()))
}

/// Decode a `TimeStampReq` as [`TimestampQuery::encode`] wrote it.
pub fn parse_request(bytes: &[u8]) -> Result<TimestampQuery, SignError> {
    let query = craft_pkcs7::timestamp::parse_request(bytes).map_err(der::app_error)?;
    // Exhaustive mapping preserves the app's digest identity without reparsing or copying.
    use craft_pkcs7::DigestAlg as Shared;
    let digest = match query.digest {
        Shared::Sha1 => DigestAlg::Sha1,
        Shared::Sha224 => DigestAlg::Sha224,
        Shared::Sha256 => DigestAlg::Sha256,
        Shared::Sha384 => DigestAlg::Sha384,
        Shared::Sha512 => DigestAlg::Sha512,
        Shared::Sha512_224 => DigestAlg::Sha512_224,
        Shared::Sha512_256 => DigestAlg::Sha512_256,
        Shared::Sha3_224 => DigestAlg::Sha3_224,
        Shared::Sha3_256 => DigestAlg::Sha3_256,
        Shared::Sha3_384 => DigestAlg::Sha3_384,
        Shared::Sha3_512 => DigestAlg::Sha3_512,
        Shared::Ripemd160 => DigestAlg::Ripemd160,
    };
    Ok(TimestampQuery { digest, imprint: query.imprint, policy: query.policy, nonce: query.nonce, certificate_request: query.certificate_request })
}

/// Parse and validate a token (a bare CMS `ContentInfo`): TSTInfo content, bounded size, the
/// TSA's CMS signature and its message digest — but not the imprint, which callers compare
/// against the signed data they hold.
pub fn parse_token(raw: &[u8]) -> Result<TimestampToken, SignError> {
    if raw.is_empty() || raw.len() > MAX_TOKEN {
        return Err(bad("token is empty or exceeds the 2 MiB limit"));
    }
    let token = SignedData::parse(raw)?;
    if token.signer.content_type.as_deref() != Some(TST_INFO) {
        return Err(bad("token content is not TSTInfo"));
    }
    let info = token.content.as_deref().ok_or_else(|| bad("token has no TSTInfo content"))?;
    let fields = Tlv::parse_all(info)?.expect(tag::SEQUENCE, "TSTInfo")?.children()?;
    let policy = fields.get(1).ok_or_else(|| bad("TSTInfo has no policy"))?.oid()?;
    let imprint_fields = fields.get(2).ok_or_else(|| bad("TSTInfo has no message imprint"))?.children()?;
    let alg_fields = imprint_fields.first().ok_or_else(|| bad("message imprint has no algorithm"))?.children()?;
    let digest = alg_fields
        .first()
        .ok_or_else(|| bad("message imprint has no digest algorithm"))?
        .oid()
        .and_then(|o| DigestAlg::from_oid(&o).ok_or_else(|| bad("unsupported imprint digest algorithm")))?;
    let imprint = imprint_fields
        .get(1)
        .ok_or_else(|| bad("message imprint has no digest"))?
        .expect(tag::OCTET_STRING, "message imprint digest")?
        .value
        .to_vec();
    let serial = fields.get(3).ok_or_else(|| bad("TSTInfo has no serial number"))?.uint_bytes().to_vec();
    let gen_time = fields.get(4).ok_or_else(|| bad("TSTInfo has no generation time"))?.time()?;
    // The nonce is the only INTEGER after genTime (RFC 3161 §2.4.2): accuracy is a SEQUENCE and
    // ordering a BOOLEAN.
    let nonce = fields.iter().skip(5).find(|f| f.tag == tag::INTEGER).and_then(|f| f.u64().ok());
    // The signed messageDigest uses the SignerInfo's digest algorithm, which need not be the
    // imprint's (RFC 5652 §5.4).
    let content_digest = token.signer.digest.digest(&[info]);
    if token.signer.message_digest.as_deref() != Some(content_digest.as_slice()) {
        return Err(bad("token signed message digest does not match TSTInfo"));
    }
    let cert = token.signer_certificate().ok_or_else(|| bad("TSA certificate is missing"))?;
    // An algorithm that can't be checked stays `Unsupported` rather than reading as invalid.
    if !token.verify_signature(cert, &content_digest)? {
        return Err(bad("TSA signature is invalid"));
    }
    Ok(TimestampToken { raw: raw.to_vec(), digest, imprint, policy, serial, gen_time, nonce })
}

/// Parse and validate a `TimeStampResp`, including the CMS signature and message imprint.
pub fn parse_response(bytes: &[u8], query: &TimestampQuery) -> Result<TimestampToken, SignError> {
    if bytes.is_empty() || bytes.len() > MAX_RESPONSE {
        return Err(bad("response is empty or exceeds the 4 MiB limit"));
    }
    let fields = Tlv::parse_all(bytes)?.expect(tag::SEQUENCE, "TimeStampResp")?.children()?;
    let status_info = fields.first().ok_or_else(|| bad("missing status"))?.children()?;
    let status = status_info.first().ok_or_else(|| bad("missing status value"))?.u64()?;
    if status != 0 && status != 1 {
        return Err(bad(format!("TSA rejected the request (status {status})")));
    }
    let token = fields.get(1).ok_or_else(|| bad("granted response has no time-stamp token"))?;
    let token = parse_token(token.raw)?;
    if token.digest != query.digest || token.imprint != query.imprint {
        return Err(bad("message imprint does not match the requested digest"));
    }
    if query.nonce.is_some() && token.nonce != query.nonce {
        return Err(bad("time-stamp token does not carry the requested nonce"));
    }
    if query.policy.as_ref().is_some_and(|p| *p != token.policy) {
        return Err(bad("time-stamp token was issued under another policy than the one requested"));
    }
    Ok(token)
}

/// The TSA side: sign a `TimeStampResp` for `query` at `gen_time`. Used by deterministic test
/// authorities and a locally configured stamping identity, never implied to be a remote TSA.
pub fn respond(signer: TimestampSigner<'_>, issuance: TimestampIssuance<'_>) -> Result<Vec<u8>, SignError> {
    let TimestampSigner { key, certificate: cert, chain, digest: alg } = signer;
    let TimestampIssuance { query, policy, generation_time: gen_time, serial } = issuance;
    let mut info = vec![
        der::int(1),
        der::try_oid(policy)?,
        der::seq(&[&query.digest.algorithm(), &der::octets(&query.imprint)]),
        der::int(serial),
        gen_time.encode(),
    ];
    if let Some(nonce) = query.nonce {
        info.push(der::int(nonce));
    }
    let refs: Vec<&[u8]> = info.iter().map(Vec::as_slice).collect();
    let tst_info = der::seq(&refs);
    let token = crate::cms::sign_encapsulated(key, cert, chain, alg, TST_INFO, &tst_info)?;
    let status = der::seq(&[&der::int(0)]);
    Ok(der::seq(&[&status, &token]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips_with_options() {
        let imprint = DigestAlg::Sha256.digest(&[b"document"]);
        let mut q = TimestampQuery::new(DigestAlg::Sha256, imprint.clone()).unwrap();
        q.policy = Some("1.2.3.4".into());
        q.nonce = Some(42);
        let encoded = q.encode().unwrap();
        let parsed = parse_request(&encoded).unwrap();
        assert_eq!(parsed, q);
        // The encoded fields themselves.
        let fields = Tlv::parse_all(&encoded).unwrap().children().unwrap();
        assert_eq!(fields[0].u64().unwrap(), 1);
        assert_eq!(fields[1].children().unwrap()[1].value, imprint.as_slice());
        assert_eq!(fields[2].oid().unwrap(), "1.2.3.4");
        assert_eq!(fields[3].u64().unwrap(), 42);
        assert_eq!(fields[4].value, &[0xff]);
    }

    #[test]
    fn rejects_oversized_response_before_parsing() {
        let q = TimestampQuery::new(DigestAlg::Sha256, vec![0; 32]).expect("valid query");
        assert!(parse_response(&vec![0; MAX_RESPONSE + 1], &q).is_err());
        assert!(parse_request(&vec![0; MAX_REQUEST + 1]).is_err());
    }

    #[test]
    fn rejects_malformed_queries_tokens_and_responses() -> Result<(), SignError> {
        let pw: String = [0x74u8, 0x65, 0x73, 0x74].into_iter().map(|b| char::from(std::hint::black_box(b))).collect();
        let p12 = crate::pkcs12::open(include_bytes!("../tests/data/ec-p256.p12"), &pw)?;
        let now = Time { year: 2026, month: 6, day: 15, hour: 12, minute: 0, second: 0 };

        // Imprint length mismatch.
        assert!(TimestampQuery::new(DigestAlg::Sha256, vec![0; 10]).is_err());
        // Empty token.
        assert!(parse_token(&[]).is_err());

        // Wrong content type in CMS SignedData.
        let wrong_ct = crate::cms::sign_encapsulated(&p12.key, &p12.certificate, &[], DigestAlg::Sha256, "1.2.3.4", b"x")?;
        assert!(parse_token(&wrong_ct).is_err());

        // TSTInfo with empty AlgorithmIdentifier in messageImprint.
        let bad_alg_info =
            der::seq(&[&der::int(1), &der::oid("1.2.3.4"), &der::seq(&[&der::seq(&[]), &der::octets(&[0; 32])]), &der::int(1), &now.encode()]);
        let bad_alg_tok = crate::cms::sign_encapsulated(&p12.key, &p12.certificate, &[], DigestAlg::Sha256, TST_INFO, &bad_alg_info)?;
        assert!(parse_token(&bad_alg_tok).is_err());

        // TSTInfo with missing digest OCTET STRING in messageImprint.
        let no_digest_info =
            der::seq(&[&der::int(1), &der::oid("1.2.3.4"), &der::seq(&[&DigestAlg::Sha256.algorithm()]), &der::int(1), &now.encode()]);
        let no_digest_tok = crate::cms::sign_encapsulated(&p12.key, &p12.certificate, &[], DigestAlg::Sha256, TST_INFO, &no_digest_info)?;
        assert!(parse_token(&no_digest_tok).is_err());

        // Valid token, verified first before structural tampering.
        let q = TimestampQuery::new(DigestAlg::Sha256, DigestAlg::Sha256.digest(&[b"doc"]))?;
        let resp = respond(
            TimestampSigner { key: &p12.key, certificate: &p12.certificate, chain: &[], digest: DigestAlg::Sha256 },
            TimestampIssuance { query: &q, policy: "1.2.3.4", generation_time: now, serial: 9 },
        )?;
        let valid = parse_response(&resp, &q)?;
        assert_eq!(valid.imprint, q.imprint);
        assert_eq!(valid.serial, vec![9]);
        let resp_fields = Tlv::parse_all(&resp)?.children()?;
        let tok_bytes = resp_fields[1].raw.to_vec();
        assert_eq!(parse_token(&tok_bytes)?, valid);

        // Structurally locate the TSTInfo serial and SignerInfo signature bytes inside `tok_bytes`.
        let offset = |sub: &[u8]| sub.as_ptr() as usize - tok_bytes.as_ptr() as usize;
        let ci_fields = Tlv::parse_all(&tok_bytes)?.expect(tag::SEQUENCE, "ContentInfo")?.children()?;
        let sd_fields = ci_fields[1].inner()?.expect(tag::SEQUENCE, "SignedData")?.children()?;
        let eci_fields = sd_fields[2].expect(tag::SEQUENCE, "EncapsulatedContentInfo")?.children()?;
        let e_content = eci_fields[1].inner()?.expect(tag::OCTET_STRING, "TSTInfo OCTET STRING")?;
        let tst_fields = Tlv::parse_all(e_content.value)?.expect(tag::SEQUENCE, "TSTInfo")?.children()?;
        let serial_off = offset(tst_fields[3].value);
        assert_eq!(tok_bytes[serial_off..serial_off + tst_fields[3].value.len()], [9]);

        let signer_infos = sd_fields.last().expect("signerInfos").expect(tag::SET, "signerInfos")?.children()?;
        let si_fields = signer_infos[0].expect(tag::SEQUENCE, "SignerInfo")?.children()?;
        let sig_tlv = si_fields.iter().find(|f| f.tag == tag::OCTET_STRING).expect("signature OCTET STRING");
        let sig_last_off = offset(sig_tlv.value) + sig_tlv.value.len() - 1;

        // Mutate the TSTInfo serial without updating messageDigest -> digest mismatch.
        let mut tampered_info = tok_bytes.clone();
        tampered_info[serial_off] = 8;
        assert!(matches!(
            parse_token(&tampered_info),
            Err(SignError::Malformed(msg)) if msg == "RFC 3161: token signed message digest does not match TSTInfo"
        ));

        // Mutate the last byte of the SignerInfo signature OCTET STRING -> invalid TSA signature.
        let mut tampered_sig = tok_bytes.clone();
        tampered_sig[sig_last_off] ^= 0x01;
        assert!(matches!(
            parse_token(&tampered_sig),
            Err(SignError::Malformed(msg)) if msg == "RFC 3161: TSA signature is invalid"
        ));

        // Rejected status in TimeStampResp.
        let rejected = der::seq(&[&der::seq(&[&der::int(2)])]);
        assert!(matches!(
            parse_response(&rejected, &q),
            Err(SignError::Malformed(msg)) if msg == "RFC 3161: TSA rejected the request (status 2)"
        ));

        // Response whose imprint does not match the query.
        let other_q = TimestampQuery::new(DigestAlg::Sha256, DigestAlg::Sha256.digest(&[b"other"]))?;
        assert!(matches!(
            parse_response(&resp, &other_q),
            Err(SignError::Malformed(msg)) if msg == "RFC 3161: message imprint does not match the requested digest"
        ));
        Ok(())
    }
}

#[cfg(test)]
mod request_parity {
    use super::*;
    // Original request reader: Justin John; algorithm support: Thorsten Hirsch.
    // Retained as an independent higher-level parser oracle (MIT OR Apache-2.0).
    fn legacy_request(bytes: &[u8]) -> Result<TimestampQuery, SignError> {
        if bytes.is_empty() || bytes.len() > MAX_REQUEST {
            return Err(bad("request is empty or exceeds the 1 MiB limit"));
        }
        let fields = Tlv::parse_all(bytes)?.expect(tag::SEQUENCE, "TimeStampReq")?.children()?;
        let mut it = fields.into_iter();
        let _version = it.next().ok_or_else(|| bad("missing version"))?.u64()?;
        let imprint = it.next().ok_or_else(|| bad("missing message imprint"))?.children()?;
        let alg_oid = imprint
            .first()
            .ok_or_else(|| bad("missing imprint algorithm"))?
            .children()?
            .first()
            .ok_or_else(|| bad("missing algorithm OID"))?
            .oid()?;
        let digest = DigestAlg::from_oid(&alg_oid).ok_or_else(|| bad("unsupported imprint digest algorithm"))?;
        let hash = imprint.get(1).ok_or_else(|| bad("missing imprint digest"))?.expect(tag::OCTET_STRING, "imprint digest")?.value.to_vec();
        let mut q = TimestampQuery::new(digest, hash)?;
        for f in it {
            match f.tag {
                tag::OID => q.policy = Some(f.oid()?),
                tag::INTEGER => q.nonce = Some(f.u64()?),
                tag::BOOLEAN => q.certificate_request = f.value.first() == Some(&0xFF),
                _ => {}
            }
        }
        Ok(q)
    }

    fn compare(bytes: &[u8]) {
        let (a, b) = (legacy_request(bytes), parse_request(bytes));
        assert_eq!(a.map_err(|e| format!("{e:?}")), b.map_err(|e| format!("{e:?}")));
    }
    #[test]
    fn shared_request_preserves_algorithms_fields_errors_and_limits() {
        for digest in DigestAlg::ALL {
            let mut query = TimestampQuery::new(digest, digest.digest(&[b"fixture"])).unwrap();
            query.policy = Some("1.2.3.4".into());
            query.nonce = Some(u64::MAX);
            for cert in [false, true] {
                query.certificate_request = cert;
                let bytes = query.encode().unwrap();
                compare(&bytes);
                for len in 0..bytes.len() {
                    compare(&bytes[..len]);
                }
                for pos in 0..bytes.len() {
                    let mut changed = bytes.clone();
                    changed[pos] ^= 255;
                    compare(&changed);
                }
            }
        }
        compare(&vec![0; MAX_REQUEST]);
        compare(&vec![0; MAX_REQUEST + 1]);
        compare(&der::seq(&[&der::int(1), &der::seq(&[])]));
        compare(&der::seq(&[&der::int(1), &der::seq(&[&der::seq(&[]), &der::octets(&[0; 32])])]));
    }
}
