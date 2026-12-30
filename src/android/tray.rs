//! Android tray shim (Android has no desktop system tray; status lives in the foreground notification).

use crate::app::App;
use std::sync::Arc;

pub fn serve(_app: Arc<App>) {}

pub fn refresh(_h: isize) {}

pub fn set_pale(_pale: bool) {}

pub fn menu_of_the_ball(_h: isize) {}

pub fn leave(_h: isize) {}
