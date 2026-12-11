use super::*;
use crate::{Name, PrivateKey, TrustStore};

fn test_cert_der_with_unsupported_key() -> Vec<u8> {
    let key = PrivateKey::generate_p256().unwrap();
    let name = Name::build("Test", "", "", "", "");
    let from = Time { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
    let mut der = Certificate::self_signed(&name, &key, from, 1, &[1]).unwrap().raw;
    // Replace id-ecPublicKey (1.2.840.10045.2.1) with an unknown OID so parsing yields PublicKey::Unsupported.
    let ec_oid = [0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
    let pos = der.windows(ec_oid.len()).position(|w| w == ec_oid).expect("ec OID");
    der[pos + ec_oid.len() - 1] = 0x7F;
    der
}

fn blank_info() -> SignatureInfo {
    SignatureInfo {
        field: "Sig1".into(),
        signed: true,
        page: None,
        rect: None,
        visible: false,
        signer: None,
        certificate: None,
        chain: Vec::new(),
        date: None,
        signing_time: None,
        reason: None,
        location: None,
        contact: None,
        sub_filter: Some("adbe.x509.rsa_sha1".into()),
        doc_timestamp: false,
        certify: None,
        revision: 1,
        signed_len: 3,
        digest: None,
        algorithm: None,
        timestamp: false,
        timestamp_time: None,
        status: Status::Unknown,
        modification: Modification::None,
        verdict_shown: false,
        details: Vec::new(),
    }
}

#[test]
fn validate_x509_rsa_sha1_reports_unreadable_der_and_unsupported_key() {
    let doc = Document::new_empty();
    let trust = TrustStore::default();
    let mut cache = DigestCache::default();
    let mut sig_dict = Dict::new();
    sig_dict.set(b"Cert".to_vec(), Object::String(pdfcraft_cos::PdfString::literal(test_cert_der_with_unsupported_key())));

    let mut bad_der = blank_info();
    validate_x509_rsa_sha1(
        SignatureValidation { doc: &doc, bytes: b"pdf", trust: &trust, info: &mut bad_der, cache: &mut cache },
        &sig_dict,
        (1, 2, 3),
        b"\xff",
    );
    assert_eq!(bad_der.status, Status::Invalid);

    let mut wrong_key = blank_info();
    validate_x509_rsa_sha1(
        SignatureValidation { doc: &doc, bytes: b"pdf", trust: &trust, info: &mut wrong_key, cache: &mut cache },
        &sig_dict,
        (1, 2, 3),
        b"\x04\x04test",
    );
    assert_eq!(wrong_key.status, Status::Unknown);
}

fn make_bytes_and_dict(sub_filter: &str, hex_body: &str, open_ch: char, close_ch: char) -> (Vec<u8>, Dict) {
    let prefix = b"abc";
    let suffix = b"def";
    let gap = format!("{open_ch}{hex_body}{close_ch}");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(prefix);
    let l0 = bytes.len();
    bytes.extend_from_slice(gap.as_bytes());
    let o1 = bytes.len();
    bytes.extend_from_slice(suffix);
    let mut v = Dict::new();
    v.set(b"Type".to_vec(), Object::name("Sig"));
    v.set(b"SubFilter".to_vec(), Object::name(sub_filter));
    v.set(
        b"ByteRange".to_vec(),
        Object::Array(vec![Object::Int(0), Object::Int(l0 as i64), Object::Int(o1 as i64), Object::Int(suffix.len() as i64)]),
    );
    (bytes, v)
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

#[test]
fn validate_into_covers_cms_timestamp_sha1_and_key_errors() -> Result<(), SignError> {
    use crate::der::{self, tag};

    let id = crate::pkcs12::open(include_bytes!("../../tests/data/ec-p256.p12"), "test")?;
    let now = Time { year: 2026, month: 6, day: 15, hour: 12, minute: 0, second: 0 };
    let doc = Document::new_empty();
    let trust = TrustStore { certs: vec![id.certificate.clone()] };
    let cache = DigestCache::default();

    // 1. Gap not delimited by <...>.
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", "00", '[', ']');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Invalid);

    // 2. SignedData::parse returns Unsupported (unknown digest OID).
    let issuer_sid = der::seq(&[&id.certificate.issuer.raw, &der::int(1)]);
    let bad_dig_si = der::seq(&[
        &der::int(1),
        &issuer_sid,
        &der::seq(&[&der::oid("1.2.3.4")]),
        &der::seq(&[&der::oid("1.2.840.10045.4.3.2")]),
        &der::octets(&[1, 2]),
    ]);
    let bad_dig_sd = der::seq(&[
        &der::int(1),
        &der::set_of(&[&der::seq(&[&der::oid("1.2.3.4")])]),
        &der::seq(&[&der::oid(crate::cms::DATA)]),
        &der::set_of(&[&bad_dig_si]),
    ]);
    let bad_dig_cms = der::seq(&[&der::oid(crate::cms::SIGNED_DATA), &der::explicit(0, &bad_dig_sd)]);
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&bad_dig_cms), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Unknown);

    // 3. Attached timestamp token mismatch and unparseable timestamp token.
    let doc_sha256 = DigestAlg::Sha256.digest(&[b"abc", b"def"]);
    let base_cms = crate::cms::sign_detached(&id.key, &id.certificate, &[], DigestAlg::Sha256, &doc_sha256)?;
    let wrong_q = crate::timestamp::TimestampQuery::new(DigestAlg::Sha256, vec![0xAA; 32])?;
    let wrong_resp = crate::timestamp::respond(
        crate::timestamp::TimestampSigner { key: &id.key, certificate: &id.certificate, chain: &[], digest: DigestAlg::Sha256 },
        crate::timestamp::TimestampIssuance { query: &wrong_q, policy: "1.2.3.4", generation_time: now, serial: 1 },
    )?;
    let wrong_tok = crate::der::Tlv::parse_all(&wrong_resp)?.children()?[1].raw.to_vec();
    let cms_wrong_ts = crate::cms::attach_timestamp_token(&base_cms, &wrong_tok)?;
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&cms_wrong_ts), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert!(info.details.iter().any(|d| d.pattern.contains("does not cover the signature value")));

    let cms_bad_ts = crate::cms::attach_timestamp_token(&base_cms, &der::int(1))?;
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&cms_bad_ts), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert!(info.details.iter().any(|d| d.pattern.contains("timestamp token could not be verified")));

    // 4. Encapsulated adbe.pkcs7.sha1 mismatch and match.
    let sha1_good = DigestAlg::Sha1.digest(&[b"abc", b"def"]);
    let enc_bad = crate::cms::sign_encapsulated(&id.key, &id.certificate, &[], DigestAlg::Sha256, crate::cms::DATA, &[0; 20])?;
    let (bytes, v) = make_bytes_and_dict("adbe.pkcs7.sha1", &to_hex(&enc_bad), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Invalid);

    let enc_good = crate::cms::sign_encapsulated(&id.key, &id.certificate, &[], DigestAlg::Sha256, crate::cms::DATA, &sha1_good)?;
    let (bytes, v) = make_bytes_and_dict("adbe.pkcs7.sha1", &to_hex(&enc_good), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Valid);

    // 5. Direct CMS (no signed_attrs): missing cert, bad sig, unsupported key, malformed key.
    let alg256 = DigestAlg::Sha256.algorithm();
    let ecdsa256 = der::seq(&[&der::oid("1.2.840.10045.4.3.2")]);
    let make_direct_cms = |certs: &[&[u8]], sig: &[u8], issuer: &[u8], serial: &[u8]| {
        let sid = der::seq(&[issuer, &der::tlv(tag::INTEGER, serial)]);
        let si = der::seq(&[&der::int(1), &sid, &alg256, &ecdsa256, &der::octets(sig)]);
        let mut sd_parts = vec![der::int(1), der::set_of(&[&alg256]), der::seq(&[&der::oid(crate::cms::DATA)])];
        if !certs.is_empty() {
            sd_parts.push(der::tlv(tag::ctx(0), &certs.concat()));
        }
        sd_parts.push(der::set_of(&[&si]));
        let refs: Vec<&[u8]> = sd_parts.iter().map(Vec::as_slice).collect();
        der::seq(&[&der::oid(crate::cms::SIGNED_DATA), &der::explicit(0, &der::seq(&refs))])
    };
    let no_cert_cms = make_direct_cms(&[], &[0; 8], &id.certificate.issuer.raw, &id.certificate.serial);
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&no_cert_cms), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Invalid);

    let bad_sig_cms = make_direct_cms(&[&id.certificate.raw], &[0; 8], &id.certificate.issuer.raw, &id.certificate.serial);
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&bad_sig_cms), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Invalid);

    let unsup_raw = test_cert_der_with_unsupported_key();
    let unsup_cert = Certificate::parse(&unsup_raw)?;
    let unsup_cms = make_direct_cms(&[&unsup_raw], &[0; 8], &unsup_cert.issuer.raw, &unsup_cert.serial);
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&unsup_cms), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Unknown);

    let bad_spki = der::seq(&[&der::seq(&[&der::oid(crate::keys::oid::EC), &der::oid(crate::keys::oid::P256)]), &der::bit_string(&[1, 2])]);
    let bad_tbs = der::seq(&[
        &der::int(1),
        &ecdsa256,
        &id.certificate.issuer.raw,
        &der::seq(&[&now.encode(), &now.encode()]),
        &id.certificate.subject.raw,
        &bad_spki,
    ]);
    let bad_key_raw = der::seq(&[&bad_tbs, &ecdsa256, &der::bit_string(&[0; 8])]);
    let bad_key_cms = make_direct_cms(&[&bad_key_raw], &[0; 8], &id.certificate.issuer.raw, &[1]);
    let (bytes, v) = make_bytes_and_dict("ETSI.CAdES.detached", &to_hex(&bad_key_cms), '<', '>');
    let mut info = blank_info();
    validate_into(&doc, &bytes, &trust, &v, &mut info, &cache);
    assert_eq!(info.status, Status::Invalid);
    Ok(())
}

