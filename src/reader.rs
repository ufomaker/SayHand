//! Local on-device text reader (Windows WinRT OCR / macOS Apple Vision OCR). Only the picture is read;
//! windows and programs are not asked, and nothing leaves this computer. It misreads some letters and
//! overlooks some words, so nobody may rely on something not being there.
use anyhow::Result;

/// Words as they were found, with where they are on the picture: left, top, right, bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub at: [f64; 4],
}

pub type Lines = Vec<Vec<Word>>;

/// Chinese letters that the reader takes for others.
pub fn meant(c: char) -> char {
    match c {
        '囗' => '口',
        '層' => '层',
        '庫' => '库',
        '晷' => '器',
        c => c,
    }
}

#[cfg(windows)]
mod win {
    use super::{Lines, Word};
    use anyhow::{Context, Result};
    use std::sync::{Mutex, OnceLock};
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::core::HSTRING;

    /// It reads one picture at a time. Whoever must not wait for somebody else has one of their own.
    pub struct Reader(OnceLock<Option<Mutex<OcrEngine>>>);

    impl Reader {
        pub const fn new() -> Self {
            Self(OnceLock::new())
        }

        fn engine(&self) -> Option<&Mutex<OcrEngine>> {
            self.0
                .get_or_init(|| {
                    let chinese = Language::CreateLanguage(&HSTRING::from("zh-Hans-CN")).and_then(|l| OcrEngine::TryCreateFromLanguage(&l));
                    chinese.or_else(|_| OcrEngine::TryCreateFromUserProfileLanguages()).ok().map(Mutex::new)
                })
                .as_ref()
        }

        pub fn ready(&self) -> bool {
            self.engine().is_some()
        }

        pub fn read(&self, px: &[u8], (w, h): (u32, u32)) -> Result<Lines> {
            let engine = self.engine().context("no text reader for this language")?;
            let store = DataWriter::new()?;
            store.WriteBytes(px)?;
            let picture = SoftwareBitmap::CreateCopyFromBuffer(&store.DetachBuffer()?, BitmapPixelFormat::Bgra8, w as i32, h as i32)?;
            let result = engine.lock().unwrap_or_else(|e| e.into_inner()).RecognizeAsync(&picture)?.join()?;
            let mut out = vec![];
            for line in result.Lines()? {
                let mut words = vec![];
                for word in line.Words()? {
                    let (text, r) = (word.Text()?.to_string_lossy(), word.BoundingRect()?);
                    let [x, y, w, h] = [r.X, r.Y, r.Width, r.Height].map(f64::from);
                    words.push(Word { text, at: [x, y, x + w, y + h] });
                }
                out.push(words);
            }
            Ok(out)
        }
    }
}

#[cfg(windows)]
pub use win::Reader;

#[cfg(target_os = "macos")]
pub struct Reader;

#[cfg(target_os = "macos")]
static WARMED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
fn enabled() -> bool {
    !matches!(
        std::env::var("SAYHAND_MACOS_VISION_OCR").as_deref(),
        Ok("0" | "false" | "FALSE" | "False")
    )
}

#[cfg(target_os = "macos")]
impl Reader {
    pub const fn new() -> Self {
        Self
    }

    /// Triggers one-time Apple Vision model warmup (~13s cold load on first call per process,
    /// ~40ms thereafter). Call from a background thread at startup so clicks never block.
    pub fn ready(&self) -> bool {
        if !enabled() {
            return false;
        }
        *WARMED.get_or_init(|| {
            let bgra = vec![255u8; 64 * 32 * 4];
            crate::macos::bridge::vision_ocr_bgra(&bgra, 64, 32).is_some()
        })
    }

    pub fn read(&self, px: &[u8], (w, h): (u32, u32)) -> Result<Lines> {
        if !enabled() || WARMED.get() != Some(&true) {
            return Ok(vec![]);
        }
        let Some(raw) = crate::macos::bridge::vision_ocr_bgra(px, w, h) else {
            return Ok(vec![]);
        };
        let parsed: Vec<Vec<serde_json::Value>> = serde_json::from_str(&raw)?;
        let out = parsed
            .into_iter()
            .map(|line| {
                line.into_iter()
                    .filter_map(|item| {
                        let text = item["text"].as_str()?.to_string();
                        let x0 = item["x0"].as_f64()?;
                        let y0 = item["y0"].as_f64()?;
                        let x1 = item["x1"].as_f64()?;
                        let y1 = item["y1"].as_f64()?;
                        Some(Word { text, at: [x0, y0, x1, y1] })
                    })
                    .collect()
            })
            .filter(|line: &Vec<Word>| !line.is_empty())
            .collect();
        Ok(out)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_vision_ocr_warms_and_reads_menu_fast() {
        let reader = Reader::new();
        assert!(reader.ready(), "Apple Vision OCR warmup failed");
        let frame = crate::frame::Frame::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/menu.png").as_path()).unwrap();
        let t0 = std::time::Instant::now();
        let lines = reader.read(&frame.bgra, (frame.w, frame.h)).unwrap();
        let elapsed = t0.elapsed();
        let text: String = lines.iter().flat_map(|l| l.iter().map(|w| w.text.as_str())).collect();
        eprintln!("macOS Vision OCR read in {:?}: {text}", elapsed);
        assert!(text.contains("编辑"), "expected 编辑 in OCR output, got: {text}");
        assert!(elapsed < std::time::Duration::from_millis(250), "OCR too slow after warmup: {elapsed:?}");
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Reader;

#[cfg(not(any(windows, target_os = "macos")))]
impl Reader {
    pub const fn new() -> Self {
        Self
    }
    pub fn ready(&self) -> bool {
        false
    }
    pub fn read(&self, _px: &[u8], _size: (u32, u32)) -> Result<Lines> {
        Ok(vec![])
    }
}
