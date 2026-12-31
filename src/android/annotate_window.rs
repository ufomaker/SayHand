//! Android overlay annotation bridge forwarding `annotate::Draw` to Kotlin `AnnotationOverlay`.

use crate::annotate::{Draw, Layer, Measure, Painter, Rf, Unseen};
use crate::overlay::Bar;
use anyhow::Result;
use serde_json::json;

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

pub struct Canvas {
    last_payload: Vec<String>,
}

impl Canvas {
    pub fn new() -> Result<Self> {
        Ok(Self {
            last_payload: Vec::new(),
        })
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
            if !self.last_payload.is_empty() {
                self.last_payload.clear();
                crate::android::input::annotate_json(&json!({"clear": true}).to_string());
            }
            return Ok(());
        }
        let mut batch = Vec::with_capacity(draws.len());
        for (idx, d) in draws.iter().enumerate() {
            match d {
                Draw::Text { area, text, .. } | Draw::Writing { area, text, .. } => {
                    let t = text.trim();
                    if !t.is_empty() {
                        batch.push(
                            json!({
                                "id": format!("txt_{idx}"),
                                "shape": "text",
                                "x0": area[0],
                                "y0": area[1],
                                "x1": area[2],
                                "y1": area[3],
                                "text": t,
                                "color": "violet",
                                "stay": "long",
                            })
                            .to_string(),
                        );
                    }
                }
                Draw::Stroke { points, .. } if points.len() >= 2 => {
                    let pts: Vec<[f32; 2]> = points.iter().map(|p| [p.0, p.1]).collect();
                    batch.push(
                        json!({
                            "id": format!("stk_{idx}"),
                            "shape": "line",
                            "points": pts,
                            "color": "violet",
                            "stay": "long",
                        })
                        .to_string(),
                    );
                }
                Draw::Fill { rect, ellipse, .. } => {
                    batch.push(
                        json!({
                            "id": format!("fil_{idx}"),
                            "shape": if *ellipse { "circle" } else { "box" },
                            "x0": rect[0],
                            "y0": rect[1],
                            "x1": rect[2],
                            "y1": rect[3],
                            "color": "violet",
                            "stay": "long",
                        })
                        .to_string(),
                    );
                }
                _ => {}
            }
        }
        if batch == self.last_payload {
            return Ok(());
        }
        if !self.last_payload.is_empty() {
            crate::android::input::annotate_json(&json!({"clear": true}).to_string());
        }
        for payload in &batch {
            crate::android::input::annotate_json(payload);
        }
        self.last_payload = batch;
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
