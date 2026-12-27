//! A page's content streams rewritten one at a time: each stream keeps its own dictionary
//! (and so its marks, such as `/PCMark`), and only the streams that changed are replaced.

use pdfcraft_cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream};

use crate::EditError;

/// The decoded content streams of one page, in drawing order.
pub(crate) struct PageStreams {
    /// Each stream's object and dictionary.
    entries: Vec<(ObjRef, Dict)>,
    /// Each stream's decoded data, in the same order.
    pub(crate) data: Vec<Vec<u8>>,
}

impl PageStreams {
    /// The streams of `page_dict`'s `/Contents`, decoded strictly within `budget` (resolving
    /// indirect `/DecodeParms`). `None` when one of them is not a stream, is damaged, or exceeds
    /// `budget`: rewriting the others would draw the page differently, so the page is left alone.
    /// A page without content has no streams.
    pub(crate) fn read(doc: &Document, page_dict: &Dict, budget: &mut DecodeBudget) -> Option<Self> {
        let refs: Vec<Object> = match page_dict.get(b"Contents") {
            None => Vec::new(),
            Some(c) => match &*doc.resolve(c) {
                Object::Array(a) => a.clone(),
                _ => vec![c.clone()],
            },
        };
        let mut entries = Vec::with_capacity(refs.len());
        let mut data = Vec::with_capacity(refs.len());
        for e in &refs {
            let r = e.as_ref()?;
            let (dict, bytes) = match &*doc.get(r) {
                Object::Stream(s) => (s.dict.clone(), budget.decode_strict(doc, s).ok()?),
                _ => return None,
            };
            data.push(bytes);
            entries.push((r, dict));
        }
        Some(Self { entries, data })
    }

    /// Put `new` in place of the streams that changed (`None` keeps a stream as it is). Each
    /// replacement is a new object with the old dictionary (minus its encoding), so a stream
    /// another page shares is not touched. Returns whether anything changed.
    pub(crate) fn write(self, doc: &mut Document, page: ObjRef, new: Vec<Option<Vec<u8>>>) -> Result<bool, EditError> {
        if new.iter().all(Option::is_none) {
            return Ok(false);
        }
        let mut refs: Vec<Object> = Vec::with_capacity(self.entries.len());
        for (i, (r, dict)) in self.entries.into_iter().enumerate() {
            match new.get(i).and_then(Option::as_ref) {
                Some(bytes) => {
                    let mut dict = dict;
                    for k in [&b"Length"[..], b"Filter", b"DecodeParms", b"DL"] {
                        dict.remove(k);
                    }
                    refs.push(Object::Ref(doc.add(Object::Stream(Stream::flate(dict, bytes)))));
                }
                None => refs.push(Object::Ref(r)),
            }
        }
        let contents = match <[Object; 1]>::try_from(refs) {
            Ok([one]) => one,
            Err(many) => Object::Array(many),
        };
        doc.update_dict(page, |d| d.set(b"Contents".to_vec(), contents))?;
        Ok(true)
    }
}

#[cfg(test)]
mod cov_tests {
    use super::{DecodeBudget, Dict, Document, Object, PageStreams, Stream};

    #[test]
    fn read_returns_none_when_contents_ref_is_not_stream() {
        let mut doc = Document::new_empty();
        let non_stream = doc.add(Object::Null);
        let mut page = Dict::new();
        page.set(b"Contents".to_vec(), Object::Ref(non_stream));
        assert!(PageStreams::read(&doc, &page, &mut DecodeBudget::page()).is_none());

        // Shared decode budget across `/Contents` streams, non-identity indirect `/DecodeParms`, and strict damage check.
        let r1 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"q Q q Q ")));
        let r2 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"q Q q Q ")));
        page.set(b"Contents".to_vec(), Object::Array(vec![Object::Ref(r1), Object::Ref(r2)]));
        assert!(PageStreams::read(&doc, &page, &mut DecodeBudget::new(16, 0)).is_some());
        assert!(PageStreams::read(&doc, &page, &mut DecodeBudget::new(15, 0)).is_none());

        let parms = doc.add(Object::Dict(Dict::from_iter([(b"Predictor".to_vec(), Object::Int(12)), (b"Columns".to_vec(), Object::Int(8))])));
        let mut pred_stream = Stream::flate(Dict::new(), b"\x02q Q q Q ");
        pred_stream.dict.set(b"DecodeParms".to_vec(), Object::Ref(parms));
        let pred_ref = doc.add(Object::Stream(pred_stream));
        page.set(b"Contents".to_vec(), Object::Ref(pred_ref));
        let pred_read = PageStreams::read(&doc, &page, &mut DecodeBudget::page()).expect("indirect DecodeParms");
        assert_eq!(pred_read.data, vec![b"q Q q Q ".to_vec()]);

        let mut damaged = Stream::flate(Dict::new(), b"0 0 m 10 10 l S 20 20 l S 30 30 l S");
        let mut cut = damaged.raw.to_vec();
        cut.truncate(cut.len() / 2);
        damaged.raw = cut.into();
        let bad = doc.add(Object::Stream(damaged));
        page.set(b"Contents".to_vec(), Object::Ref(bad));
        assert!(PageStreams::read(&doc, &page, &mut DecodeBudget::page()).is_none());
    }
}