#[test]
fn dss_revocation_and_evidence_iterator_edge_cases() -> Result<(), SignError> {
    use crate::der::{self, tag};

    let id = crate::pkcs12::open(include_bytes!("../../tests/data/ec-p256.p12"), "test")?;
    let issuer = &id.certificate;
    let now = Time { year: 2026, month: 6, day: 15, hour: 12, minute: 0, second: 0 };
    let trust = TrustStore { certs: vec![issuer.clone()] };
    let cache = DigestCache::default();
    let alg256 = DigestAlg::Sha256.algorithm();
    let ecdsa256 = der::seq(&[&der::oid("1.2.840.10045.4.3.2")]);

    // DssEvidence: cut re-entry, direct stream, byte budget exceeded.
    let mut dss_doc = Document::new_empty();
    let mut dss_d = Dict::new();
    dss_d.set(b"CRLs".to_vec(), Object::Array(vec![Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), vec![1; 20]))]));
    let mut ev = DssEvidence::new(&dss_doc, &dss_d, b"CRLs");
    ev.left = 10;
    assert_eq!(ev.next(), None);
    assert!(ev.cut);
    assert_eq!(ev.next(), None);

    // CRL Good + Unknown, OCSP Good + Unknown + Revoked.
    let good_crl_tbs = der::seq(&[&ecdsa256, &issuer.subject.raw, &now.encode()]);
    let good_crl_sig = id.key.sign(DigestAlg::Sha256, &good_crl_tbs)?;
    let good_crl = der::seq(&[&good_crl_tbs, &ecdsa256, &der::bit_string(&good_crl_sig)]);
    let bad_crl = der::seq(&[&good_crl_tbs, &ecdsa256, &der::bit_string(&[0; 8])]);

    let make_ocsp = |status_tlv: &[u8]| -> Result<Vec<u8>, SignError> {
        let nh = DigestAlg::Sha256.digest(&[&issuer.issuer.raw]);
        let kh = DigestAlg::Sha256.digest(&[&issuer.public_key.key_bits()]);
        let cid = der::seq(&[&alg256, &der::octets(&nh), &der::octets(&kh), &der::uint(&issuer.serial)]);
        let single = der::seq(&[&cid, status_tlv, &now.encode()]);
        let tbs = der::seq(&[&der::tlv(tag::ctx(1), &issuer.subject.raw), &now.encode(), &der::seq(&[&single])]);
        let sig = id.key.sign(DigestAlg::Sha256, &tbs)?;
        let basic = der::seq(&[&tbs, &ecdsa256, &der::bit_string(&sig)]);
        Ok(der::seq(&[&der::tlv(tag::ENUMERATED, &[0]), &der::explicit(0, &der::seq(&[&der::oid("1.3.6.1.5.5.7.48.1.1"), &der::octets(&basic)]))]))
    };
    let ocsp_good = make_ocsp(&der::tlv(tag::ctx_prim(0), &[]))?;
    let ocsp_unknown = make_ocsp(&der::tlv(tag::ctx_prim(2), &[]))?;
    let ocsp_revoked = make_ocsp(&der::tlv(tag::ctx(1), &now.encode()))?;

    let set_dss = |doc: &mut Document, crls: Vec<Vec<u8>>, ocsps: Vec<Vec<u8>>| {
        let crl_refs: Vec<Object> =
            crls.into_iter().map(|b| Object::Ref(doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), b))))).collect();
        let ocsp_refs: Vec<Object> =
            ocsps.into_iter().map(|b| Object::Ref(doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), b))))).collect();
        let mut d = Dict::new();
        d.set(b"CRLs".to_vec(), Object::Array(crl_refs));
        d.set(b"OCSPs".to_vec(), Object::Array(ocsp_refs));
        let r = doc.root().expect("root");
        doc.update_dict(r, |c| c.set(b"DSS".to_vec(), Object::Dict(d))).expect("set dss");
    };
    set_dss(&mut dss_doc, vec![good_crl, bad_crl], vec![ocsp_good, ocsp_unknown]);
    let mut info = blank_info();
    assert_eq!(check_dss_revocation(&dss_doc, Some(issuer), &Some(now), &mut info), DssRevocation::NotRevoked);
    assert!(info.details.iter().any(|d| d.pattern.contains("has not been revoked")));

    let mut rev_doc = Document::new_empty();
    set_dss(&mut rev_doc, Vec::new(), vec![ocsp_revoked]);
    let mut info = blank_info();
    assert_eq!(check_dss_revocation(&rev_doc, Some(issuer), &Some(now), &mut info), DssRevocation::Revoked);

    // Incomplete revocation (> MAX_DSS_ENTRIES) and signing_problem in finish_validation.
    let mut inc_doc = Document::new_empty();
    let many_crls: Vec<Object> =
        (0..=MAX_DSS_ENTRIES).map(|_| Object::Ref(inc_doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), vec![1]))))).collect();
    let mut inc_dss = Dict::new();
    inc_dss.set(b"CRLs".to_vec(), Object::Array(many_crls));
    let r = inc_doc.root().expect("root");
    inc_doc.update_dict(r, |c| c.set(b"DSS".to_vec(), Object::Dict(inc_dss))).expect("set");
    let mut bad_ku_cert = issuer.clone();
    bad_ku_cert.key_usage = Some(0);
    let mut info = blank_info();
    finish_validation(
        SignatureValidation { doc: &inc_doc, bytes: b"abc", trust: &trust, info: &mut info, cache: &cache },
        VerifiedSignature { covered: 3, certificate: bad_ku_cert.clone(), embedded: &[], cms_time: Some(now), unverified_time: None },
    );
    assert_eq!(info.status, Status::Unknown);
    let mut info2 = blank_info();
    finish_validation(
        SignatureValidation { doc: &Document::new_empty(), bytes: b"abc", trust: &trust, info: &mut info2, cache: &cache },
        VerifiedSignature { covered: 3, certificate: bad_ku_cert, embedded: &[], cms_time: Some(now), unverified_time: None },
    );
    assert_eq!(info2.status, Status::Unknown);
    Ok(())
}

