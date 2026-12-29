// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::run;
use crate::{OcrError, OcrImage};
use rten::Model;
use rten_imageproc::{Point, PointF, Polygon, RetrievalMode, RotatedRect, find_contours, min_area_rect};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

/// Three corners suffice because independently scaling a rotated rectangle preserves its parallel edges.
#[derive(Clone, Copy)]
pub(super) struct Region {
    origin: PointF,
    right: PointF,
    below: PointF,
}

impl Region {
    pub(super) fn from_corners(mut points: [PointF; 4]) -> Self {
        // Clockwise from the leftmost of the top two corners, including a slanted baseline.
        points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        let (tl, bl) = if points[0].y <= points[1].y { (points[0], points[1]) } else { (points[1], points[0]) };
        let (tr, br) = if points[2].y <= points[3].y { (points[2], points[3]) } else { (points[3], points[2]) };
        let region = Self { origin: tl, right: tr, below: bl };
        // The published pipeline turns tall crops anticlockwise before recognition.
        if region.height() >= 1.5 * region.width() { Self { origin: tr, right: br, below: tl } } else { region }
    }
    pub(super) fn point(self, u: f32, v: f32) -> PointF {
        let along = |o, r, b| o + (r - o) * u + (b - o) * v;
        PointF::from_yx(along(self.origin.y, self.right.y, self.below.y), along(self.origin.x, self.right.x, self.below.x))
    }
    pub(super) fn width(self) -> f32 {
        (self.origin.x - self.right.x).hypot(self.origin.y - self.right.y)
    }
    fn height(self) -> f32 {
        (self.origin.x - self.below.x).hypot(self.origin.y - self.below.y)
    }
    pub(super) fn scaled_width(self) -> usize {
        (48. * self.width() / self.height().max(f32::MIN_POSITIVE)).ceil().clamp(1., 3200.) as usize
    }
    pub(super) fn bounds(self, left: f32, right: f32) -> [f32; 4] {
        let points = [self.point(left, 0.), self.point(right, 0.), self.point(left, 1.), self.point(right, 1.)];
        points.iter().fold([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY], |[l, t, r, b], p| {
            [l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)]
        })
    }
}

fn passes_score(rect: RotatedRect, map: &NdTensor<f32, 2>) -> bool {
    let corners = rect.corners().map(|p| Point::from_yx(p.y.round() as i32, p.x.round() as i32));
    let (mut sum, mut count) = (0., 0);
    for p in Polygon::new(corners).fill_iter() {
        if let (Ok(y), Ok(x)) = (usize::try_from(p.y), usize::try_from(p.x))
            && let Some(value) = map.get([y, x])
        {
            sum += value;
            count += 1;
        }
    }
    count > 0 && sum >= 0.6 * count as f32
}

/// View the source over white without copying a full page. The detector pads very small inputs with black.
struct DetectorImage<'a> {
    page: &'a OcrImage,
    width: u32,
    height: u32,
}

impl image::GenericImageView for DetectorImage<'_> {
    type Pixel = image::Rgb<u8>;
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        if x >= self.page.width() || y >= self.page.height() {
            return image::Rgb([0; 3]);
        }
        let i = (y as usize * self.page.width() as usize + x as usize) * 4;
        let px = self.page.rgba().get(i..i + 4).unwrap_or(&[0, 0, 0, 0]);
        let alpha = u32::from(px[3]);
        image::Rgb([px[2], px[1], px[0]].map(|v| (255 - ((255 - u32::from(v)) * alpha + 127) / 255) as u8))
    }
}

pub(super) fn detect(model: &Model, image: &OcrImage) -> Result<Vec<Region>, OcrError> {
    let (iw, ih) = (image.width(), image.height());
    let (pw, ph) = if iw + ih < 64 { (iw.max(32), ih.max(32)) } else { (iw, ih) };
    let ratio = (960. / pw.max(ph) as f32).min(1.);
    let multiple = |side| ((side as f32 * ratio / 32.).round() as usize).max(1) * 32;
    let (w, h) = (multiple(pw), multiple(ph));
    let scaled =
        image::imageops::resize(&DetectorImage { page: image, width: pw, height: ph }, w as u32, h as u32, image::imageops::FilterType::Triangle);
    let mut input = NdTensor::zeros([1, 3, h, w]);
    for (x, y, pixel) in scaled.enumerate_pixels() {
        for c in 0..3 {
            input[[0, c, y as usize, x as usize]] = (f32::from(pixel[c]) / 255. - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c];
        }
    }
    regions(run(model, input)?, [h, w], [ph, pw])
}

