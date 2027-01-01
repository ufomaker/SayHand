//! macOS `.app` bundle scanner with Chinese localized display-name extraction.

use crate::macos::bridge;
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct AppEntry {
    zh_name: String,
    en_name: String,
    stem: String,
    path: PathBuf,
}

impl AppEntry {
    fn preferred_name(&self) -> &str {
        if !self.zh_name.is_empty() {
            &self.zh_name
        } else if !self.en_name.is_empty() {
            &self.en_name
        } else {
            &self.stem
        }
    }

    fn names(&self) -> [&str; 3] {
        [&self.zh_name, &self.en_name, &self.stem]
    }
}

fn scan_dir(dir: &Path, depth: u8, out: &mut Vec<AppEntry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let is_app = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"));
        if is_app && p.is_dir() {
            push_app(&p, out);
        } else if depth > 0 && p.is_dir() {
            scan_dir(&p, depth - 1, out);
        }
    }
}

fn push_app(p: &Path, out: &mut Vec<AppEntry>) {
    if out.iter().any(|e| e.path == p) {
        return;
    }
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    let (zh_name, en_name) = bridge::app_localized_names(&p.to_string_lossy());
    if !stem.is_empty() || !zh_name.is_empty() || !en_name.is_empty() {
        out.push(AppEntry {
            zh_name,
            en_name,
            stem,
            path: p.to_path_buf(),
        });
    }
}

fn scan_all() -> Vec<AppEntry> {
    let mut out = vec![];
    // Scan system apps first so core names (备忘录/文本编辑/计算器/终端) are prioritized before MOST truncation.
    scan_dir(Path::new("/System/Applications"), 0, &mut out);
    scan_dir(Path::new("/System/Applications/Utilities"), 0, &mut out);
    let finder = Path::new("/System/Library/CoreServices/Finder.app");
    if finder.is_dir() {
        push_app(finder, &mut out);
    }
    scan_dir(Path::new("/Applications"), 1, &mut out);
    if let Ok(home) = std::env::var("HOME") {
        scan_dir(&Path::new(&home).join("Applications"), 1, &mut out);
    }
    out
}

pub fn programs() -> Result<Vec<String>> {
    let pairs: Vec<(String, String)> = scan_all()
        .into_iter()
        .map(|e| (e.preferred_name().to_string(), e.path.to_string_lossy().into_owned()))
        .collect();
    Ok(crate::start_menu::only_programs(pairs))
}

/// Concise comma-separated summary of installed macOS apps for prompt injection.
/// Prefers the Chinese localized display name, appending `(EnglishName)` when distinct.
pub fn installed_apps_summary(limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    let mut out: Vec<String> = vec![];
    let mut seen: Vec<String> = vec![];
    for e in scan_all() {
        let primary = e.preferred_name().trim();
        if primary.is_empty() {
            continue;
        }
        let key = primary.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let en = if !e.en_name.is_empty() { e.en_name.trim() } else { e.stem.trim() };
        let label = if !en.is_empty() && !en.eq_ignore_ascii_case(primary) {
            format!("{primary}({en})")
        } else {
            primary.to_string()
        };
        out.push(label);
        if out.len() >= limit {
            break;
        }
    }
    out.join(", ")
}

pub fn resolve_app(query: &str) -> Option<PathBuf> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let ql = q.to_lowercase();
    let q_no_app = ql.strip_suffix(".app").unwrap_or(&ql);
    let all = scan_all();

    // 1. Exact match on zh / en / stem
    if let Some(e) = all
        .iter()
        .find(|e| e.names().iter().any(|n| !n.is_empty() && n.to_lowercase() == q_no_app))
    {
        return Some(e.path.clone());
    }
    // 2. Prefix match
    if let Some(e) = all
        .iter()
        .find(|e| e.names().iter().any(|n| !n.is_empty() && n.to_lowercase().starts_with(q_no_app)))
    {
        return Some(e.path.clone());
    }
    // 3. Substring match
    all.iter()
        .find(|e| e.names().iter().any(|n| !n.is_empty() && n.to_lowercase().contains(q_no_app)))
        .map(|e| e.path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_resolves_notes_and_textedit() {
        let list = programs().unwrap();
        assert!(!list.is_empty() && list.len() <= crate::start_menu::MOST);
        assert!(list.iter().any(|n| n == "备忘录" || n == "Notes"), "list missing Notes: {list:?}");
        assert!(list.iter().any(|n| n == "文本编辑" || n == "TextEdit"), "list missing TextEdit: {list:?}");
        let notes = resolve_app("备忘录").expect("resolve 备忘录");
        assert!(notes.ends_with("Notes.app"), "{notes:?}");
        let textedit = resolve_app("文本编辑").expect("resolve 文本编辑");
        assert!(textedit.ends_with("TextEdit.app"), "{textedit:?}");
        let summary = installed_apps_summary(15);
        assert!(!summary.is_empty(), "installed_apps_summary should not be empty");
        assert!(summary.split(", ").count() <= 15, "{summary}");
    }
}
