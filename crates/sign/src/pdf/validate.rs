use super::changes::classify_changes;
use super::listing::{DigestCache, nums, sig_fields, text};
use super::locks::{Locked, locked_fields};
use super::types::{Detail, Fill, Modification, Status, TrustStore, kind};
use super::{
    Certificate, Dict, DigestAlg, Document, HashSet, ObjRef, Object, SignError, SignatureInfo, SignedData, Time, build_chain, build_chain_noted,
};

struct SignatureValidation<'a> {
    doc: &'a Document,
    bytes: &'a [u8],
    trust: &'a TrustStore,
    info: &'a mut SignatureInfo,
    cache: &'a DigestCache,
}

struct VerifiedSignature<'a> {
    covered: usize,
    certificate: Certificate,
    embedded: &'a [Certificate],
    cms_time: Option<Time>,
    unverified_time: Option<Time>,
}

/// Most signature fields whose locks are compared for a signature that is not listed under any of
/// the fields ending its signed revision; past it the locks are left undecided. Each costs a walk of
/// the form, and a real revision ends with one signature.
const MAX_UNBOUND_CANDIDATES: usize = 4;

fn invalid(info: &mut SignatureInfo, why: Detail) {
    info.status = Status::Invalid;
    info.details.push(why);
}

// What can't be checked is unknown, not invalid: only data that is wrong or fails its check
// is "invalid".
fn unsupported(info: &mut SignatureInfo, why: &str) {
    info.status = Status::Unknown;
    // What is not supported yet is named by the reader, in its own words.
    info.details.push(Detail::of("PlutarchPages can't check this signature yet: {}.", Fill::Reason(why.to_owned())));
}

pub(super) fn unhex(s: &[u8]) -> Option<Vec<u8>> {
    let digits: Vec<u8> = s.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
    let val = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    digits.chunks(2).map(|p| Some(val(p[0])? << 4 | p.get(1).map_or(Some(0), |c| val(*c))?)).collect()
}

/// A document timestamp dictionary: `/SubFilter /ETSI.RFC3161`, typed `/DocTimeStamp`
/// (ISO 32000-2 §12.8.5) or, as older writers have it, `/Sig`.
pub(super) fn is_doc_timestamp(d: &Dict) -> bool {
    d.name(b"SubFilter") == Some(b"ETSI.RFC3161") && matches!(d.name(b"Type"), Some(b"DocTimeStamp" | b"Sig"))
}

/// The DocMDP permission level (`/P`, 1 to 3) that signature value `v` asks for in its `/Reference`,
/// or `None` when it asks for none.
fn docmdp_reference(doc: &Document, v: &Dict) -> Option<u8> {
    v.get(b"Reference")
        .map(|r| doc.resolve(r))
        .and_then(|r| r.as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|r| doc.resolve(&r).as_dict().cloned())
        .find(|r| r.name(b"TransformMethod") == Some(b"DocMDP"))
        .map(|r| r.get(b"TransformParams").map(|p| doc.resolve(p)).and_then(|p| p.as_dict().and_then(|p| p.int(b"P"))).unwrap_or(2).clamp(1, 3) as u8)
}

/// Whether the catalog's `/Perms /DocMDP` in `doc` is the signature dictionary `v`.
fn names_certification(doc: &Document, v: &Dict) -> bool {
    let Some(root) = doc.root() else { return false };
    let catalog = doc.get(root);
    let Some(perms) = catalog.as_dict().and_then(|c| c.get(b"Perms")).map(|p| doc.resolve(p)) else { return false };
    let Some(named) = perms.as_dict().and_then(|p| p.get(b"DocMDP")).map(|d| doc.resolve(d)) else { return false };
    named.as_dict() == Some(v)
}

/// Set `info.certify` from `doc`, the revision signature value `v` covers. A document has at most
/// one certification, the signature its catalog's `/Perms /DocMDP` names (ISO 32000-2, 12.8.2.2),
/// so a DocMDP reference in any other signature dictionary does not choose the permissions later
/// changes are judged by. Such a signature is checked as an approval signature, with a note.
fn set_certification(doc: &Document, v: &Dict, info: &mut SignatureInfo) {
    let asked = docmdp_reference(doc, v);
    info.certify = asked.filter(|_| names_certification(doc, v));
    let note = Detail::plain(
        "This signature carries certification permissions, but the document does not name it as its certification, so it is checked as an approval signature.",
    );
    info.details.retain(|d| *d != note);
    if asked.is_some() && info.certify.is_none() {
        info.details.push(note);
    }
}

