use super::*;

struct HugeTsa<'a> {
    id: &'a DigitalId,
    calls: std::sync::atomic::AtomicUsize,
}

impl crate::timestamp::TimestampAuthority for HugeTsa<'_> {
    fn timestamp(&self, request: &[u8]) -> Result<Vec<u8>, SignError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let query = crate::timestamp::parse_request(request)?;
        let gen_time = crate::Time { year: 2026, month: 6, day: 15, hour: 12, minute: 0, second: 0 };
        let chain: Vec<Certificate> = (1u8..=80)
            .map(|s| Certificate::self_signed(&self.id.certificate.subject, &self.id.key, gen_time, 1, &[s]).expect("self-signed cert"))
            .collect();
        crate::timestamp::respond(
            crate::timestamp::TimestampSigner { key: &self.id.key, certificate: &self.id.certificate, chain: &chain, digest: DigestAlg::Sha256 },
            crate::timestamp::TimestampIssuance { query: &query, policy: "1.2.3.4", generation_time: gen_time, serial: 1 },
        )
    }
}

fn one_page_doc() -> Document {
    let bytes = pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>")
        .build();
    Document::open(std::sync::Arc::new(bytes)).expect("open blank pdf")
}

#[test]
fn signing_and_appearance_edge_cases() -> Result<(), SignError> {
    let id = crate::pkcs12::open(include_bytes!("../../tests/data/ec-p256.p12"), "test")?;

    // display_date without timezone suffix.
    assert_eq!(display_date("D:20261002140311"), "2026.10.02 14:03:11");

    // Appearance with name=false, graphic=None, non-WinAnsi + newline in reason, and non-finite rect with turn=90.
    let mut doc = Document::new_empty();
    let opts = SignOptions {
        date: "D:20261002140311Z".into(),
        appearance: Appearance { name: false, reason: true, ..Appearance::default() },
        reason: Some("Zażółć\nline2".into()),
        ..SignOptions::default()
    };
    let _ = appearance(&mut doc, [0.0, 0.0, 200.0, 60.0], 0, "Signer", &id.certificate, &opts)?;
    let _ = appearance(&mut doc, [0.0, 0.0, f64::INFINITY, 60.0], 90, "Signer", &id.certificate, &opts)?;

    // Sign with indirect AcroForm /Fields array, then reopen and cryptographically validate it.
    let mut doc = one_page_doc();
    let fields_ref = doc.add(Object::Array(Vec::new()));
    let mut af = Dict::new();
    af.set(b"Fields".to_vec(), Object::Ref(fields_ref));
    let root = doc.root().expect("catalog");
    doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).expect("set AcroForm");
    let signed = sign(&doc, &id, &SignOptions { date: "D:20261002140311Z".into(), ..SignOptions::default() })?;
    let signed_doc = Document::open(std::sync::Arc::new(signed.clone())).expect("reopen signed pdf");
    let trust = crate::pdf::TrustStore { certs: vec![id.certificate.clone()] };
    let sigs = crate::pdf::list(&signed_doc, &signed, &trust);
    assert_eq!(sigs.len(), 1);
    assert!(sigs[0].signed);
    assert_eq!(sigs[0].status, crate::pdf::Status::Valid);
    assert_eq!(sigs[0].modification, crate::pdf::Modification::None);
    assert_eq!(sigs[0].certificate.as_ref(), Some(&id.certificate));

    // Oversized (but valid) timestamp token fails placeholder check in both sign_with_timestamp and timestamp_document.
    let tsa = HugeTsa { id: &id, calls: std::sync::atomic::AtomicUsize::new(0) };
    let probe_q = crate::timestamp::TimestampQuery::new(DigestAlg::Sha256, DigestAlg::Sha256.digest(&[b"probe"]))?;
    let probe_resp = crate::timestamp::TimestampAuthority::timestamp(&tsa, &probe_q.encode()?)?;
    let probe_tok = crate::timestamp::parse_response(&probe_resp, &probe_q)?;
    assert!(probe_tok.raw.len() > TOKEN_RESERVE);
    assert!(matches!(
        sign_with_timestamp(&doc, &id, &SignOptions { date: "D:20261002140311Z".into(), ..SignOptions::default() }, &tsa),
        Err(SignError::Pdf(msg)) if msg == "the signature does not fit its placeholder"
    ));
    assert!(matches!(
        timestamp_document(&doc, &tsa, "D:20261002140311Z"),
        Err(SignError::Pdf(msg)) if msg == "the timestamp token does not fit its placeholder"
    ));

    // timestamp_document refuses pending encryption change without contacting the TSA.
    let mut enc_doc = one_page_doc();
    enc_doc
        .set_encryption(&pdfcraft_cos::NewEncryption {
            algorithm: pdfcraft_cos::Algorithm::Aes128,
            user_password: "user",
            owner_password: "owner",
            permissions: -1,
            encrypt_metadata: true,
            seed: [29; 32],
        })
        .expect("set encryption");
    let calls_before = tsa.calls.load(std::sync::atomic::Ordering::Relaxed);
    assert!(matches!(
        timestamp_document(&enc_doc, &tsa, "D:20261002140311Z"),
        Err(SignError::Pdf(msg)) if msg == "save the document's new security settings before signing it"
    ));
    assert_eq!(tsa.calls.load(std::sync::atomic::Ordering::Relaxed), calls_before);
    Ok(())
}
