//! Rendering intents outside graphics states, collected during the implementation limits scan.

use std::collections::BTreeSet;

use pdfcraft_cos::Object;

use crate::gstate::INTENTS;

/// How many different names of each kind are reported.
const MAX_NAMES: usize = 8;
/// The longest name shown, in bytes.
const MAX_SHOWN: usize = 64;

/// The rendering intents given outside graphics states that aren't among [`INTENTS`].
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Findings {
    /// Names that content sets with `ri`.
    pub(crate) content: BTreeSet<String>,
    /// Content sets with `ri` a rendering intent that isn't a name.
    content_not_name: bool,
    /// Names that images, image XObjects and inline images, give as `/Intent`.
    image: BTreeSet<String>,
    image_not_name: bool,
}

impl Findings {
    fn name(found: &mut BTreeSet<String>, name: &[u8]) {
        if !INTENTS.contains(&name) && found.len() < MAX_NAMES {
            found.insert(String::from_utf8_lossy(name.get(..MAX_SHOWN).unwrap_or(name)).into_owned());
        }
    }

    pub(crate) fn image(&mut self, intent: Option<&Object>) {
        match intent {
            None | Some(Object::Null) => {}
            Some(Object::Name(n)) => Self::name(&mut self.image, n),
            _ => self.image_not_name = true,
        }
    }

    pub(crate) fn operator(&mut self, intent: Option<&Object>) {
        match intent {
            Some(Object::Name(n)) => Self::name(&mut self.content, n),
            _ => self.content_not_name = true,
        }
    }

    pub(crate) fn report(self, clause: &'static str, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>)) {
        for name in self.image {
            issue(clause, "An image has the rendering intent {}, which isn't a standard one", Some(name), None);
        }
        if self.image_not_name {
            issue(clause, "An image has a rendering intent that isn't a name", None, None);
        }
        for name in self.content {
            issue(clause, "Content sets the rendering intent {}, which isn't a standard one", Some(name), None);
        }
        if self.content_not_name {
            issue(clause, "Content sets a rendering intent that isn't a name", None, None);
        }
    }
}
