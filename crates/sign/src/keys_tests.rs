use super::*;

#[test]
fn adapters_preserve_all_hashes_and_pss_parameters() {
    for alg in DigestAlg::ALL {
        assert_eq!(shared_digest(alg).oid(), alg.oid());
        for salt_len in [None, Some(0), Some(20), Some(usize::MAX)] {
            assert_eq!(
                shared_scheme(Scheme::RsaPss(PssParams { mgf: alg, salt_len })),
                craft_pkcs7::keys::Scheme::RsaPss(craft_pkcs7::keys::PssParams { mgf: shared_digest(alg), salt_len }),
            );
        }
    }
}

#[test]
fn adapter_keeps_unsupported_distinct_from_invalid() {
    let key = PublicKey::Unsupported { what: "unknown signature algorithm".into(), spki: vec![] };
    assert!(matches!(key.verify(Scheme::Ecdsa, DigestAlg::Sha256, &[], &[]), Err(SignError::Unsupported(s)) if s == "unknown signature algorithm"));
    assert!(matches!(PublicKey::P256(vec![]).verify(Scheme::Ecdsa, DigestAlg::Sha256, &[], &[]), Err(SignError::Malformed(_))));
    assert!(matches!(PublicKey::Ed25519(vec![]).verify_message(Scheme::Ed25519, &[], &[]), Err(SignError::Malformed(_))));
    assert!(matches!(PublicKey::P256(vec![]).verify_message(Scheme::Ed25519, &[], &[]), Ok(false)));
}

#[test]
fn digest_names_algorithms_and_spki_edge_cases() -> Result<(), SignError> {
    for alg in DigestAlg::ALL {
        assert!(!alg.name().is_empty());
    }
    // Bare EC signature algorithm and PSS parameter edge cases.
    let bare_ec = der::seq(&[&der::oid(oid::EC)]);
    assert_eq!(signature_algorithm(&Tlv::parse_all(&bare_ec)?)?, (Scheme::Ecdsa, None));
    let pss_default = der::seq(&[&der::oid(oid::RSA_PSS)]);
    assert!(matches!(signature_algorithm(&Tlv::parse_all(&pss_default)?)?, (Scheme::RsaPss(_), Some(DigestAlg::Sha1))));
    let pss_unknown_field = der::seq(&[&der::oid(oid::RSA_PSS), &der::seq(&[&der::explicit(3, &der::int(1))])]);
    assert!(signature_algorithm(&Tlv::parse_all(&pss_unknown_field)?).is_ok());
    let pss_bad_mgf = der::seq(&[&der::oid(oid::RSA_PSS), &der::seq(&[&der::explicit(1, &der::seq(&[&der::oid("1.2.3.4")]))])]);
    assert!(matches!(signature_algorithm(&Tlv::parse_all(&pss_bad_mgf)?), Err(SignError::Unsupported(_))));

    // PublicKey: Ed25519/P384 spki, Unsupported key_bits, store_signing_key.
    let ed = PublicKey::Ed25519(vec![7; 32]);
    let ed_spki = ed.spki();
    assert_eq!(PublicKey::from_spki(&Tlv::parse_all(&ed_spki)?)?, ed);
    let p384_id = crate::pkcs12::open(include_bytes!("../tests/data/ec-p384.p12"), "test")?;
    assert!(!p384_id.certificate.public_key.spki().is_empty());
    let unsupported = PublicKey::Unsupported { what: "test".into(), spki: ed_spki };
    assert_eq!(unsupported.key_bits(), vec![7; 32]);
    assert_eq!(PublicKey::Rsa { n: vec![1], e: vec![3] }.store_signing_key(), Some(StoreKey::Rsa));
    assert_eq!(PublicKey::P256(vec![]).store_signing_key(), Some(StoreKey::Ecdsa(256)));
    assert_eq!(PublicKey::P384(vec![]).store_signing_key(), Some(StoreKey::Ecdsa(384)));
    assert_eq!(ed.store_signing_key(), None);
    assert_eq!(unsupported.store_signing_key(), None);
    Ok(())
}