pub(super) fn validate_into(doc: &Document, bytes: &[u8], trust: &TrustStore, v: &Dict, info: &mut SignatureInfo, cache: &DigestCache) {
    // A document timestamp can also be the value of a signature field (Documenso writes
    // `Timestamp_1` that way). Its `/Contents` is a bare RFC 3161 token, not a signature over the
    // document, so it must not be read as one.
    if is_doc_timestamp(v) {
        info.sub_filter = Some("ETSI.RFC3161".to_string());
        info.doc_timestamp = true;
        info.timestamp = true;
        validate_doc_timestamp(doc, bytes, v, info, cache, trust);
        return;
    }
    info.date = text(doc, v, b"M");
    info.reason = text(doc, v, b"Reason");
    info.location = text(doc, v, b"Location");
    info.contact = text(doc, v, b"ContactInfo");
    info.sub_filter = v.name(b"SubFilter").map(|s| String::from_utf8_lossy(s).into_owned());
    info.signer = text(doc, v, b"Name");
    set_certification(doc, v, info);
    // Byte ranges: [0 a b c] with the gap holding exactly the hex /Contents.
    let Some(br) = nums(doc, v, b"ByteRange").filter(|b| b.len() == 4 && b.iter().all(|x| *x >= 0.0)) else {
        return invalid(info, Detail::plain("The signature has no valid byte range."));
    };
    let [o0, l0, o1, l1] = [br[0] as usize, br[1] as usize, br[2] as usize, br[3] as usize];
    if o0 != 0 || o1 < l0 || o1.checked_add(l1).is_none_or(|end| end > bytes.len()) || o1 - l0 < 2 {
        return invalid(info, Detail::plain("The signature's byte range does not match the file."));
    }
    let gap = &bytes[l0..o1];
    if gap.first() != Some(&b'<') || gap.last() != Some(&b'>') {
        return invalid(info, Detail::plain("The signature's byte range does not exclude exactly its contents."));
    }
    let Some(contents) = unhex(&gap[1..gap.len() - 1]) else { return invalid(info, Detail::plain("The signature contents are not hexadecimal.")) };
    let covered = o1 + l1;
    info.signed_len = covered;
    // The signed revision's number: its cross-reference sections (1 for a reconstructed file).
    info.revision = cache.revision(doc, bytes, covered).map_or(1, |d| d.revisions().len().max(1));
    if info.sub_filter.as_deref() == Some("adbe.x509.rsa_sha1") {
        return validate_x509_rsa_sha1(SignatureValidation { doc, bytes, trust, info, cache }, v, (l0, o1, covered), &contents);
    }
    let sd = match SignedData::parse(&contents) {
        Ok(sd) => sd,
        Err(SignError::Unsupported(e)) => return unsupported(info, &e),
        // What the reader made of it goes in as it stands: it is a developer's detail, not a sentence.
        Err(e) => return invalid(info, Detail::of("The signature could not be read ({}).", Fill::Reason(e.to_string()))),
    };
    let s = &sd.signer;
    // A quirk is a whole sentence the reader words for itself, so it goes on the list in `WORDINGS`.
    info.details.extend(sd.quirks.iter().copied().map(Detail::plain));
    info.digest = Some(s.digest);
    info.timestamp = s.timestamp;
    let mut unverified_time = None;
    if let Some(raw) = &s.timestamp_token {
        match crate::timestamp::parse_token(raw) {
            Ok(t) => {
                let imprint = t.digest.digest(&[&s.signature]);
                if imprint != t.imprint {
                    info.details.push(Detail::plain("The signature's timestamp token does not cover the signature value."));
                } else {
                    // Only a token from a trusted authority (valid when it stamped) is trusted
                    // time; otherwise its time is reported but validation uses the signer's
                    // own claimed time, as without a timestamp.
                    let mut pool = crate::timestamp::token_certs(raw);
                    pool.extend(trust.certs.iter().cloned());
                    let tsa = t.signer_certificate();
                    let trusted_tsa = tsa
                        .as_ref()
                        .is_some_and(|c| c.valid_at(t.gen_time) && build_chain(c, &pool, Some(t.gen_time)).iter().any(|x| trust.trusts(x)));
                    if !trusted_tsa {
                        unverified_time = Some(t.gen_time);
                    } else if tsa.as_ref().is_some_and(Certificate::may_timestamp) {
                        info.timestamp_time = Some(t.gen_time);
                    } else {
                        info.details.push(Detail::plain("The timestamp authority's certificate is not issued for time stamping."));
                    }
                }
            }
            Err(e) => info.details.push(Detail::of("The signature's timestamp token could not be verified ({}).", Fill::Reason(e.to_string()))),
        }
    }
    // The digest the signature commits to.
    let content_digest = match &sd.content {
        // adbe.pkcs7.sha1: the document's SHA-1 digest is the signed content.
        Some(c) => {
            if *c != cache.digest(DigestAlg::Sha1, bytes, l0, o1, covered) {
                return invalid(info, Detail::plain("The document has been altered or corrupted since the signature was applied."));
            }
            s.digest.digest(&[c])
        }
        None => cache.digest(s.digest, bytes, l0, o1, covered),
    };
    // With signed attributes the signature is made over them, not over the document: their
    // message digest is what ties it to the signed bytes, and their content type says what those
    // bytes are (data, for a document). RFC 5652 §5.3 requires both.
    if s.signed_attrs.is_some() {
        match s.content_type.as_deref() {
            Some(crate::cms::DATA) => {}
            Some(_) => {
                return invalid(
                    info,
                    Detail::plain("The signature's signed attributes name a content type other than data, so it is not a signature of the document."),
                );
            }
            None => {
                info.details.push(Detail::plain("The signature's signed attributes have no content type, which CMS requires; it was read anyway."))
            }
        }
        if s.message_digest.is_none() {
            return invalid(
                info,
                Detail::plain("The signature's signed attributes have no message digest, so the signature does not cover the document."),
            );
        }
    }
    // A PDF signature signs data: the document, or (adbe.pkcs7.sha1) its digest. A content-type
    // attribute was checked above, and `SignedData::parse` refuses one that differs from
    // `eContentType`; without that attribute, `eContentType` is the only place that says so.
    if sd.econtent_type != crate::cms::DATA {
        let why = SignError::Malformed("CMS: the encapsulated content is not data".into());
        return invalid(info, Detail::of("The signature could not be read ({}).", Fill::Reason(why.to_string())));
    }
    if let Some(md) = &s.message_digest
        && *md != content_digest
    {
        return invalid(info, Detail::plain("The document has been altered or corrupted since the signature was applied."));
    }
    let Some(cert) = sd.signer_certificate().cloned() else {
        return invalid(info, Detail::plain("The signer's certificate is not in the signature."));
    };
    info.algorithm = Some(format!("{} with {}", cert.public_key.describe(), s.scheme_digest.unwrap_or(s.digest).name()));
    info.signer = Some(cert.display_name());
    let mut notes = Vec::new();
    match sd.verify_signature_noting(&cert, &content_digest, &mut notes) {
        // A note is a whole sentence the reader words for itself, like a quirk.
        Ok(true) => info.details.extend(notes.into_iter().map(Detail::plain)),
        Ok(false) => {
            info.certificate = Some(cert);
            return invalid(info, Detail::plain("The signature value does not match the signer's certificate: the signature is corrupt."));
        }
        Err(SignError::Unsupported(e)) => {
            info.certificate = Some(cert);
            return unsupported(info, &e);
        }
        Err(e) => {
            info.certificate = Some(cert);
            return invalid(info, Detail::of("The signature could not be checked ({}).", Fill::Reason(e.to_string())));
        }
    }
    finish_validation(
        SignatureValidation { doc, bytes, trust, info, cache },
        VerifiedSignature { covered, certificate: cert, embedded: &sd.certificates, cms_time: s.signing_time, unverified_time },
    );
}

