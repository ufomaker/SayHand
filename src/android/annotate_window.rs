//! Android overlay annotation bridge forwarding `annotate::Draw` to Kotlin `AnnotationOverlay`.

use crate::annotate::{Draw, Layer, Measure, Painter, Rf, Unseen};
use crate::overlay::Bar;
use anyhow::Result;
use serde_json::{Value, json};

pub struct D2;

impl D2 {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }

    pub fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
        Unseen.text(text, font, max_w)
    }

    pub fn layer(&mut self, _draws: &[Draw], area: Rf) -> Result<Layer> {
        let w = ((area[2] - area[0]) as i32).max(1);
        let h = ((area[3] - area[1]) as i32).max(1);
        Ok(Layer {
            x: area[0].floor() as i32,
            y: area[1].floor() as i32,
            w,
            h,
            px: vec![0u8; (w as usize) * (h as usize) * 4],
        })
    }
}

pub struct Canvas;

impl Canvas {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }
}

impl Measure for Canvas {
    fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
        Unseen.text(text, font, max_w)
    }
}

impl Painter for Canvas {
    fn show(&mut self, draws: &[Draw], _area: Option<Rf>) -> Result<()> {
        if draws.is_empty() {
            crate::android::input::annotate_json(&json!({"cmd": "clear"}).to_string());
            return Ok(());
        }
        let items: Vec<Value> = draws
            .iter()
            .map(|d| json!({ "draw": format!("{d:?}") }))
            .collect();
        crate::android::input::annotate_json(&json!({"cmd": "show", "items": items}).to_string());
        Ok(())
    }
}

pub struct Pill;

impl Pill {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }

    pub fn show(&mut self, _bar: &Bar) -> Result<()> {
        Ok(())
    }

    pub fn hide(&mut self) {}
}
