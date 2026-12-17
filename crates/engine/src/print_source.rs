// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A document's snapshot for printing, owned so a print can be built off the UI thread: pages
//! going as pictures can take minutes to render.

use std::sync::Arc;

use pdfcraft_sign::{SignatureInfo, StatusCaptions};

use crate::export::ExportSource;
use crate::{EditError, LOW_RESOLUTION_PRINT_DPI, guard, print, print_layer_states, print_raster, set_default_layer_state};

/// What [`crate::Session::print_source`] took of a document.
pub struct PrintSource {
    /// What Print as image draws from, and the renderer's configuration.
    pub(crate) export: ExportSource,
    /// The working copy of a document with an editor.
    pub(crate) working: Option<pdfcraft_cos::Document>,
    pub(crate) bytes: Arc<Vec<u8>>,
    pub(crate) password: Option<String>,
    /// The layers as shown.
    pub(crate) layers: Vec<pdfcraft_render::Layer>,
    /// The Layers panel or an action has changed one of `layers`.
    pub(crate) layers_changed: bool,
    /// Table 22, bit 12 clear: only a low-level representation may be printed.
    pub(crate) low_resolution_only: bool,
    /// The signatures, to print their states as the screen shows them.
    pub(crate) signatures: Arc<Vec<SignatureInfo>>,
    pub(crate) captions: Arc<StatusCaptions>,
}

/// A print-ready PDF.
pub struct Printed {
    pub bytes: Vec<u8>,
    /// The pages (0-based) that went as pictures for [`print::Settings::type3_raster`].
    pub type3_pages: Vec<usize>,
}

impl Printed {
    fn checked((bytes, sheets): (Vec<u8>, usize), type3_pages: Vec<usize>) -> Result<Self, EditError> {
        let bytes = Arc::new(bytes);
        crate::doc_state::check_copy(&bytes, None, None, sheets).map_err(EditError::Print)?;
        Ok(Self { bytes: Arc::unwrap_or_clone(bytes), type3_pages })
    }
}

/// Render each source page once, retaining its first position and all requested repetitions.
fn raster_pages(pages: &[usize]) -> (std::borrow::Cow<'_, [usize]>, Vec<usize>) {
    if pages.is_sorted_by(|a, b| a < b) {
        return (std::borrow::Cow::Borrowed(pages), (0..pages.len()).collect());
    }
    let dense = pages.iter().copied().max().unwrap_or(0).saturating_add(1).min(pages.len());
    let mut distinct = Vec::with_capacity(dense);
    let mut order = Vec::with_capacity(pages.len());
    // Storage follows the length of the print request, even for a sparse list of page numbers.
    let mut positions = vec![usize::MAX; dense];
    let mut sparse = std::collections::HashMap::new();
    for &page in pages {
        let slot = positions.get_mut(page).unwrap_or_else(|| sparse.entry(page).or_insert(usize::MAX));
        if *slot == usize::MAX {
            *slot = distinct.len();
            distinct.push(page);
        }
        order.push(*slot);
    }
    (std::borrow::Cow::Owned(distinct), order)
}

impl PrintSource {
    fn cos(&self) -> Result<pdfcraft_cos::Document, EditError> {
        match &self.working {
            Some(cos) => Ok(cos.clone()),
            None => {
                pdfcraft_cos::Document::open_with_password(self.bytes.clone(), self.password.as_deref()).map_err(|e| EditError::Write(e.to_string()))
            }
        }
    }

    /// The print-ready PDF for `settings` (sheets laid out for the paper; see `pdfcraft-print`).
    pub fn print(&self, settings: &print::Settings) -> Result<Printed, EditError> {
        // Table 22, bit 12 clear: the pages always go as pictures, at no more than the low
        // resolution.
        let low_res = self.low_resolution_only.then(|| print::Raster {
            dpi: settings.raster.as_ref().map_or(LOW_RESOLUTION_PRINT_DPI, |r| r.dpi.min(LOW_RESOLUTION_PRINT_DPI)),
            grayscale: settings.raster.as_ref().is_some_and(|r| r.grayscale),
            colour: settings.raster.as_ref().and_then(|r| r.colour.clone()),
        });
        // Print as image: the pages used become pictures first, then the picture document is
        // imposed in their place (its page k is the k-th distinct source page used).
        if let Some(raster) = low_res.as_ref().or(settings.raster.as_ref()) {
            let (distinct, pages) = raster_pages(&settings.pages);
            let bytes = print_raster::rasterize(&self.export, &self.layers, &distinct, raster, settings.content).map_err(EditError::Print)?;
            let pictures = pdfcraft_cos::Document::open(Arc::new(bytes)).map_err(|e| EditError::Print(e.to_string()))?;
            let remapped = print::Settings { pages, content: print::Content::Document, raster: None, type3_raster: None, ..settings.clone() };
            let output = pdfcraft_print::impose_counted(&pictures, &remapped, &Default::default()).map_err(|e| EditError::Print(e.to_string()))?;
            return Printed::checked(output, Vec::new());
        }
        let mut cos = self.cos()?;
        // Comments and fields without an appearance print as the page shows them (and as Print
        // as Image already printed them): the vector print drew only appearance streams, so a
        // text box without one was on screen but not on paper. ISO 32000-2 §12.5.3: an
        // annotation with the Print flag is printed.
        if let Some(displayed) = guard(|| crate::document::as_displayed(&cos)).ok().flatten() {
            cos = displayed;
        }
        // #3046: the layers print as they are shown. Once the Layers panel (or a set-layer
        // action) has changed one, the print copy's default configuration says which are on, so a
        // hidden layer stays off on paper too; untouched, the document's own configuration prints.
        // On top of either, the configuration's auto state for the Print event sets the layers it
        // names (`print_layer_states`), as printing does in a viewer (ISO 32000-2 §8.11.4.4).
        if let Some(printed) = print_layer_states(&cos, &self.layers) {
            set_default_layer_state(&mut cos, &printed);
        } else if self.layers_changed {
            set_default_layer_state(&mut cos, &self.layers);
        }
        // Signature states as the screen shows them, so not when its display copy could not be
        // written. This copy is only printed, never saved.
        if self.signatures.iter().any(|s| s.verdict_shown) {
            let _ = pdfcraft_sign::show_status_layers(&mut cos, &mut self.signatures.to_vec(), &self.captions);
        }
        // The pages that draw with Type 3 fonts go as pictures when asked (Windows printers,
        // #2684: its print component can crash the app on them); the others stay vector.
        let (type3_pages, pictures) = match &settings.type3_raster {
            Some(raster) => {
                let pages = pdfcraft_print::type3_pages(&cos, &settings.pages, settings.content);
                let pictures = if pages.is_empty() {
                    Default::default()
                } else {
                    // Drawn from a copy holding what the vector print holds.
                    let mut printed = cos.clone();
                    pdfcraft_print::keep_printed(&mut printed, settings.content);
                    print_raster::pictures(&self.export, &self.layers, &printed, &pages, raster).map_err(EditError::Print)?
                };
                (pages, pictures)
            }
            None => Default::default(),
        };
        let output = pdfcraft_print::impose_counted(&cos, settings, &pictures).map_err(|e| EditError::Print(e.to_string()))?;
        Printed::checked(output, type3_pages)
    }

