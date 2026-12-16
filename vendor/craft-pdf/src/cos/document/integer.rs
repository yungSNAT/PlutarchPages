use super::{Document, Lexer, Object, XrefEntry};

// Include the header and terminator in the budget. Do not let truncation turn a long number
// into a different integer, or the first number of a reference into its value.
fn scalar(data: &[u8], offset: usize, header: Option<u32>) -> Option<Object> {
    let rest = data.get(offset..)?;
    let window = &rest[..rest.len().min(256)];
    let mut lexer = Lexer::new(window, 0);
    if let Some(number) = header {
        lexer.skip_ws();
        if std::str::from_utf8(lexer.token()).ok()?.parse::<u32>().ok()? != number {
            return None;
        }
        lexer.skip_ws();
        std::str::from_utf8(lexer.token()).ok()?.parse::<u16>().ok()?;
        if !lexer.eat_keyword(b"obj") {
            return None;
        }
    }
    lexer.skip_ws();
    if !matches!(window.get(lexer.pos)?, b'+' | b'-' | b'0'..=b'9') {
        return None;
    }
    let value = lexer.object().ok()?;
    if header.is_some() {
        if !lexer.eat_keyword(b"endobj") {
            return None;
        }
    } else {
        lexer.skip_ws();
        if lexer.pos != rest.len() {
            return None;
        }
    }
    (lexer.pos < window.len() || rest.len() == window.len()).then_some(value)
}

impl Document {
    /// An integer for inventory metadata. Never parse a referenced array, dictionary or string
    /// to find out that it isn't a number. Damaged offsets and oversized tokens are refused.
    pub fn resolve_integer(&self, value: &Object) -> Option<i64> {
        let Object::Ref(mut reference) = *value else { return value.as_int() };
        for _ in 0..=32 {
            let file_value;
            let edited;
            let value = if self.overlay.contains_key(&reference.num) {
                edited = self.try_get_reference(reference).ok()?;
                &*edited
            } else {
                super::state::note_read(reference.num, None);
                if !self.reference_matches(reference) {
                    return None;
                }
                file_value = match self.xref_entry(reference.num)? {
                    XrefEntry::InFile { offset, .. } => {
                        let off = usize::try_from(offset).ok()?;
                        let at = |start| scalar(&self.data, start, Some(reference.num));
                        at(off).or_else(|| if self.header_offset == 0 { None } else { at(off.checked_add(self.header_offset)?) })?
                    }
                    XrefEntry::InStream { stream, index } => {
                        // Use the reader's decoded stream limit and shared index. Only inspect
                        // the selected member's prefix, never materialise the member itself.
                        let data = self.objstm(stream).ok()?;
                        let i = usize::try_from(index).ok()?;
                        let (num, off) = (*data.index.get(i)?)?;
                        if num != reference.num {
                            return None;
                        }
                        let end = match data.index.get(i + 1) {
                            Some(next) => next.as_ref()?.1,
                            None => data.data.len(),
                        };
                        scalar(data.data.get(off..end)?, 0, None)?
                    }
                    XrefEntry::Free { .. } => return None,
                };
                &file_value
            };
            match value {
                Object::Ref(next) => reference = *next,
                _ => return value.as_int(),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cos::{ObjRef, testkit::Pdf};

    #[test]
    fn scalar_reads_leave_large_containers_out_of_the_cache() {
        let bytes = Pdf::new()
            .obj("<< /Type /Catalog >>")
            .obj(format!("[{}]", "7 ".repeat(50_000)))
            .obj("4 0 R")
            .obj("+19")
            .obj(format!("{}42", " ".repeat(300)))
            .build();
        let mut doc = Document::open(bytes.into()).unwrap();
        let read = |n| Object::Ref(ObjRef::new(n, 0));
        assert_eq!(doc.resolve_integer(&read(2)), None);
        assert!(!doc.cache.lock().unwrap().contains_key(&2));
        assert_eq!(doc.resolve_integer(&read(3)), Some(19));
        assert_eq!(doc.resolve_integer(&Object::Ref(ObjRef::new(4, 1))), None);
        assert_eq!(doc.resolve_integer(&read(5)), None);
        doc.set(ObjRef::new(4, 0), Object::Int(23));
        assert_eq!(doc.resolve_integer(&read(3)), Some(23));
        doc.set(ObjRef::new(4, 0), read(3));
        assert_eq!(doc.resolve_integer(&read(3)), None);
    }
}