/// The verdict once the signature value has been checked: chain and trust, the signing time
/// against the certificate's validity, and what later revisions changed.
fn finish_validation(context: SignatureValidation<'_>, verified: VerifiedSignature<'_>) {
    let SignatureValidation { doc, bytes, trust, info, cache } = context;
    let VerifiedSignature { covered, certificate: cert, embedded, cms_time, unverified_time } = verified;
    info.signing_time = cms_time.or_else(|| info.date.as_deref().and_then(Time::from_pdf));
    let mut pool = embedded.to_vec();
    pool.extend(trust.certs.iter().cloned());
    // The time the chain is judged at: trusted timestamp, else the signer's claimed time.
    let at = info.timestamp_time.or(info.signing_time);
    let (chain, refused) = build_chain_noted(&cert, &pool, at);
    let chain: Vec<Certificate> = chain.into_iter().cloned().collect();
    let trusted = chain.iter().any(|c| trust.trusts(c));
    info.chain = chain;
    info.certificate = Some(cert.clone());
    if let Some(why) = refused
        && !trusted
    {
        info.details.push(why);
    }
    // Revocation evidence embedded in the document security store, if any. A verified
    // revocation is final: later blocks must not soften the verdict.
    let signer = info.chain.first().cloned();
    let revocation = check_dss_revocation(doc, signer.as_ref(), &at, info);
    let revoked = revocation == DssRevocation::Revoked;
    // Changes after signing.
    let mut locks = Locked::Kept;
    info.modification = if covered == bytes.len() || bytes[covered..].iter().all(|b| b.is_ascii_whitespace() || *b == 0) {
        Modification::None
    } else {
        // The permissions are the signed revision's: a later one can rewrite `/P` (#1788) or the
        // catalog's `/Perms`. This signature is the one whose byte range ends that revision. A
        // revision that holds no such signature does not say which permissions apply, so what
        // came after it is judged as when the revision cannot be read: not permitted.
        let old = cache.revision(doc, bytes, covered);
        // Every field of the signed revision whose signature ends it; the one this signature is
        // listed under, when it is there, is the one it was made in.
        let mut ending: Vec<_> = old
            .as_ref()
            .map(|old| {
                sig_fields(old)
                    .into_iter()
                    .filter_map(|f| {
                        let v = f.signature(old)?;
                        nums(old, &v, b"ByteRange").is_some_and(|b| b.len() == 4 && b[2] + b[3] == covered as f64).then_some((f, v))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let bound = ending.iter().position(|(f, _)| f.name == info.field);
        let candidates = match bound {
            Some(i) => vec![ending.swap_remove(i)],
            None => std::mem::take(&mut ending),
        };
        match (old, candidates.first()) {
            (Some(old), Some((field, v))) => {
                set_certification(&old, v, info);
                // The fields this signature locks, as the signed revision has them, against the
                // document now (#6757). Its locks are its own field's: when that field is not
                // among those ending the revision, any of them could be it, so a lock on any of
                // them leaves the check undecided rather than borrowing another field's. Each
                // candidate costs a walk of the form, so past a few the check is undecided too.
                locks = match bound {
                    Some(_) => locked_fields(doc, &old, field, v),
                    None if candidates.len() > MAX_UNBOUND_CANDIDATES => Locked::Unchecked,
                    None if candidates.iter().any(|(f, v)| locked_fields(doc, &old, f, v) != Locked::Kept) => Locked::Unchecked,
                    None => Locked::Kept,
                };
                match classify_changes(doc, Some(old), info.certify) {
                    Modification::Allowed(_) if locks == Locked::Changed => Modification::Disallowed(vec![kind::LOCKED_FIELD]),
                    Modification::Disallowed(mut kinds) if locks == Locked::Changed => {
                        kinds.push(kind::LOCKED_FIELD);
                        Modification::Disallowed(kinds)
                    }
                    m => m,
                }
            }
            _ => classify_changes(doc, None, info.certify),
        }
    };
    let mut problems = false;
    // The changes are handed over as the words they are, not stitched into the sentence, so an
    // interface can say both in its own language.
    match &info.modification {
        Modification::None => info.details.push(Detail::plain("This document has not been modified since this signature was applied.")),
        Modification::Allowed(kinds) => info.details.push(Detail::of(
            "The document has been modified since this signature was applied, but the changes are permitted ({}).",
            Fill::Changes(kinds.clone()),
        )),
        Modification::Disallowed(kinds) => {
            let said = Detail::of(
                "The document has been altered since this signature was applied in ways it does not permit ({}).",
                Fill::Changes(kinds.clone()),
            );
            info.status = Status::Invalid;
            info.details.push(said);
            problems = true;
        }
    }
    // A lock that could not be read or compared proves nothing either way: the changes may touch
    // a field it locks, so the signature is not Valid.
    if locks == Locked::Unchecked && !problems {
        info.details.push(Detail::of(
            "The signature could not be checked ({}).",
            Fill::Reason("the fields this signature locks could not all be compared with the signed version".into()),
        ));
        if !revoked {
            info.status = Status::Unknown;
        }
        problems = true;
    }
    if revocation == DssRevocation::Incomplete {
        if !problems {
            info.status = Status::Unknown;
        }
        problems = true;
    }
    if let Some(t) = info.timestamp_time.or(info.signing_time)
        && !cert.valid_at(t)
    {
        info.details.push(Detail::plain("The signer's certificate was not valid at the time of signing."));
        // A verified revocation already made the signature invalid; keep it that way.
        if !problems && !revoked {
            info.status = Status::Unknown;
        }
        problems = true;
    }
    if let Some(why) = cert.signing_problem() {
        info.details.push(why);
        if !problems && !revoked {
            info.status = Status::Unknown;
        }
        problems = true;
    }
    if !trusted {
        info.details.push(Detail::plain(
            "The signer's identity is unknown because it has not been included in your list of trusted certificates and none of its parent certificates are trusted certificates.",
        ));
        if !problems && !revoked {
            info.status = Status::Unknown;
        }
    } else {
        info.details.push(Detail::plain("The signer's identity is valid."));
        if !problems && !revoked {
            info.status = Status::Valid;
        }
    }
    if info.timestamp {
        info.details.push(Detail::plain("The signature includes an embedded timestamp."));
    } else {
        info.details.push(Detail::plain("Signing time is from the clock on the signer's computer."));
    }
    if let Some(t) = info.timestamp_time {
        info.details
            .push(Detail::of("The embedded timestamp token is valid and its authority is trusted; trusted time is {}.", Fill::Value(t.to_string())));
    } else if let Some(t) = unverified_time {
        info.details.push(Detail::of(
            "The signature carries an unverified timestamp ({}): the timestamp authority is not in your list of trusted certificates, so the signing time claimed by the signer is used instead.",
            Fill::Value(t.to_string()),
        ));
    }
}

/// Distinct evidence streams read from one `/DSS` array.
pub(crate) const MAX_DSS_ENTRIES: usize = 1024;

/// Decoded bytes read from one `/DSS` array; real CRLs and OCSP responses are kilobytes each.
pub(crate) const MAX_DSS_BYTES: usize = 64 << 20;

/// The decoded streams of the `/DSS` evidence array `key` (`/CRLs`, `/OCSPs`), one at a time so
/// each is checked before the next decodes: each stream once and within the evidence size cap,
/// at most [`MAX_DSS_ENTRIES`] distinct ones and [`MAX_DSS_BYTES`] together. A stream past a cap
/// sets [`DssEvidence::cut`] and ends the iteration.
pub(crate) struct DssEvidence<'a> {
    doc: &'a Document,
    items: std::vec::IntoIter<Object>,
    /// Object numbers read: `Document::get` resolves a reference by number, so `5 0 R` and `5 1 R`
    /// are one stream.
    seen: HashSet<u32>,
    /// Full references already tried, resolved or not.
    tried: HashSet<ObjRef>,
    taken: usize,
    left: usize,
    /// A cap stopped the array being read in full.
    pub(crate) cut: bool,
}

impl<'a> DssEvidence<'a> {
    pub(crate) fn new(doc: &'a Document, dss: &Dict, key: &[u8]) -> Self {
        let items = dss.get(key).map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned()).unwrap_or_default();
        DssEvidence { doc, items: items.into_iter(), seen: HashSet::new(), tried: HashSet::new(), taken: 0, left: MAX_DSS_BYTES, cut: false }
    }
}

impl Iterator for DssEvidence<'_> {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Vec<u8>> {
        if self.cut {
            return None;
        }
        // Repeats are skipped before the caps count anything, so repeating one stream cannot use
        // them up; the scan of the array itself is bounded by the parser's cap on array length.
        for item in self.items.by_ref() {
            // Resolved first: a reference to a generation the slot doesn't hold reads as null and
            // must not make a later, valid reference to the same object number a repeat.
            // A repeat is skipped before anything is resolved: a long chain of repeats costs no
            // lookups. The number is recorded only once the reference gave a stream.
            // Each full reference is tried once, so one that never reaches a stream (a cycle) costs
            // its lookups once, however often it is listed; `seen` keeps object numbers apart so a
            // dead generation can't hide a live one.
            if item.as_ref().is_some_and(|r| self.seen.contains(&r.num) || !self.tried.insert(r)) {
                continue;
            }
            let o = self.doc.resolve(&item);
            let Object::Stream(s) = o.as_ref() else { continue };
            if let Some(r) = item.as_ref() {
                self.seen.insert(r.num);
            }
            if self.taken >= MAX_DSS_ENTRIES {
                self.cut = true;
                return None;
            }
            self.taken += 1;
            // A stream past the evidence cap would not parse as evidence either.
            let Ok(bytes) = s.decoded_within(crate::revocation::MAX_EVIDENCE) else { continue };
            let Some(left) = self.left.checked_sub(bytes.len()) else {
                self.cut = true;
                return None;
            };
            self.left = left;
            return Some(bytes);
        }
        None
    }
}