fn regions(out: Tensor<f32>, [h, w]: [usize; 2], [ph, pw]: [u32; 2]) -> Result<Vec<Region>, OcrError> {
    if out.shape() != [1, 1, h, w] {
        return Err(OcrError::Recognize(format!("PP-OCRv6 detection map has shape {:?}", out.shape())));
    }
    let map = NdTensor::from_data([h, w], out.to_vec());
    let mask = map.map(|&v| v > 0.3);
    let contours = find_contours(mask.view(), RetrievalMode::List);
    let mut regions = Vec::new();
    for contour in contours.iter().take(1000) {
        let points = contour.iter().map(|p| p.to_f32()).collect::<Vec<_>>();
        let Some(rect) = min_area_rect(&points) else { continue };
        let (rw, rh) = (rect.width(), rect.height());
        if rw.min(rh) < 3. || !passes_score(rect, &map) {
            continue;
        }
        // The harmonic mean is at least the shorter side, so both expanded sides are at least 6.
        let grow = 2. * rw * rh / (rw + rh);
        let rect = rect.expanded(grow, grow);
        let points = rect.corners().map(|p| PointF::from_yx(p.y * ph as f32 / h as f32, p.x * pw as f32 / w as f32));
        regions.push(Region::from_corners(points));
    }
    regions.sort_by_cached_key(|r| {
        let [x, y, _, _] = r.bounds(0., 1.);
        (y.round() as i32, x.round() as i32)
    });
    // Nearby boxes on the same baseline stay left-to-right even when their glyph heights differ.
    for i in 1..regions.len() {
        let mut j = i;
        while j > 0 {
            let [x, y, _, b] = regions[j].bounds(0., 1.);
            let [prev, top, _, bottom] = regions[j - 1].bounds(0., 1.);
            if x >= prev || (y - top).abs() > 0.45 * (b - y).min(bottom - top) {
                break;
            }
            regions.swap(j - 1, j);
            j -= 1;
        }
    }
    Ok(regions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_rejects_transposed_maps_even_with_the_right_number_of_pixels() {
        let out = NdTensor::<f32, 4>::zeros([1, 1, 32, 64]);
        assert!(matches!(regions(out.into(), [64, 32], [64, 32]), Err(OcrError::Recognize(_))));
    }

    #[test]
    fn the_smallest_accepted_region_grows_before_mapping_back_to_the_page() {
        let mut out = NdTensor::zeros([1, 1, 16, 16]);
        for y in 6..=9 {
            for x in 6..=9 {
                out[[0, 0, y, x]] = 1.;
            }
        }
        let found = regions(out.into(), [16, 16], [32, 32]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].bounds(0., 1.), [9., 9., 21., 21.]);
    }

    #[test]
    fn passes_score_handles_in_and_out_of_bounds_pixels() {
        let map = NdTensor::from_data([8, 8], vec![0.9; 64]);
        let pts = [PointF::from_yx(2., 2.), PointF::from_yx(2., 6.), PointF::from_yx(6., 6.), PointF::from_yx(6., 2.)];
        assert!(passes_score(min_area_rect(&pts).unwrap(), &map));
        let edge = [PointF::from_yx(6., 6.), PointF::from_yx(6., 10.), PointF::from_yx(10., 10.), PointF::from_yx(10., 6.)];
        assert!(passes_score(min_area_rect(&edge).unwrap(), &map));
        let neg = [PointF::from_yx(-2., -2.), PointF::from_yx(-2., 2.), PointF::from_yx(2., 2.), PointF::from_yx(2., -2.)];
        assert!(passes_score(min_area_rect(&neg).unwrap(), &map));
    }

    #[test]
    fn regions_sorts_nearby_same_baseline_boxes_left_to_right() {
        let mut out = NdTensor::zeros([1, 1, 24, 48]);
        // Right box starts 1 pixel higher than left box, so naive (y, x) sort puts it first.
        for y in 6..=11 {
            for x in 28..=36 {
                out[[0, 0, y, x]] = 1.;
            }
        }
        for y in 7..=12 {
            for x in 4..=12 {
                out[[0, 0, y, x]] = 1.;
            }
        }
        let found = regions(out.into(), [24, 48], [24, 48]).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found[0].bounds(0., 1.)[0] < found[1].bounds(0., 1.)[0]);
    }
}
