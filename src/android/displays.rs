//! Android display stub (A0). Real display metrics arrive via Kotlin/MediaProjection in A1.

use crate::displays::Display;

#[derive(Clone, Copy, Debug)]
pub struct DisplayInfo {
    pub w: u32,
    pub h: u32,
    pub dpi: u32,
}

pub fn list() -> Vec<Display> {
    vec![]
}

pub fn stub_info() -> DisplayInfo {
    DisplayInfo { w: 0, h: 0, dpi: 0 }
}
