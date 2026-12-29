//! Android MediaProjection capture stub (A0; real implementation planned in A1).

use crate::displays::View;
use crate::frame::FrameStore;
use std::sync::Arc;

pub struct Capture;

pub fn start(_store: Arc<FrameStore>, _fps: u32, _view: Arc<View>) -> Capture {
    Capture
}
