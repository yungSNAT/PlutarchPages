use super::*;

#[test]
fn external_signer_receives_legacy_attributes_once_and_preserves_error() -> Result<(), Box<dyn std::error::Error>> {
    use crate::keys::ExternalKey;
    use crate::x509::Name;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Provider {
        expected: Vec<u8>,
        calls: AtomicUsize,
    }
    impl ExternalKey for Provider {
        fn sign(&self, alg: DigestAlg, msg: &[u8]) -> Result<Vec<u8>, SignError> {
            assert_eq!(alg, DigestAlg::Sha256);
            assert_eq!(msg, self.expected);
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(SignError::Crypto("provider declined".into()))
        }
    }
    let software = PrivateKey::generate_p256()?;
    let name = Name::build("External signer", "", "", "", "");
    let from = Time { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
    let cert = Certificate::self_signed(&name, &software, from, 1, &[1])?;
    let alg = DigestAlg::Sha256;
    let content = b"detached or encapsulated";
    let digest = alg.digest(&[content]);
    // Pin the former app writer's signed-attribute construction independently of the
    // shared helper. Both entry points must send these exact bytes, not a double hash.
    let hash = alg.digest(&[&cert.raw]);
    let names = der::seq(&[&der::explicit(4, &cert.issuer.raw)]);
    let serial = der::tlv(tag::INTEGER, &cert.serial);
    let ess = der::seq(&[&der::seq(&[&der::seq(&[&der::octets(&hash), &der::seq(&[&names, &serial])])])]);
    let expected = der::set_of(&[
        &attribute(CONTENT_TYPE, &der::oid(DATA)),
        &attribute(MESSAGE_DIGEST, &der::octets(&digest)),
        &attribute(SIGNING_CERT_V2, &ess),
    ]);
    let provider = Arc::new(Provider { expected, calls: AtomicUsize::new(0) });
    let external = PrivateKey::external(cert.public_key.clone(), provider.clone());
    for result in [sign_detached(&external, &cert, &[], alg, &digest), sign_encapsulated(&external, &cert, &[], alg, DATA, content)] {
        assert!(matches!(result, Err(SignError::Crypto(message)) if message == "provider declined"));
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2, "exactly once per request, no retries");
    Ok(())
}

#[test]
fn strip_removes_multiple_leading_zero_bytes() {
    assert_eq!(strip(&[0, 0, 0, 0x42]), &[0x42]);
    assert_eq!(strip(&[0, 0, 0]), &[0]);
}

#[test]
fn parse_signer_handles_constructed_key_id_and_rejects_invalid_sid_tags() {
    let alg = DigestAlg::Sha256.algorithm();
    let sig_alg = der::seq(&[&der::oid("1.2.840.113549.1.1.11")]);
    let sig = der::octets(&[1, 2, 3, 4]);

    // Constructed [0] wrapping an OCTET STRING key identifier.
    let sid_explicit = der::explicit(0, &der::octets(&[0xAA, 0xBB, 0xCC]));
    let si_explicit = der::seq(&[&der::int(3), &sid_explicit, &alg, &sig_alg, &sig]);
    let parsed = parse_signer(&Tlv::parse_all(&si_explicit).expect("valid DER")).expect("explicit [0] KeyId should parse");
    assert_eq!(parsed.sid, SignerId::KeyId(vec![0xAA, 0xBB, 0xCC]));

    // Invalid sid tag (OCTET STRING instead of SEQUENCE or [0]).
    let bad_sid = der::octets(&[0xAA]);
    let si_bad = der::seq(&[&der::int(1), &bad_sid, &alg, &sig_alg, &sig]);
    assert!(parse_signer(&Tlv::parse_all(&si_bad).expect("valid DER")).is_err());

    // IssuerAndSerialNumber with non-INTEGER serial.
    let bad_ias = der::seq(&[&der::seq(&[]), &der::octets(&[1])]);
    let si_bad_ias = der::seq(&[&der::int(1), &bad_ias, &alg, &sig_alg, &sig]);
    assert!(parse_signer(&Tlv::parse_all(&si_bad_ias).expect("valid DER")).is_err());
}

#[test]
fn attach_timestamp_token_merges_into_single_unsigned_attrs_set() {
    let issuer = der::seq(&[]);
    let sid = der::seq(&[&issuer, &der::int(1)]);
    let alg = DigestAlg::Sha256.algorithm();
    let sig_alg = der::seq(&[&der::oid("1.2.840.113549.1.1.11")]);
    let signed_attrs = der::tlv(tag::ctx(0), &attribute(CONTENT_TYPE, &der::oid(DATA)));
    let sig = der::octets(&[0x11, 0x22]);
    let other_attr = attribute("1.2.3.4", &der::octets(&[0x99]));
    let existing_unsigned = der::tlv(tag::ctx(1), &other_attr);
    let signer = der::seq(&[&der::int(1), &sid, &alg, &signed_attrs, &sig_alg, &sig, &existing_unsigned]);
    let encap = der::seq(&[&der::oid(DATA)]);
    let sd = der::seq(&[&der::int(1), &der::set_of(&[&alg]), &encap, &der::set_of(&[&signer])]);
    let cms = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &sd)]);

    let tok1 = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &der::seq(&[]))]);
    let tok2 = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &der::seq(&[&der::int(1)]))]);

    let with_tok1 = attach_timestamp_token(&cms, &tok1).expect("first attach");
    let with_tok2 = attach_timestamp_token(&with_tok1, &tok2).expect("second attach replaces token in single [1]");

    // Inspect raw SignerInfo children: must have exactly one [1] unsignedAttrs element.
    let (ci, _) = Tlv::parse(&with_tok2).expect("valid cms");
    let sd_children = ci.children().expect("ci")[1].inner().expect("sd").children().expect("sd kids");
    let si_tlv = sd_children.last().expect("signerInfos").children().expect("set")[0];
    let si_kids = si_tlv.children().expect("si kids");
    let unsigned_fields: Vec<_> = si_kids.iter().filter(|t| t.tag == tag::ctx(1)).collect();
    assert_eq!(unsigned_fields.len(), 1, "SignerInfo must contain at most one [1] unsignedAttrs field");
    assert_eq!(unsigned_fields[0].children().expect("attrs").len(), 2, "other unsigned attr preserved alongside replaced timestamp token");

    let parsed = SignedData::parse(&with_tok2).expect("parsed SignedData");
    assert!(parsed.signer.timestamp);
    assert_eq!(parsed.signer.timestamp_token.as_deref(), Some(tok2.as_slice()));
}

