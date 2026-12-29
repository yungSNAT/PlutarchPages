// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{boxes::Region, run, sample};
use crate::{Line, OcrError, OcrImage, Word};
use rten::Model;
use rten_sequence::ctc::CtcDecoder;
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

#[cfg(test)]
mod fork_tests;

struct Glyph<'a> {
    text: &'a str,
    position: f32,
    score: f32,
}

// Form marks, Han ideographs and Japanese syllabaries carry their own positions in the CTC reading.
// Keep Latin words and numbers together so review and selection use their natural extent.
fn individual(text: &str) -> bool {
    text.chars().next().is_some_and(|c| matches!(u32::from(c), 0x25a0..=0x25a3 | 0x25fb..=0x25fc | 0x2610..=0x2612 | 0x3000..=0x30ff | 0x31f0..=0x31ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xff66..=0xff9f | 0x20000..=0x323af))
}

const HEIGHT: usize = 48;

/// Estimate ink bounds within a CTC word span in the rectified crop. The detector's padding is
/// useful for inference but would make a searchable word extend into an adjacent form field.
struct Ink {
    pixels: Vec<u8>,
    width: usize,
    background: u8,
    threshold: u8,
}

impl Ink {
    fn new(pixels: Vec<u8>, width: usize) -> Self {
        let mut border = pixels.get(..width).unwrap_or_default().to_vec();
        border.extend_from_slice(pixels.get(pixels.len().saturating_sub(width)..).unwrap_or_default());
        let background = *border.select_nth_unstable(width).1;
        let mut contrasts = [0usize; 256];
        for &pixel in &pixels {
            contrasts[usize::from(pixel.abs_diff(background))] += 1;
        }
        let mut count = 0;
        let high = contrasts
            .iter()
            .position(|n| {
                count += n;
                count >= pixels.len() - pixels.len() / 100
            })
            .unwrap_or(0) as u8;
        Self { pixels, width, background, threshold: (high / 3).max(12) }
    }

    fn extent(&self, left: f32, right: f32) -> [f32; 4] {
        let (start, end) = ((left * self.width as f32).floor() as usize, (right * self.width as f32).ceil().min(self.width as f32) as usize);
        let (mut l, mut t, mut r, mut b) = (end, HEIGHT, start, 0);
        // Ignore isolated specks on a wide word. Narrow characters and punctuation can occupy one pixel.
        let need = (end.saturating_sub(start) / 25).clamp(1, 3);
        for (y, row) in self.pixels.chunks_exact(self.width).enumerate() {
            let (mut begin, mut last, mut n) = (end, start, 0);
            for (x, &pixel) in row.get(start..end).unwrap_or_default().iter().enumerate() {
                if pixel.abs_diff(self.background) >= self.threshold {
                    begin = begin.min(start + x);
                    last = start + x + 1;
                    n += 1;
                }
            }
            if n >= need {
                l = l.min(begin);
                r = r.max(last);
                t = t.min(y);
                b = b.max(y + 1);
            }
        }
        if l < r && t < b {
            [(l as f32 / self.width as f32).max(left), t as f32 / HEIGHT as f32, (r as f32 / self.width as f32).min(right), b as f32 / HEIGHT as f32]
        } else {
            [left, 0., right, 1.]
        }
    }
}

