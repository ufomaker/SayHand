//! The names of the programs in the start menu, so that a model that only hears the user can say which of them to open.
#[cfg(windows)]
use anyhow::Context;
use anyhow::Result;
#[cfg(windows)]
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
#[cfg(windows)]
use windows::core::PWSTR;

/// A question with choices takes 255 of them at most, and one of them is "none".
pub const MOST: usize = 254;

/// Read once at the start. It takes a few milliseconds up to a second, depending on how much is installed.
#[cfg(windows)]
pub fn programs() -> Result<Vec<String>> {
    // the shell wants a thread of its own kind, and ours are of another one
    let all = std::thread::spawn(|| unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let all = entries();
        CoUninitialize();
        all
    });
    Ok(only_programs(all.join().ok().context("读取开始菜单失败")??))
}

#[cfg(target_os = "macos")]
pub fn programs() -> Result<Vec<String>> {
    crate::macos::start_menu::programs()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn programs() -> Result<Vec<String>> {
    Ok(vec![])
}

/// Everything in the start menu: what it is called, and what it stands for.
#[cfg(windows)]
unsafe fn entries() -> Result<Vec<(String, String)>> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let list: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let (mut out, mut next) = (vec![], [None]);
        // at the end it says "false", which is no error, and gives nothing
        while list.Next(&mut next, None).is_ok() {
            let Some(item) = next[0].take() else { break };
            out.push((name(&item, SIGDN_NORMALDISPLAY)?, name(&item, SIGDN_PARENTRELATIVEPARSING).unwrap_or_default()));
        }
        Ok(out)
    }
}

#[cfg(windows)]
unsafe fn name(item: &IShellItem, kind: SIGDN) -> Result<String> {
    unsafe {
        let p: PWSTR = item.GetDisplayName(kind)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as _));
        Ok(s?)
    }
}

/// Without what nobody asks for by voice: web pages, papers, and what removes a program. Each name once, for one has to be enough to find it.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn only_programs(all: Vec<(String, String)>) -> Vec<String> {
    const PAPERS: [&str; 9] = [".html", ".htm", ".pdf", ".txt", ".chm", ".url", ".rtf", ".md", ".hlp"];
    const WORDS: [&str; 11] = ["uninstall", "卸载", "documentation", " docs", "manual", "readme", "release notes", "faq", " website", "用户手册", "帮助文档"];
    let mut out: Vec<String> = vec![];
    for (name, what) in all {
        let (name, n, w) = (name.trim(), name.to_lowercase(), what.to_lowercase());
        let program = !w.starts_with("http") && !PAPERS.iter().any(|p| w.ends_with(p)) && !w.contains("unins") && !WORDS.iter().any(|p| n.contains(p));
        if program && !name.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name.into());
        }
    }
    out.truncate(MOST);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn papers_and_uninstallers_are_no_programs() {
        let e = |n: &str, w: &str| (n.to_string(), w.to_string());
        let all = vec![
            e("记事本", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"), e("Google Chrome", "Chrome"), e("ChatGPT", "a"), e("ChatGPT ", "b"), e("Counter-Strike 2", "steam://rungameid/730"),
            e("获取帮助", "Microsoft.GetHelp_8wekyb3d8bbwe!App"), e("Node.js website", "https://nodejs.org/"), e("ReadMe", "{7C5A40EF}\\Afterburner\\Doc\\ReadMe.pdf"),
            e("卸载某输入法", "x"), e("三角洲行动", "{6D8}\\launcher.exe"), e("Uninstall Telegram", "unins000.exe"), e("用户手册 (PDF, English)", "a.pdf"),
        ];
        assert_eq!(only_programs(all), ["记事本", "Google Chrome", "ChatGPT", "Counter-Strike 2", "获取帮助", "三角洲行动"]);
        assert_eq!(only_programs((0..400).map(|i| e(&format!("程序 {i}"), "x")).collect()).len(), MOST);
    }

    #[test]
    fn this_pc_has_some() {
        let all = programs().unwrap();
        // how many, not which ones: that is nobody's business
        println!("{} programs", all.len());
        assert!(!all.is_empty() && all.len() <= MOST);
    }
}
