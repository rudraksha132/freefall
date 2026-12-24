//! Win32 `open` implementation: known folders, Windows apps, and validated links.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use freefall_client_core::backend::{OpenKind, OpenOutcome};
use freefall_client_core::protocol::Mode;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonStartMenu, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
    FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
    FOLDERID_StartMenu, FOLDERID_System, FOLDERID_Videos, KNOWN_FOLDER_FLAG, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, SW_SHOWNORMAL};
use windows::core::{GUID, PCWSTR};

use crate::open::{
    KnownFolder, ParsedTarget, candidate_exe_names, check_private_binding, classify_target, expand_tilde,
    normalize_app_key,
};

pub fn open(target: &str, mode: Mode, bound: Option<&str>) -> Result<OpenOutcome, String> {
    let parsed = classify_target(target)?;
    check_private_binding(&parsed, bound)?;
    if mode == Mode::DryRun {
        return Ok(OpenOutcome {
            kind: parsed.kind(),
            opened_app: None,
        });
    }

    let n_show = if mode == Mode::Background {
        SW_SHOWNOACTIVATE.0
    } else {
        SW_SHOWNORMAL.0
    };

    match parsed {
        ParsedTarget::Url(url) => {
            shell_open(&url, n_show)?;
            Ok(OpenOutcome {
                kind: OpenKind::Url,
                opened_app: None,
            })
        }
        ParsedTarget::Mailto(url) => {
            shell_open(&url, n_show)?;
            Ok(OpenOutcome {
                kind: OpenKind::Draft,
                opened_app: None,
            })
        }
        ParsedTarget::KnownFolder(kf) => {
            let folder = known_folder_path(kf)?;
            if !folder.is_dir() {
                return Err(format!("open_not_found: folder '{}' does not exist", folder.display()));
            }
            shell_open_path(&folder, n_show)?;
            Ok(OpenOutcome {
                kind: OpenKind::Folder,
                opened_app: Some("File Explorer".to_string()),
            })
        }
        ParsedTarget::Path(raw) => {
            let home = known_folder_path(KnownFolder::Home).ok();
            let resolved = expand_tilde(&raw, home.as_deref());
            if resolved.is_dir() {
                shell_open_path(&resolved, n_show)?;
                return Ok(OpenOutcome {
                    kind: OpenKind::Folder,
                    opened_app: Some("File Explorer".to_string()),
                });
            }
            if resolved.is_file() {
                let ext = resolved
                    .extension()
                    .and_then(OsStr::to_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "exe" | "lnk") {
                    shell_open_path(&resolved, n_show)?;
                    return Ok(OpenOutcome {
                        kind: OpenKind::App,
                        opened_app: display_name_for_path(&resolved),
                    });
                }
                return Err(format!(
                    "open_not_found: '{}' is not a folder or application",
                    resolved.display()
                ));
            }
            Err(format!("open_not_found: '{}' does not exist", resolved.display()))
        }
        ParsedTarget::App(name) => {
            let resolved = find_app(&name)?;
            shell_open_path(&resolved, n_show)?;
            Ok(OpenOutcome {
                kind: OpenKind::App,
                opened_app: display_name_for_path(&resolved),
            })
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn shell_open(target: &str, n_show: i32) -> Result<(), String> {
    let verb_w = wide("open");
    let file_w = wide(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        hwnd: HWND::default(),
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: PCWSTR::null(),
        lpDirectory: PCWSTR::null(),
        nShow: n_show,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).map_err(|e| format!("open_not_found: ShellExecuteExW failed: {e}"))?;
        if !info.hProcess.is_invalid() {
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

fn shell_open_path(path: &Path, n_show: i32) -> Result<(), String> {
    shell_open(&path.to_string_lossy(), n_show)
}

fn known_folder_guid(id: &GUID) -> Result<PathBuf, String> {
    unsafe {
        let ptr = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None)
            .map_err(|e| format!("open_not_found: known folder lookup failed: {e}"))?;
        let s = ptr
            .to_string()
            .map_err(|e| format!("open_not_found: invalid folder path: {e}"))?;
        CoTaskMemFree(Some(ptr.0 as *const _));
        Ok(PathBuf::from(s))
    }
}

fn known_folder_path(kf: KnownFolder) -> Result<PathBuf, String> {
    let guid = match kf {
        KnownFolder::Desktop => &FOLDERID_Desktop,
        KnownFolder::Documents => &FOLDERID_Documents,
        KnownFolder::Downloads => &FOLDERID_Downloads,
        KnownFolder::Music => &FOLDERID_Music,
        KnownFolder::Pictures => &FOLDERID_Pictures,
        KnownFolder::Videos => &FOLDERID_Videos,
        KnownFolder::Home => &FOLDERID_Profile,
    };
    known_folder_guid(guid)
}

fn display_name_for_path(path: &Path) -> Option<String> {
    path.file_stem().and_then(OsStr::to_str).map(str::to_string)
}

fn find_app(name: &str) -> Result<PathBuf, String> {
    let candidates = candidate_exe_names(name);
    let wanted_key = normalize_app_key(name);

    // 1. Registered App Paths in HKCU / HKLM.
    for exe in &candidates {
        if let Some(p) = lookup_app_paths(exe) {
            return Ok(p);
        }
    }

    // 2. System32 / PATH directories.
    if let Ok(sys_dir) = known_folder_guid(&FOLDERID_System) {
        for exe in &candidates {
            let p = sys_dir.join(exe);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for exe in &candidates {
                let p = dir.join(exe);
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
    }

    // 3. Start Menu shortcuts (.lnk), which cover Store/UWP and desktop apps.
    for guid in [&FOLDERID_StartMenu, &FOLDERID_CommonStartMenu] {
        if let Ok(menu) = known_folder_guid(guid)
            && let Some(p) = find_lnk_in_dir(&menu, &wanted_key, 4)
        {
            return Ok(p);
        }
    }

    // 4. Direct executables under Program Files / LocalAppData\Programs.
    for guid in [
        &FOLDERID_ProgramFiles,
        &FOLDERID_ProgramFilesX86,
        &FOLDERID_LocalAppData,
    ] {
        if let Ok(base) = known_folder_guid(guid) {
            let roots = if *guid == FOLDERID_LocalAppData {
                vec![base.join("Programs")]
            } else {
                vec![base]
            };
            for root in roots {
                if let Some(p) = find_exe_in_dir(&root, &candidates, 3) {
                    return Ok(p);
                }
            }
        }
    }

    Err(format!("open_not_found: could not find '{name}'"))
}

fn lookup_app_paths(exe: &str) -> Option<PathBuf> {
    let subkey = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
    let subkey_w = wide(&subkey);
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut hkey = HKEY::default();
        let status = unsafe { RegOpenKeyExW(hive, PCWSTR(subkey_w.as_ptr()), Some(0), KEY_READ, &mut hkey) };
        if status.is_err() {
            continue;
        }
        let val = read_reg_default_string(hkey);
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if let Some(raw) = val {
            let cleaned = raw.trim().trim_matches('"');
            let expanded = expand_env_vars(cleaned);
            let p = PathBuf::from(expanded);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn read_reg_default_string(hkey: HKEY) -> Option<String> {
    let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE(0);
    let mut len = 0u32;
    let status = unsafe { RegQueryValueExW(hkey, PCWSTR::null(), None, Some(&mut ty), None, Some(&mut len)) };
    if status.is_err() || len < 2 || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2)];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR::null(),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut len),
        )
    };
    if status.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if let Ok(val) = std::env::var(name) {
                out.push_str(&val);
            } else {
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn find_lnk_in_dir(dir: &Path, wanted_key: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if p
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(stem) = p.file_stem().and_then(OsStr::to_str)
            && normalize_app_key(stem) == wanted_key
        {
            return Some(p);
        }
    }
    for sub in subdirs {
        if let Some(found) = find_lnk_in_dir(&sub, wanted_key, depth - 1) {
            return Some(found);
        }
    }
    None
}

fn find_exe_in_dir(dir: &Path, candidates: &[String], depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if let Some(name) = p.file_name().and_then(OsStr::to_str)
            && candidates.iter().any(|c| c.eq_ignore_ascii_case(name))
        {
            return Some(p);
        }
    }
    for sub in subdirs {
        if let Some(found) = find_exe_in_dir(&sub, candidates, depth - 1) {
            return Some(found);
        }
    }
    None
}