/// What the catalog's `/DSS` says about the signer's certificate.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DssRevocation {
    /// Verified evidence revokes it.
    Revoked,
    /// A cap stopped the evidence being read in full, and what was read does not revoke it.
    Incomplete,
    /// All of the evidence was read, and none of it revokes it.
    NotRevoked,
}

/// Check the revocation evidence in the catalog's `/DSS` against the signer's chain at `at`.
/// Only evidence whose signature verifies against the issuer counts; returns whether the
/// certificate is revoked (which invalidates the signature), or whether a cap kept the check from
/// reading all of the evidence.
fn check_dss_revocation(doc: &Document, signer: Option<&Certificate>, at: &Option<Time>, info: &mut SignatureInfo) -> DssRevocation {
    use crate::revocation::{CertificateList, OcspResponse, RevocationStatus};
    let (Some(signer), Some(at)) = (signer, *at) else { return DssRevocation::NotRevoked };
    let Some(root) = doc.root() else { return DssRevocation::NotRevoked };
    let Some(dss) = doc.get(root).as_dict().and_then(|c| c.get(b"DSS").cloned()).map(|d| doc.resolve(&d)).and_then(|d| d.as_dict().cloned()) else {
        return DssRevocation::NotRevoked;
    };
    let issuer = info.chain.get(1).unwrap_or(signer);
    // A verified revocation wins; "good" from any covering evidence is reported, but never
    // contradicts a revocation.
    let mut revoked = None;
    let mut covered = false;
    let mut sources = Vec::new();
    let mut crls = DssEvidence::new(doc, &dss, b"CRLs");
    for r in crls.by_ref() {
        let Ok(list) = CertificateList::parse(&r) else { continue };
        sources.push("CRL");
        match list.check(signer, issuer, at) {
            RevocationStatus::Revoked { at } => {
                revoked = Some(at);
                break;
            }
            RevocationStatus::Good => covered = true,
            RevocationStatus::Unknown => {}
        }
    }
    let mut cut = crls.cut;
    if revoked.is_none() {
        let mut ocsps = DssEvidence::new(doc, &dss, b"OCSPs");
        for r in ocsps.by_ref() {
            let Ok(resp) = OcspResponse::parse(&r) else { continue };
            sources.push("OCSP");
            match resp.check(signer, issuer, at) {
                RevocationStatus::Revoked { at } => {
                    revoked = Some(at);
                    break;
                }
                RevocationStatus::Good => covered = true,
                RevocationStatus::Unknown => {}
            }
        }
        cut |= ocsps.cut;
    }
    match revoked {
        Some(at) => {
            info.status = Status::Invalid;
            // The evidence and the date go in together: one hole, so a reader can put the
            // sentence's parts in whatever order its language wants.
            info.details.push(Detail::of("The signer's certificate has been revoked ({}).", Fill::Value(format!("{}, {at}", sources.join(", ")))));
            DssRevocation::Revoked
        }
        // Evidence past a cap may revoke the certificate, so a partial check proves nothing.
        None if cut => {
            info.details.push(Detail::of(
                "The signature could not be checked ({}).",
                Fill::Reason("the /DSS holds more revocation evidence than PlutarchPages reads".into()),
            ));
            DssRevocation::Incomplete
        }
        None if covered => {
            info.details
                .push(Detail::plain("The document's embedded revocation information shows that the signer's certificate has not been revoked."));
            DssRevocation::NotRevoked
        }
        None => DssRevocation::NotRevoked,
    }
}

