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

    // pkcs12_kdf across SHA-224/384/512, unsupported digest, and empty salt (RFC 7292 Appendix B.2 known answers).
    let pkcs12_kats: [(DigestAlg, &[u8], [u8; 16]); 4] = [
        (DigestAlg::Sha224, &salt2, [0xec, 0x39, 0x16, 0x42, 0xe0, 0x19, 0x2e, 0x17, 0x42, 0xc0, 0x8a, 0xa2, 0x22, 0x4e, 0xe0, 0xd7]),
        (DigestAlg::Sha384, &salt2, [0xad, 0x5a, 0xe4, 0xc4, 0xf8, 0xc6, 0xa8, 0xa9, 0xff, 0x82, 0x3d, 0xf8, 0x91, 0x3e, 0x81, 0xf4]),
        (DigestAlg::Sha512, &salt2, [0x38, 0x98, 0xe4, 0xb8, 0x8c, 0x81, 0xa0, 0x03, 0x34, 0xb6, 0x53, 0xe0, 0x8c, 0x76, 0xe4, 0x95]),
        (DigestAlg::Sha256, &[], [0x48, 0xb1, 0x2b, 0xa2, 0x50, 0x1a, 0x9c, 0xcd, 0x51, 0xf1, 0xa1, 0xea, 0xbd, 0x14, 0xde, 0xdc]),
    ];
    for (alg, salt, expected) in pkcs12_kats {
        assert_eq!(pkcs12_kdf(alg, pw.as_bytes(), salt, 1, 1, 16).as_slice(), &expected, "{alg:?}");
    }
    assert!(pkcs12_kdf(DigestAlg::Sha3_256, pw.as_bytes(), &salt2[..1], 1, 1, 16).is_empty());

    // Known-answer PBKDF2-HMAC derivation vectors (RFC 6070 / SHA-2 equivalents, c=1, dkLen=20).
    let kat_pw: Vec<u8> = [0x70u8, 0x61, 0x73, 0x73, 0x77, 0x6f, 0x72, 0x64].into_iter().map(std::hint::black_box).collect();
    let kat_salt: Vec<u8> = [0x73u8, 0x61, 0x6c, 0x74].into_iter().map(std::hint::black_box).collect();
    let pbkdf2_kats: [(DigestAlg, [u8; 20]); 5] = [
        (DigestAlg::Sha1, [0x0c, 0x60, 0xc8, 0x0f, 0x96, 0x1f, 0x0e, 0x71, 0xf3, 0xa9, 0xb5, 0x24, 0xaf, 0x60, 0x12, 0x06, 0x2f, 0xe0, 0x37, 0xa6]),
        (DigestAlg::Sha224, [0x3c, 0x19, 0x8c, 0xbd, 0xb9, 0x46, 0x4b, 0x78, 0x57, 0x96, 0x6b, 0xd0, 0x5b, 0x7b, 0xc9, 0x2b, 0xc1, 0xcc, 0x4e, 0x6e]),
        (DigestAlg::Sha256, [0x12, 0x0f, 0xb6, 0xcf, 0xfc, 0xf8, 0xb3, 0x2c, 0x43, 0xe7, 0x22, 0x52, 0x56, 0xc4, 0xf8, 0x37, 0xa8, 0x65, 0x48, 0xc9]),
        (DigestAlg::Sha384, [0xc0, 0xe1, 0x4f, 0x06, 0xe4, 0x9e, 0x32, 0xd7, 0x3f, 0x9f, 0x52, 0xdd, 0xf1, 0xd0, 0xc5, 0xc7, 0x19, 0x16, 0x09, 0x23]),
        (DigestAlg::Sha512, [0x86, 0x7f, 0x70, 0xcf, 0x1a, 0xde, 0x02, 0xcf, 0xf3, 0x75, 0x25, 0x99, 0xa3, 0xa5, 0x3d, 0xc4, 0xaf, 0x34, 0xc7, 0xa6]),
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

    // EncryptedData with constructed [0] OCTET STRING segments: real key/cert bags recover the identity and reject wrong password.
    let enc_alg = test_pbes2_alg(PBKDF2, None, AES128_CBC, &salt8, &iv16);
    let seg_key = pbkdf2(DigestAlg::Sha1, pw.as_bytes(), &salt8, 1, 16).unwrap();
    let cert_bag = der::seq(&[
        &der::oid(CERT_BAG),
        &der::explicit(0, &der::seq(&[&der::oid(X509_CERT), &der::explicit(0, &der::octets(&p12.certificate.raw))])),
    ]);
    let key_bag = der::seq(&[&der::oid(KEY_BAG), &der::explicit(0, p12.key.pkcs8())]);
    let seg_ct_raw = encrypt_cipher(Cipher::Aes128, &seg_key, &iv16, &der::seq(&[&cert_bag, &key_bag]));
    let seg_mid = seg_ct_raw.len() / 2;
    let seg_ct = der::tlv(tag::ctx(0), &[der::octets(&seg_ct_raw[..seg_mid]), der::octets(&seg_ct_raw[seg_mid..])].concat());
    let ed_seg = der::seq(&[&der::int(0), &der::seq(&[&der::oid(DATA), &enc_alg, &seg_ct])]);
    let ci_seg = der::seq(&[&der::oid(ENCRYPTED_DATA), &der::explicit(0, &ed_seg)]);
    let pfx_seg = der::seq(&[&der::int(3), &der::seq(&[&der::oid(DATA), &der::explicit(0, &der::octets(&der::seq(&[&ci_seg])))])]);
    let recovered = open(&pfx_seg, &pw).expect("constructed segmented EncryptedData must recover identity");
    assert_eq!(recovered.certificate.raw, p12.certificate.raw);
    let wrong_pw = dyn_text(&[0x77, 0x72, 0x6f, 0x6e, 0x67]);
    assert!(matches!(open(&pfx_seg, &wrong_pw), Err(SignError::WrongPassword)));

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

/// A file whose certificate is for another key is refused, not opened as a broken identity.
#[test]
fn a_certificate_for_another_key_is_refused() -> Result<(), SignError> {
    let pw = dyn_text(&[0x74, 0x65, 0x73, 0x74]);
    let ec = open(include_bytes!("../tests/data/ec-p256.p12"), &pw)?;
    let rsa = open(include_bytes!("../tests/data/rsa-aes.p12"), &pw)?;
    let mixed = DigitalId { key: rsa.key, certificate: ec.certificate, chain: Vec::new(), friendly_name: None };
    let file = write(&mixed, &pw)?;
    assert!(matches!(open(&file, &pw), Err(SignError::Malformed(why)) if why.contains("does not match")));
    // A SEQUENCE whose contents are not BER elements.
    assert!(open(&[0x30, 0x02, 0x04, 0x05], &pw).is_err());
    Ok(())
}