fn word_extent(glyphs: &[Glyph<'_>], first: usize, end: usize, half_step: f32, ink: &Ink) -> [f32; 4] {
    // Bound a word by the midpoints between its outer glyphs and their neighbours.
    // The first/last glyph can have a blank margin inside the detected line rectangle.
    let centre = glyphs[first].position;
    let last = glyphs[end - 1].position;
    let left_half = if first > 0 {
        (centre - glyphs[first - 1].position) / 2.
    } else if end > first + 1 {
        (glyphs[first + 1].position - centre) / 2.
    } else {
        half_step
    };
    let right_half = if end < glyphs.len() {
        (glyphs[end].position - last) / 2.
    } else if end > first + 1 {
        (last - glyphs[end - 2].position) / 2.
    } else {
        half_step
    };
    let left = (centre - left_half).clamp(0., 1.);
    let right = (last + right_half).clamp(0., 1.);
    let [mut l, t, mut r, b] = ink.extent(left, right);
    // Search readers infer a space from a gap between separate text matrices. Preserve
    // the shared advance edge of adjacent CTC tokens even when their ink is narrower.
    if first > 0 && !glyphs[first - 1].text.chars().all(char::is_whitespace) {
        l = left;
    }
    if end < glyphs.len() && !glyphs[end].text.chars().all(char::is_whitespace) {
        r = right;
    }
    [l, t, r, b]
}

fn build_word(group: &[Glyph<'_>], [l, t, r, b]: [f32; 4], joined: bool, region: Region, image: &OcrImage) -> Option<Word> {
    let point = |u, v| {
        let p = region.point(u, v);
        [p.x, p.y]
    };
    let (bl, br, tl, tr) = (point(l, b), point(r, b), point(l, t), point(r, t));
    let (w, h) = (image.width() as f32, image.height() as f32);
    let [xmin, ymin, xmax, ymax] =
        [bl, br, tl, tr].into_iter().fold([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY], |[x0, y0, x1, y1], [x, y]| {
            [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]
        });
    let bounds = [xmin.max(0.), ymin.max(0.), xmax.min(w), ymax.min(h)];
    if bounds[0] >= bounds[2] || bounds[1] >= bounds[3] {
        return None;
    }
    let text = group.iter().map(|g| g.text).collect::<String>();
    let score = group.iter().map(|g| g.score).sum::<f32>() / group.len() as f32;
    let mut word = Word::new(text, bounds, "pp-ocrv6").with_confidence(score * 100.);
    // Cropping a tilted rectangle at the page edge changes its shape. Its clipped
    // bounding box is the writable geometry when the four corners no longer fit.
    word.corners = (xmin >= 0. && ymin >= 0. && xmax <= w && ymax <= h).then_some([bl, br, tl]);
    word.joined = joined;
    Some(word)
}

fn words(glyphs: &[Glyph<'_>], half_step: f32, region: Region, image: &OcrImage, ink: &Ink) -> Line {
    let mut line = Line::default();
    let mut first = 0;
    while first < glyphs.len() {
        if glyphs[first].text.chars().all(char::is_whitespace) {
            first += 1;
            continue;
        }
        let mut end = first + 1;
        while !individual(glyphs[first].text)
            && end < glyphs.len()
            && !individual(glyphs[end].text)
            && !glyphs[end].text.chars().all(char::is_whitespace)
        {
            end += 1;
        }
        let rect_uv = word_extent(glyphs, first, end, half_step, ink);
        let joined = first > 0 && !glyphs[first - 1].text.chars().all(char::is_whitespace);
        if let Some(word) = build_word(&glyphs[first..end], rect_uv, joined, region, image) {
            line.words.push(word);
        }
        first = end;
    }
    line
}

pub(super) fn read(model: &Model, classes: &[String], image: &OcrImage, region: Region) -> Result<Line, OcrError> {
    let used = region.scaled_width();
    let width = used.max(320);
    let mut input = NdTensor::zeros([1, 3, HEIGHT, width]);
    let mut luminance = Vec::with_capacity(HEIGHT * used);
    for y in 0..HEIGHT {
        for x in 0..used {
            let p = region.point((x as f32 + 0.5) / used as f32, (y as f32 + 0.5) / HEIGHT as f32);
            let pixel = sample(image, p.x, p.y);
            luminance.push((0.114 * pixel[0] + 0.587 * pixel[1] + 0.299 * pixel[2]).round() as u8);
            for c in 0..3 {
                input[[0, c, y, x]] = pixel[c] / 127.5 - 1.;
            }
        }
    }
    let out = run(model, input)?;
    if out.ndim() != 3 || out.size(0) != 1 || out.size(1) == 0 || out.size(2) != classes.len() + 1 {
        return Err(OcrError::Recognize(format!("PP-OCRv6 class scores have shape {:?}", out.shape())));
    }
    let scores: NdTensor<f32, 3> = out.try_into().map_err(|_| OcrError::Recognize("PP-OCRv6 class scores need three dimensions".into()))?;
    let steps = CtcDecoder::new().decode_greedy(scores.slice([0]));
    let used_steps = scores.size(1) as f32 * used as f32 / width as f32;
    let glyphs = steps
        .steps()
        .iter()
        .filter_map(|s| {
            let label = s.label as usize;
            // Preserve labels decoded at the end of a padded crop.
            let position = ((s.pos as f32 + 0.5) / used_steps).min(1.);
            Some(Glyph { text: classes.get(label.checked_sub(1)?)?, position, score: scores[[0, s.pos as usize, label]] })
        })
        .collect::<Vec<_>>();
    Ok(words(&glyphs, 0.5 / used_steps, region, image, &Ink::new(luminance, used)))
}