/// Validate a standalone document timestamp dictionary (`/ETSI.RFC3161`): the token must be
/// cryptographically valid and its message imprint must cover the file's signed bytes.
pub(super) fn validate_doc_timestamp(doc: &Document, bytes: &[u8], v: &Dict, info: &mut SignatureInfo, cache: &DigestCache, trust: &TrustStore) {
    info.date = text(doc, v, b"M");
    let Some(br) = nums(doc, v, b"ByteRange").filter(|b| b.len() == 4 && b.iter().all(|x| *x >= 0.0)) else {
        return invalid(info, Detail::plain("The timestamp has no valid byte range."));
    };
    let [o0, l0, o1, l1] = [br[0] as usize, br[1] as usize, br[2] as usize, br[3] as usize];
    if o0 != 0 || o1 < l0 || o1.checked_add(l1).is_none_or(|end| end > bytes.len()) || o1 - l0 < 2 {
        return invalid(info, Detail::plain("The timestamp's byte range does not match the file."));
    }
    let gap = &bytes[l0..o1];
    if gap.first() != Some(&b'<') || gap.last() != Some(&b'>') {
        return invalid(info, Detail::plain("The timestamp's byte range does not exclude exactly its contents."));
    }
    let Some(contents) = unhex(&gap[1..gap.len() - 1]) else {
        return invalid(info, Detail::plain("The timestamp contents are not hexadecimal."));
    };
    let covered = o1 + l1;
    info.signed_len = covered;
    info.revision = cache.revision(doc, bytes, covered).map_or(1, |d| d.revisions().len().max(1));
    let token = match crate::timestamp::parse_token(&contents) {
        Ok(t) => t,
        Err(e) => return invalid(info, Detail::of("The timestamp token could not be read ({}).", Fill::Reason(e.to_string()))),
    };
    info.digest = Some(token.digest);
    info.timestamp_time = Some(token.gen_time);
    info.algorithm = Some(format!("RFC 3161 timestamp ({})", token.digest.name()));
    let doc_digest = token.digest.digest(&[&bytes[..l0], &bytes[o1..covered]]);
    if doc_digest != token.imprint {
        return invalid(info, Detail::plain("The document has been altered or corrupted since the timestamp was applied."));
    }
    if let Some(cert) = token.signer_certificate() {
        info.signer = Some(cert.display_name());
        info.certificate = Some(cert.clone());
        if !cert.valid_at(token.gen_time) {
            info.status = Status::Unknown;
            info.details.push(Detail::plain("The timestamp authority's certificate was not valid at the time of timestamping."));
        }
        if !cert.may_timestamp() {
            info.status = Status::Unknown;
            info.details.push(Detail::plain("The timestamp authority's certificate is not issued for time stamping."));
        }
    }
    info.modification = if covered == bytes.len() || bytes[covered..].iter().all(|b| b.is_ascii_whitespace() || *b == 0) {
        Modification::None
    } else {
        classify_changes(doc, cache.revision(doc, bytes, covered), None)
    };
    match &info.modification {
        Modification::None => info.details.push(Detail::plain("This document has not been modified since this timestamp was applied.")),
        Modification::Allowed(kinds) => info.details.push(Detail::of(
            "The document has been modified since this timestamp was applied, but the changes are permitted ({}).",
            Fill::Changes(kinds.clone()),
        )),
        Modification::Disallowed(kinds) => {
            info.status = Status::Invalid;
            info.details.push(Detail::of(
                "The document has been altered since this timestamp was applied in ways it does not permit ({}).",
                Fill::Changes(kinds.clone()),
            ));
        }
    }
    if info.status != Status::Invalid {
        // An untrusted TSA is not proof of anything: the verdict stays Unknown, like an
        // ordinary signature from an unknown signer.
        let mut pool = crate::timestamp::token_certs(&contents);
        pool.extend(trust.certs.iter().cloned());
        // A trusted authority whose certificate was not valid at the time it stamped proves
        // nothing either (its detail is already recorded above): never upgrade that to Valid.
        // Nor does one whose certificate is not issued for time stamping.
        let may_stamp = token.signer_certificate().is_some_and(|c| c.valid_at(token.gen_time) && c.may_timestamp());
        let trusted_tsa = token.signer_certificate().is_some_and(|c| build_chain(&c, &pool, Some(token.gen_time)).iter().any(|x| trust.trusts(x)));
        if trusted_tsa && may_stamp {
            info.status = Status::Valid;
            info.details.push(Detail::plain("The timestamp token is valid and its authority is trusted."));
        } else if trusted_tsa {
            info.status = Status::Unknown;
        } else {
            info.status = Status::Unknown;
            info.details
                .push(Detail::plain("The timestamp token is valid, but the timestamp authority is not in your list of trusted certificates."));
        }
    }
}

