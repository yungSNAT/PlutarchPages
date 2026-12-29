// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PP-OCRv6 Small inference for desktop and web.
use std::io::Read;
use std::path::{Path, PathBuf};

use rten::Model;
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

use crate::{Line, Models, OcrError, OcrImage, RecognizeOptions, Recognizer, ocrs::sha256_hex};

mod boxes;
mod decode;

pub const PADDLE_DETECTION_MODEL: &str = "pp-ocrv6_small_det.onnx";
pub const PADDLE_RECOGNITION_MODEL: &str = "pp-ocrv6_small_rec.onnx";
pub const PADDLE_DICTIONARY: &str = "ppocrv6_dict.txt";
pub const PADDLE_DETECTION_SHA256: &str = "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e";
pub const PADDLE_RECOGNITION_SHA256: &str = "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634";
pub const PADDLE_DICTIONARY_SHA256: &str = "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d";
/// Filename, byte count and SHA-256 of the published model files.
pub const PADDLE_ASSETS: [(&str, usize, &str); 3] = [
    (PADDLE_DETECTION_MODEL, 9_880_512, PADDLE_DETECTION_SHA256),
    (PADDLE_RECOGNITION_MODEL, 21_159_378, PADDLE_RECOGNITION_SHA256),
    (PADDLE_DICTIONARY, 74_947, PADDLE_DICTIONARY_SHA256),
];

pub const PADDLE_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("zh", "中文"),
    ("ja", "日本語"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
];

pub struct PaddleOcr {
    detector: Model,
    recognizer: Model,
    characters: Vec<String>,
}

impl PaddleOcr {
    pub fn model_dir() -> Option<PathBuf> {
        Models::search_dirs().into_iter().find(|dir| PADDLE_ASSETS.iter().all(|(name, _, _)| dir.join(name).is_file()))
    }

    pub fn find() -> Result<Self, OcrError> {
        let dir = Self::model_dir().ok_or(OcrError::NoModels)?;
        Self::from_dir(&dir)
    }

    fn from_dir(dir: &Path) -> Result<Self, OcrError> {
        let read = |(name, size, _): (&str, usize, &str)| {
            let mut bytes = Vec::new();
            std::fs::File::open(dir.join(name))
                .and_then(|f| f.take(size as u64 + 1).read_to_end(&mut bytes))
                .map_err(|e| OcrError::Load(name.into(), e.to_string()))?;
            Ok::<_, OcrError>(bytes)
        };
        Self::from_bytes(read(PADDLE_ASSETS[0])?, read(PADDLE_ASSETS[1])?, &read(PADDLE_ASSETS[2])?)
    }

    pub fn from_bytes(detection: Vec<u8>, recognition: Vec<u8>, dictionary: &[u8]) -> Result<Self, OcrError> {
        for ((name, size, digest), bytes) in PADDLE_ASSETS.into_iter().zip([detection.as_slice(), recognition.as_slice(), dictionary]) {
            if bytes.len() != size || sha256_hex(bytes) != digest {
                return Err(OcrError::Load(name.into(), "size or SHA-256 differs from the packaged model".into()));
            }
        }
        let text = std::str::from_utf8(dictionary).map_err(|e| OcrError::Load(PADDLE_DICTIONARY.into(), e.to_string()))?;
        let characters = text.lines().chain(std::iter::once(" ")).map(str::to_owned).collect();
        let load = |name: &str, bytes| Model::load(bytes).map_err(|e| OcrError::Load(name.into(), e.to_string()));
        Ok(Self { detector: load(PADDLE_DETECTION_MODEL, detection)?, recognizer: load(PADDLE_RECOGNITION_MODEL, recognition)?, characters })
    }
}

impl Recognizer for PaddleOcr {
    fn id(&self) -> &'static str {
        "pp-ocrv6"
    }
    fn available(&self) -> bool {
        true
    }
    fn languages(&self) -> Vec<(String, String)> {
        PADDLE_LANGUAGES.iter().map(|&(code, name)| (code.into(), name.into())).collect()
    }
    fn recognize(&self, image: &OcrImage, _: &RecognizeOptions) -> Result<Vec<Line>, OcrError> {
        let mut lines = Vec::new();
        for region in boxes::detect(&self.detector, image)? {
            let line = decode::read(&self.recognizer, &self.characters, image, region)?;
            if !line.words.is_empty() {
                lines.push(line);
            }
        }
        Ok(lines)
    }
}

fn run(model: &Model, input: NdTensor<f32, 4>) -> Result<Tensor<f32>, OcrError> {
    let input: Tensor<f32> = input.into();
    let err = |e: &dyn std::fmt::Display| OcrError::Recognize(format!("PP-OCRv6: {e}"));
    model.run_one(input.view().into(), None).map_err(|e| err(&e))?.try_into().map_err(|e| err(&e))
}

/// Bilinear BGR sample composited on white. Pixel centres are at integer coordinates.
fn sample(image: &OcrImage, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let (x, y) = (x.clamp(0., (w - 1) as f32), y.clamp(0., (h - 1) as f32));
    let (i, j) = (x as usize, y as usize);
    let (fx, fy) = (x - i as f32, y - j as f32);
    let mut color = [0.; 3];
    for (px, py, weight) in [
        (i, j, (1. - fx) * (1. - fy)),
        ((i + 1).min(w - 1), j, fx * (1. - fy)),
        (i, (j + 1).min(h - 1), (1. - fx) * fy),
        ((i + 1).min(w - 1), (j + 1).min(h - 1), fx * fy),
    ] {
        let start = (py * w + px) * 4;
        let rgba = image.rgba().get(start..start + 4).unwrap_or(&[255, 255, 255, 255]);
        let alpha = f32::from(rgba[3]) / 255.;
        for (c, value) in color.iter_mut().enumerate() {
            *value += weight * (255. + alpha * (f32::from(rgba[2 - c]) - 255.));
        }
    }
    color
}

#[cfg(test)]
mod fork_tests;
