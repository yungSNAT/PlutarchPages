//! The PP-OCRv6 engine name selects PaddleOCR, which reads alone unless a strategy is given.

use pdfcraft_engine::ocr::{EngineChoice, MergeStrategy};
use serde_json::json;

use super::{Args, Automation};

#[test]
fn the_pp_ocrv6_engine_name_selects_paddle_reading_alone() {
    let automation = Automation::new();
    for name in ["pp-ocrv6", " PP-OCRv6 "] {
        let options = json!({ "engine": name });
        let settings = automation.ocr_settings(&Args(&options)).unwrap();
        assert_eq!((settings.engine, settings.strategy), (EngineChoice::Paddle, MergeStrategy::PrimaryOnly), "{name}");
    }
}