/// The DER `/Contents` of every signature dictionary in the file (field signatures and
/// document timestamps), for `/VRI` keys and evidence selection.
pub(crate) fn signature_contents(doc: &Document) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut seen: HashSet<ObjRef> = HashSet::new();
    let mut add = |d: &Dict, r: Option<ObjRef>| {
        if let Some(r) = r
            && !seen.insert(r)
        {
            return;
        }
        let contents = d.get(b"Contents").map(|c| doc.resolve(c));
        let Some(s) = contents.as_deref().and_then(Object::as_string) else { return };
        // Hex strings decode to the DER when parsed; a literal string carries hex text.
        let der = if s.hex { Some(s.bytes.clone()) } else { unhex(&s.bytes) };
        if let Some(der) = der {
            out.push(der);
        }
    };
    for f in sig_fields(doc) {
        if let Some(v) = f.dict.get(b"V") {
            let d = doc.resolve(v);
            if let Some(dd) = d.as_dict() {
                add(dd, v.as_ref());
            }
        }
    }
    for (r, o) in doc.scan_objects() {
        let Some(d) = o.as_dict() else { continue };
        if is_doc_timestamp(d) {
            add(d, Some(r));
        }
    }
    out
}

/// `adbe.x509.rsa_sha1` (ISO 32000-2 §12.8.3.2, deprecated): `/Contents` is the PKCS #1
/// signature as a DER OCTET STRING over the SHA-1 digest of the byte ranges, and `/Cert` holds the
/// signer's certificate (then any others) as DER byte strings.
fn validate_x509_rsa_sha1(context: SignatureValidation<'_>, v: &Dict, (l0, o1, covered): (usize, usize, usize), contents: &[u8]) {
    let SignatureValidation { doc, bytes, trust, info, cache } = context;
    let certs: Vec<Certificate> = match v.get(b"Cert").map(|c| doc.resolve(c)).as_deref() {
        Some(Object::Array(a)) => a.iter().filter_map(|c| doc.resolve(c).as_string().map(|s| s.bytes.clone())).collect::<Vec<_>>(),
        Some(Object::String(s)) => vec![s.bytes.clone()],
        _ => Vec::new(),
    }
    .iter()
    .filter_map(|raw| Certificate::parse(raw).ok())
    .collect();
    let Some(cert) = certs.first().cloned() else { return invalid(info, Detail::plain("The signer's certificate is not in the signature.")) };
    let signature = match crate::der::Tlv::parse_ber(contents).and_then(|(t, _)| t.octets("signature").map(|o| o.into_owned())) {
        Ok(sig) => sig,
        // What the reader made of it goes in as it stands: it is a developer's detail, not a sentence.
        Err(e) => return invalid(info, Detail::of("The signature could not be read ({}).", Fill::Reason(e.to_string()))),
    };
    info.digest = Some(DigestAlg::Sha1);
    info.algorithm = Some(format!("{} with SHA-1", cert.public_key.describe()));
    info.signer = Some(cert.display_name());
    let digest = cache.digest(DigestAlg::Sha1, bytes, l0, o1, covered);
    let mut notes = Vec::new();
    match cert.public_key.verify_noting(crate::keys::Scheme::RsaPkcs1, DigestAlg::Sha1, &digest, &signature, &mut notes) {
        // A note is a whole sentence the reader words for itself, so it goes on the list in `WORDINGS`.
        Ok(true) => info.details.extend(notes.into_iter().map(Detail::plain)),
        Ok(false) => {
            info.certificate = Some(cert);
            return invalid(info, Detail::plain("The document has been altered or corrupted since the signature was applied."));
        }
        // Only what PdfCraft doesn't support yet is "can't check"; a key or value that is
        // malformed is a signature that doesn't verify (as on the CMS path).
        Err(SignError::Unsupported(e)) => {
            info.certificate = Some(cert);
            return unsupported(info, &e);
        }
        Err(e) => {
            info.certificate = Some(cert);
            return invalid(info, Detail::of("The signature could not be verified ({}).", Fill::Reason(e.to_string())));
        }
    }
    info.details.push(Detail::plain("The signature uses the legacy adbe.x509.rsa_sha1 format."));
    info.details.extend(DigestAlg::Sha1.weakness().map(Detail::plain));
    finish_validation(
        SignatureValidation { doc, bytes, trust, info, cache },
        VerifiedSignature { covered, certificate: cert, embedded: &certs, cms_time: None, unverified_time: None },
    );
}

#[cfg(test)]
mod x509_rsa_sha1_tests {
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
            Ok(der::seq(&[
                &der::tlv(tag::ENUMERATED, &[0]),
                &der::explicit(0, &der::seq(&[&der::oid("1.3.6.1.5.5.7.48.1.1"), &der::octets(&basic)])),
            ]))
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
}