#[test]
fn build_preserves_high_bit_certificate_serial_verbatim_in_sid_and_ess() -> Result<(), Box<dyn std::error::Error>> {
    use crate::der::Time;
    use crate::x509::Name;

    let key = PrivateKey::generate_p256()?;
    let name = Name::build("High-Bit Serial Signer", "", "", "", "");
    let from = Time { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
    let mut cert = Certificate::self_signed(&name, &key, from, 1, &[1])?;
    let neg_serial = vec![0xEA, 0xE4, 0x80, 0x7F, 0xC7, 0x49, 0x4C, 0x35, 0x8D, 0x58];
    cert.serial = neg_serial.clone();

    let digest = DigestAlg::Sha256.digest(&[b"hello"]);
    let cms_bytes = sign_detached(&key, &cert, &[], DigestAlg::Sha256, &digest)?;
    let parsed = SignedData::parse(&cms_bytes)?;
    assert_eq!(parsed.signer.sid, SignerId::IssuerSerial { issuer: cert.issuer.raw.clone(), serial: neg_serial.clone() });
    assert!(parsed.verify_signature(&cert, &digest)?);

    let expected_tlv = der::tlv(tag::INTEGER, &neg_serial);
    let padded_tlv = der::uint(&neg_serial);
    let signed_attrs = parsed.signer.signed_attrs.as_deref().ok_or("missing signed_attrs")?;
    assert!(
        signed_attrs.windows(expected_tlv.len()).any(|w| w == expected_tlv.as_slice()),
        "ESSCertIDv2 must encode the certificate serial verbatim"
    );
    assert!(
        !signed_attrs.windows(padded_tlv.len()).any(|w| w == padded_tlv.as_slice()),
        "ESSCertIDv2 must not prepend a leading 0x00 to a high-bit certificate serial"
    );
    Ok(())
}

#[test]
fn cms_edge_cases_cover_parsing_verification_and_timestamp_errors() -> Result<(), SignError> {
    let p12 = crate::pkcs12::open(include_bytes!("../tests/data/ec-p256.p12"), "test")?;
    let cert = &p12.certificate;

    // Non-SignedData ContentInfo rejected by SignedData::parse and attach_timestamp_token.
    let not_sd = der::seq(&[&der::oid("1.2.3.4"), &der::explicit(0, &der::seq(&[]))]);
    assert!(SignedData::parse(&not_sd).is_err());
    assert!(attach_timestamp_token(&not_sd, &not_sd).is_err());

    // Segmented [0] KeyId (two OCTET STRINGs directly inside [0]) and trailing non-[1] tag in SignerInfo.
    let alg = DigestAlg::Sha256.algorithm();
    let sig_alg = der::seq(&[&der::oid("1.2.840.10045.4.3.2")]);
    let seg_sid_body = [der::octets(&[0xAA]), der::octets(&[0xBB])].concat();
    let seg_sid = der::tlv(tag::ctx(0), &seg_sid_body);
    let sig = der::octets(&[1, 2, 3, 4]);
    let si_with_extra = der::seq(&[&der::int(3), &seg_sid, &alg, &sig_alg, &sig, &der::int(0)]);
    // SignedData with [0] containing a corrupt cert + valid cert, [1] CRLs (ignored), and SignerInfo.
    let certs_set = der::tlv(tag::ctx(0), &[der::int(1), der::seq(&[&der::int(1)]), cert.raw.clone()].concat());
    let crls_set = der::tlv(tag::ctx(1), &[]);
    let encap = der::seq(&[&der::oid(DATA)]);
    let sd = der::seq(&[&der::int(3), &der::set_of(&[&alg]), &encap, &certs_set, &crls_set, &der::set_of(&[&si_with_extra])]);
    let cms_bytes = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &sd)]);
    let mut parsed = SignedData::parse(&cms_bytes)?;
    assert_eq!(parsed.signer.sid, SignerId::KeyId(vec![0xAA, 0xBB]));
    assert_eq!(parsed.certificates.len(), 1);

    // SignerId::KeyId lookup in signer_certificate.
    parsed.certificates[0].subject_key_id = Some(vec![0xAA, 0xBB]);
    assert!(parsed.signer_certificate().is_some());

    // attach_timestamp_token rejects a SignerInfo with fewer than 6 fields (no signedAttrs).
    let short_si = der::seq(&[&der::int(1), &der::seq(&[&cert.issuer.raw, &der::int(1)]), &alg, &sig_alg, &sig]);
    let short_sd = der::seq(&[&der::int(1), &der::set_of(&[&alg]), &encap, &der::set_of(&[&short_si])]);
    let short_cms = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &short_sd)]);
    assert!(attach_timestamp_token(&short_cms, &not_sd).is_err());

    // verify_signature_noting: Ed25519 without signed_attrs returns Unsupported.
    let mut ed_sd = parsed.clone();
    ed_sd.signer.scheme = Scheme::Ed25519;
    ed_sd.signer.signed_attrs = None;
    assert!(matches!(ed_sd.verify_signature_noting(cert, &[0; 32], &mut Vec::new()), Err(SignError::Unsupported(_))));

    // verify_signature_noting: direct content (no signed_attrs) and scheme_digest != digest fallback note.
    let content_digest = DigestAlg::Sha256.digest(&[b"direct content"]);
    let raw_sig = p12.key.sign(DigestAlg::Sha256, b"direct content")?;
    let mut direct_sd = parsed.clone();
    direct_sd.signer.signed_attrs = None;
    direct_sd.signer.digest = DigestAlg::Sha256;
    direct_sd.signer.scheme = Scheme::Ecdsa;
    direct_sd.signer.scheme_digest = Some(DigestAlg::Sha256);
    direct_sd.signer.signature = raw_sig;
    assert!(direct_sd.verify_signature_noting(cert, &content_digest, &mut Vec::new())?);

    let attrs = der::set_of(&[&attribute(CONTENT_TYPE, &der::oid(DATA))]);
    let attrs_sig = p12.key.sign(DigestAlg::Sha256, &attrs)?;
    let mut mismatch_sd = parsed;
    mismatch_sd.signer.signed_attrs = Some(attrs);
    mismatch_sd.signer.digest = DigestAlg::Sha256;
    mismatch_sd.signer.scheme = Scheme::Ecdsa;
    mismatch_sd.signer.scheme_digest = Some(DigestAlg::Sha384);
    mismatch_sd.signer.signature = attrs_sig;
    let mut notes = Vec::new();
    assert!(mismatch_sd.verify_signature_noting(cert, &content_digest, &mut notes)?);
    assert!(notes.iter().any(|n| n.contains("name different hashes")));
    Ok(())
}