#[test]
fn unbound_candidates_doc_timestamp_signature_contents_and_x509_cert_cases() -> Result<(), SignError> {
    let id = crate::pkcs12::open(include_bytes!("../../tests/data/ec-p256.p12"), "test")?;
    let other = crate::pkcs12::open(include_bytes!("../../tests/data/rsa-aes.p12"), "test")?;
    let issuer = &id.certificate;
    let now = Time { year: 2026, month: 6, day: 15, hour: 12, minute: 0, second: 0 };
    let trust = TrustStore { certs: vec![issuer.clone()] };
    let doc = Document::new_empty();
    let cache = DigestCache::default();

    // Unbound candidates: 1 kept, 1 unreadable lock, and > MAX_UNBOUND_CANDIDATES.
    for (count, bad_lock, expect_status) in
        [(1usize, false, Status::Valid), (1usize, true, Status::Unknown), (MAX_UNBOUND_CANDIDATES + 1, false, Status::Unknown)]
    {
        let build = |covered: usize| {
            let mut pdf =
                pdfcraft_testkit::Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R /AcroForm 3 0 R >>").obj("<< /Type /Pages /Kids [] /Count 0 >>");
            let refs: Vec<String> = (0..count).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
            pdf = pdf.obj(format!("<< /Fields [{}] >>", refs.join(" ")));
            let lock_str = if bad_lock { " /Lock 1" } else { "" };
            for i in 0..count {
                let v_num = 5 + i * 2;
                pdf = pdf.obj(format!("<< /FT /Sig /T (Other{i}) /V {v_num} 0 R{lock_str} >>"));
                pdf = pdf.obj(format!("<< /Type /Sig /ByteRange [0 1 2 {:06}] >>", covered.saturating_sub(2)));
            }
            pdf.build()
        };
        let probe = build(1000);
        let rev1 = build(probe.len());
        assert_eq!(rev1.len(), probe.len());
        let mut full = rev1.clone();
        full.extend_from_slice(b"% trailing comment\n");
        let doc_now = Document::open(std::sync::Arc::new(full.clone())).expect("open");
        let mut info = blank_info();
        info.field = "UnboundField".into();
        finish_validation(
            SignatureValidation { doc: &doc_now, bytes: &full, trust: &trust, info: &mut info, cache: &DigestCache::default() },
            VerifiedSignature {
                covered: rev1.len(),
                certificate: issuer.clone(),
                embedded: &[],
                cms_time: Some(issuer.not_before),
                unverified_time: None,
            },
        );
        assert_eq!(info.status, expect_status);
    }

    // validate_doc_timestamp: bad gap delimiters, non-hex gap, and Allowed modification.
    let (bytes, v) = make_bytes_and_dict("ETSI.RFC3161", "00", '[', ']');
    let mut info = blank_info();
    validate_doc_timestamp(&doc, &bytes, &v, &mut info, &cache, &trust);
    assert_eq!(info.status, Status::Invalid);

    let (bytes, v) = make_bytes_and_dict("ETSI.RFC3161", "ZZ", '<', '>');
    let mut info = blank_info();
    validate_doc_timestamp(&doc, &bytes, &v, &mut info, &cache, &trust);
    assert_eq!(info.status, Status::Invalid);

    let base_pdf = pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>")
        .build();
    let base_doc = Document::open(std::sync::Arc::new(base_pdf)).expect("open");
    struct LocalTsa<'a>(&'a crate::DigitalId, Time);
    impl crate::timestamp::TimestampAuthority for LocalTsa<'_> {
        fn timestamp(&self, request: &[u8]) -> Result<Vec<u8>, SignError> {
            let query = crate::timestamp::parse_request(request)?;
            crate::timestamp::respond(
                crate::timestamp::TimestampSigner { key: &self.0.key, certificate: &self.0.certificate, chain: &[], digest: DigestAlg::Sha256 },
                crate::timestamp::TimestampIssuance { query: &query, policy: "1.2.3.4", generation_time: self.1, serial: 1 },
            )
        }
    }
    let stamped = crate::pdf::timestamp_document(&base_doc, &LocalTsa(&id, now), "D:20260615120000Z")?;
    let stamped_doc = Document::open(std::sync::Arc::new(stamped)).expect("open stamped");
    let after = pdfcraft_cos::write_incremental(
        &stamped_doc,
        &pdfcraft_cos::SaveOptions { mod_date: Some("D:20260615120100Z".into()), ..pdfcraft_cos::SaveOptions::default() },
    )?;
    let after_doc = Document::open(std::sync::Arc::new(after.clone())).expect("open after");
    let listed = crate::pdf::list(&after_doc, &after, &trust);
    assert!(listed.iter().any(|s| matches!(s.modification, Modification::Allowed(_))));

    // signature_contents: duplicate /V ref, non-hex literal /Contents, standalone DocTimeStamp.
    let mut sc_doc = Document::new_empty();
    let mut v_hex = Dict::new();
    v_hex.set(b"Contents".to_vec(), Object::String(pdfcraft_cos::PdfString::literal(b"ZZZ".to_vec())));
    let vr = sc_doc.add(Object::Dict(v_hex));
    let mut f1 = Dict::new();
    f1.set(b"FT".to_vec(), Object::name("Sig"));
    f1.set(b"T".to_vec(), Object::String(pdfcraft_cos::PdfString::text("S1")));
    f1.set(b"V".to_vec(), Object::Ref(vr));
    let mut f2 = f1.clone();
    f2.set(b"T".to_vec(), Object::String(pdfcraft_cos::PdfString::text("S2")));
    let r1 = sc_doc.add(Object::Dict(f1));
    let r2 = sc_doc.add(Object::Dict(f2));
    let mut af = Dict::new();
    af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(r1), Object::Ref(r2)]));
    let root = sc_doc.root().expect("root");
    sc_doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).expect("set");
    let mut ts = Dict::new();
    ts.set(b"Type".to_vec(), Object::name("DocTimeStamp"));
    ts.set(b"SubFilter".to_vec(), Object::name("ETSI.RFC3161"));
    ts.set(b"Contents".to_vec(), Object::String(pdfcraft_cos::PdfString { bytes: vec![1, 2], hex: true }));
    sc_doc.add(Object::Dict(ts));
    assert_eq!(signature_contents(&sc_doc), vec![vec![1, 2]]);

    // validate_x509_rsa_sha1: /Cert as Array and missing /Cert.
    let mut arr_sig = Dict::new();
    arr_sig.set(b"Cert".to_vec(), Object::Array(vec![Object::String(pdfcraft_cos::PdfString::literal(other.certificate.raw.clone()))]));
    let mut info = blank_info();
    validate_x509_rsa_sha1(
        SignatureValidation { doc: &doc, bytes: b"pdf", trust: &trust, info: &mut info, cache: &cache },
        &arr_sig,
        (1, 2, 3),
        b"\x04\x04test",
    );
    assert_eq!(info.status, Status::Invalid);
    let mut info_nocert = blank_info();
    validate_x509_rsa_sha1(
        SignatureValidation { doc: &doc, bytes: b"pdf", trust: &trust, info: &mut info_nocert, cache: &cache },
        &Dict::new(),
        (1, 2, 3),
        b"\x04\x04test",
    );
    assert_eq!(info_nocert.status, Status::Invalid);
    Ok(())
}
