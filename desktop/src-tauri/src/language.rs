use crate::workspace::Workspace;
use alyp_engine::i18n::Language;
use std::path::Path;

pub fn supported(code: &str) -> bool {
    code.is_empty() || Language::from_code(code).is_some()
}

pub fn saved(folder: &Path) -> Language {
    if folder.join("workspace.sqlite3").is_file()
        && let Ok(workspace) = Workspace::open(folder)
        && let Ok(code) = workspace.text("language")
        && let Some(language) = Language::from_code(&code)
    {
        return language;
    }
    preferred()
        .into_iter()
        .find_map(|tag| {
            let base = tag.split(['-', '_']).next()?.to_ascii_lowercase();
            Language::from_code(if base == "pt" { "pt-BR" } else { &base })
        })
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn preferred() -> Vec<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

    let mut count = 0;
    let mut size = 0;
    let read = |buffer, count: &mut u32, size: &mut u32| unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, count, buffer, size) != 0
    };
    if !read(std::ptr::null_mut(), &mut count, &mut size) || size == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u16; size as usize];
    if !read(buffer.as_mut_ptr(), &mut count, &mut size) {
        return Vec::new();
    }
    buffer
        .split(|&c| c == 0)
        .take(count as usize)
        .filter_map(|s| String::from_utf16(s).ok())
        .collect()
}

#[cfg(target_os = "macos")]
pub fn preferred() -> Vec<String> {
    let languages = objc2_foundation::NSLocale::preferredLanguages();
    (0..languages.count())
        .map(|index| languages.objectAtIndex(index).to_string())
        .collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn preferred() -> Vec<String> {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .map(|value| {
            value
                .split(':')
                .map(|tag| {
                    tag.split(['.', '@'])
                        .next()
                        .unwrap_or_default()
                        .replace('_', "-")
                })
                .collect()
        })
        .unwrap_or_default()
}
