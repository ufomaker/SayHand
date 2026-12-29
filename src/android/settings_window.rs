//! Android settings UI stub (A0; real Kotlin settings page planned in A3).

pub fn push_quota(_snap: &crate::quota::Snapshot) {}

pub fn is_open() -> bool {
    false
}

pub fn complain(_what: &str) {}

pub fn show(_what: &str) {}

pub fn close() {}