    /// The pages among `pages` (0-based) that [`print::Settings::type3_raster`] prints as pictures
    /// under `content` ([`pdfcraft_print::type3_pages`]). Empty when the document can't be read,
    /// or when every page is a picture anyway because only a low-resolution print is allowed.
    pub fn type3_pages(&self, pages: &[usize], content: print::Content) -> Vec<usize> {
        if self.low_resolution_only {
            return Vec::new();
        }
        self.cos().map_or_else(|_| Vec::new(), |cos| pdfcraft_print::type3_pages(&cos, pages, content))
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, ExportSource, PrintSource, StatusCaptions, print};

    fn type3_pdf() -> Arc<Vec<u8>> {
        Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> >>")
                .obj("<< /Type /Font /Subtype /Type3 /FontBBox [0 0 0 0] /FontMatrix [1 0 0 1 0 0] /CharProcs << >> /Encoding << /Type /Encoding >> /FirstChar 0 /LastChar 0 /Widths [0] >>")
                .build(),
        )
    }

    #[test]
    fn print_copy_reopens_before_delivery_and_keeps_the_page_list() {
        let pdf = type3_pdf();
        let output = super::Printed::checked((pdf.as_ref().clone(), 1), vec![0]).unwrap();
        assert_eq!(&output.bytes, pdf.as_ref());
        assert_eq!(output.type3_pages, [0]);
        for invalid in [(Vec::new(), 1), (pdf.as_ref().clone(), 2)] {
            assert!(matches!(super::Printed::checked(invalid, vec![]), Err(super::EditError::Print(_))));
        }
    }

    fn print_source() -> PrintSource {
        let bytes = type3_pdf();
        PrintSource {
            export: ExportSource { bytes: bytes.clone(), config: Default::default(), pages: 1, sizes: vec![(200.0, 200.0)] },
            working: None,
            bytes,
            password: None,
            layers: Vec::new(),
            layers_changed: false,
            low_resolution_only: false,
            signatures: Arc::default(),
            captions: Arc::new(StatusCaptions { valid: String::new(), unknown: String::new(), invalid: String::new() }),
        }
    }

    #[test]
    fn repeated_pages_print_in_order_on_the_planned_number_of_sheets() {
        let (distinct, order) = super::raster_pages(&[usize::MAX, 2, usize::MAX, 5, 2]);
        assert_eq!(&*distinct, &[usize::MAX, 2, 5]);
        assert_eq!(order, [0, 1, 0, 2, 1]);
        let (distinct, order) = super::raster_pages(&[1, 5, 9]);
        assert!(matches!(distinct, std::borrow::Cow::Borrowed([1, 5, 9])));
        assert_eq!(order, [0, 1, 2]);
        let source = print_source();
        for raster in [None, Some(print::Raster { dpi: 72.0, ..Default::default() })] {
            let settings = print::Settings { pages: vec![0; 3], layout: print::Layout::multiple(2), raster, ..Default::default() };
            let output = source.print(&settings).unwrap();
            let doc = pdfcraft_cos::Document::open(Arc::new(output.bytes)).unwrap();
            assert_eq!(pdfcraft_organize::page_count(&doc).unwrap(), 2);
        }
    }

    #[test]
    fn cos_opens_from_bytes_and_low_res_skips_type3() {
        let mut source = print_source();
        assert!(source.cos().is_ok());
        assert_eq!(source.type3_pages(&[0], print::Content::Document), vec![0]);
        source.low_resolution_only = true;
        assert!(source.type3_pages(&[0], print::Content::Document).is_empty());
    }
}