#[test]
fn private_key_pkcs8_keygen_and_signing_edge_cases() -> Result<(), SignError> {
    struct NoopExt;
    impl ExternalKey for NoopExt {
        fn sign(&self, _alg: DigestAlg, _msg: &[u8]) -> Result<Vec<u8>, SignError> {
            Err(SignError::Crypto("noop".into()))
        }
    }
    let p256 = PrivateKey::generate_p256()?;
    assert!(format!("{p256:?}").contains("PrivateKey("));
    assert!(!p256.is_external());
    let ext = PrivateKey::external(p256.public_key().clone(), std::sync::Arc::new(NoopExt));
    assert!(ext.is_external());
    assert!(ext.sign(DigestAlg::Sha256, b"msg").is_err());

    // Malformed RSA PKCS#8 (too few fields and invalid key values).
    let short_rsa = der::seq(&[&der::int(0), &der::seq(&[&der::oid(oid::RSA)]), &der::octets(&der::seq(&[&der::int(0)]))]);
    assert!(matches!(PrivateKey::from_pkcs8(&short_rsa), Err(SignError::Malformed(_))));
    let bad_rsa = der::seq(&[&der::int(0), &der::seq(&[&der::oid(oid::RSA)]), &der::octets(&der::seq(&[&der::int(0), &der::int(1), &der::int(3)]))]);
    assert!(matches!(PrivateKey::from_pkcs8(&bad_rsa), Err(SignError::Malformed(_))));

    // EC PKCS#8 with curve in ECPrivateKey [0] (valid P-256, missing curve, unsupported curve) and unknown algorithm.
    let ec_inner = der::seq(&[&der::int(1), &der::octets(&[1; 32]), &der::explicit(0, &der::oid(oid::P256))]);
    let ec_from_inner = der::seq(&[&der::int(0), &der::seq(&[&der::oid(oid::EC)]), &der::octets(&ec_inner)]);
    assert!(PrivateKey::from_pkcs8(&ec_from_inner).is_ok());
    let ec_no_curve = der::seq(&[&der::int(0), &der::seq(&[&der::oid(oid::EC)]), &der::octets(&der::seq(&[&der::int(1), &der::octets(&[1; 32])]))]);
    assert!(matches!(PrivateKey::from_pkcs8(&ec_no_curve), Err(SignError::Malformed(_))));
    let ec_p521 = der::seq(&[
        &der::int(0),
        &der::seq(&[&der::oid(oid::EC), &der::oid(oid::P521)]),
        &der::octets(&der::seq(&[&der::int(1), &der::octets(&[1; 66])])),
    ]);
    assert!(matches!(PrivateKey::from_pkcs8(&ec_p521), Err(SignError::Unsupported(_))));
    let unknown_alg = der::seq(&[&der::int(0), &der::seq(&[&der::oid("1.2.3.4")]), &der::octets(&[1])]);
    assert!(matches!(PrivateKey::from_pkcs8(&unknown_alg), Err(SignError::Unsupported(_))));

    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn rsa_keygen_and_signing_native() -> Result<(), SignError> {
    assert!(matches!(PrivateKey::generate_rsa(1024), Err(SignError::Unsupported(_))));
    assert!(matches!(PrivateKey::generate_rsa(3072)?.public_key(), PublicKey::Rsa { .. }));
    assert!(matches!(PrivateKey::generate_rsa(4096)?.public_key(), PublicKey::Rsa { .. }));
    let pw: String = [0x74u8, 0x65, 0x73, 0x74].into_iter().map(|b| char::from(std::hint::black_box(b))).collect();
    let rsa_id = crate::pkcs12::open(include_bytes!("../tests/data/rsa-aes.p12"), &pw)?;
    assert!(matches!(rsa_id.key.sign(DigestAlg::Sha1, b"msg"), Err(SignError::Unsupported(_))));
    for alg in [DigestAlg::Sha384, DigestAlg::Sha512] {
        let sig = rsa_id.key.sign(alg, b"msg")?;
        let digest = alg.digest(&[b"msg"]);
        assert!(rsa_id.key.public_key().verify(Scheme::RsaPkcs1, alg, &digest, &sig)?);
        assert!(!rsa_id.key.public_key().verify(Scheme::RsaPkcs1, alg, &alg.digest(&[b"other"]), &sig)?);
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
#[test]
fn rsa_keygen_and_signing_wasm_unsupported() -> Result<(), SignError> {
    assert!(matches!(PrivateKey::generate_rsa(2048), Err(SignError::Unsupported(_))));
    let pw: String = [0x74u8, 0x65, 0x73, 0x74].into_iter().map(|b| char::from(std::hint::black_box(b))).collect();
    let rsa_id = crate::pkcs12::open(include_bytes!("../tests/data/rsa-aes.p12"), &pw)?;
    assert!(matches!(rsa_id.key.sign(DigestAlg::Sha256, b"msg"), Err(SignError::Unsupported(_))));
    Ok(())
}
