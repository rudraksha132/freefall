//! Win32 helpers for the desktop app: light/dark theme detection,
//! `HKCU\Environment` API key persistence, clipboard text, window lists,
//! and crisp text-alpha blitting onto premultiplied BGRA canvases.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::copy_nonoverlapping;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, FW_BOLD, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, GdiFlush, HGDIOBJ, SelectObject, SetBkColor,
    SetTextColor,
};
use windows::Win32::Graphics::Gdi::{DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, DrawTextW};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{PCWSTR, w};

use crate::canvas::Canvas;
use crate::companion::Color;
use crate::win::probe;

pub fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn is_dark_theme() -> bool {
    let mut hkey = HKEY::default();
    let sub = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let ok = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub, Some(0), KEY_READ, &mut hkey) }.is_ok();
    if !ok {
        return true;
    }
    let mut ty = REG_VALUE_TYPE(0);
    let mut val = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            w!("AppsUseLightTheme"),
            None,
            Some(&mut ty),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status.is_ok() && ty == REG_DWORD {
        val == 0
    } else {
        true
    }
}

pub fn get_env(name: &str) -> Option<String> {
    if let Some(v) = get_user_env_registry(name) {
        return Some(v);
    }
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

pub fn get_user_env_registry(name: &str) -> Option<String> {
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w!("Environment"), Some(0), KEY_READ, &mut hkey) }.is_err() {
        return None;
    }
    let name_w = wide(name);
    let mut ty = REG_VALUE_TYPE(0);
    let mut len = 0u32;
    let status = unsafe { RegQueryValueExW(hkey, PCWSTR(name_w.as_ptr()), None, Some(&mut ty), None, Some(&mut len)) };
    let res = if status.is_ok() && len >= 2 && (ty == REG_SZ || ty == REG_EXPAND_SZ) {
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let st2 = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&mut len),
            )
        };
        if st2.is_ok() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            (!s.is_empty()).then_some(s)
        } else {
            None
        }
    } else {
        None
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res
}

pub fn set_user_env(name: &str, value: &str) -> Result<(), String> {
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Environment"),
            Some(0),
            None,
            windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("could not open HKCU\\Environment: {:?}", status));
    }
    let name_w = wide(name);
    let res = if value.trim().is_empty() {
        let st = unsafe { RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr())) };
        if st.is_err() && st.0 != 2 {
            Err(format!("could not delete {name}: {:?}", st))
        } else {
            Ok(())
        }
    } else {
        let val_w = wide(value.trim());
        let bytes = unsafe { std::slice::from_raw_parts(val_w.as_ptr().cast::<u8>(), val_w.len() * 2) };
        let st = unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
        if st.is_err() {
            Err(format!("could not write {name}: {:?}", st))
        } else {
            Ok(())
        }
    };
    unsafe {
        let _ = RegCloseKey(hkey);
        let env_w = w!("Environment");
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(env_w.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            250,
            None,
        );
    }
    res
}

pub fn copy_text_to_clipboard(hwnd: HWND, text: &str) -> Result<(), String> {
    for attempt in 0..8 {
        match unsafe { OpenClipboard(Some(hwnd)) } {
            Ok(()) => break,
            Err(e) => {
                if attempt == 7 {
                    return Err(format!("clipboard open failed: {e}"));
                }
                std::thread::sleep(Duration::from_millis(12));
            }
        }
    }
    let res = (|| unsafe {
        EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
        let data = wide(text);
        let byte_len = data.len() * 2;
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, byte_len).map_err(|e| format!("GlobalAlloc: {e}"))?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
            return Err("GlobalLock failed".into());
        }
        copy_nonoverlapping(data.as_ptr().cast::<u8>(), ptr.cast::<u8>(), byte_len);
        let _ = GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_err() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
            return Err("SetClipboardData failed".into());
        }
        Ok(())
    })();
    unsafe {
        let _ = CloseClipboard();
    }
    res
}

/// Unique visible top-level app executable stems (for the Private-mode picker).
pub fn list_running_app_names() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let me = std::process::id();
    for w in probe::raw_windows() {
        if w.pid == me || w.pid == 0 {
            continue;
        }
        if !w.visible || w.cloaked || w.iconic {
            continue;
        }
        if w.bounds[2] - w.bounds[0] < 80 || w.bounds[3] - w.bounds[1] < 50 {
            continue;
        }
        let Some(img) = probe::image_path(w.pid) else {
            continue;
        };
        let Some(stem) = Path::new(&img).file_stem().and_then(OsStr::to_str) else {
            continue;
        };
        let lower = stem.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "applicationframehost"
                | "windowsterminal"
                | "searchhost"
                | "shellexperiencehost"
                | "startmenuexperiencehost"
        ) {
            continue;
        }
        if !names.iter().any(|n| n.eq_ignore_ascii_case(stem)) {
            names.push(stem.to_string());
        }
    }
    names.sort_by_key(|s| s.to_ascii_lowercase());
    names
}

pub fn make_font(height_px: i32, weight: i32, face: &str) -> HGDIOBJ {
    let face_w = wide(face);
    let hfont = unsafe {
        CreateFontW(
            -height_px.max(10),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
            windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
            windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
            windows::Win32::Graphics::Gdi::ANTIALIASED_QUALITY,
            0,
            PCWSTR(face_w.as_ptr()),
        )
    };
    HGDIOBJ(hfont.0)
}

pub fn font_weight(name: &str) -> i32 {
    match name {
        "bold" => FW_BOLD.0 as i32,
        "semibold" => FW_SEMIBOLD.0 as i32,
        "medium" => FW_MEDIUM.0 as i32,
        _ => FW_NORMAL.0 as i32,
    }
}

/// Draw crisp anti-aliased text onto a premultiplied BGRA `Canvas` by rendering
/// white-on-black into a temporary DIB and converting sRGB luminance to
/// perceptual coverage so fonts are rich and never look thin or pale.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_alpha(
    canvas: &mut Canvas,
    text: &str,
    x: i32,
    y: i32,
    max_w: i32,
    max_h: i32,
    px_size: i32,
    weight: i32,
    color: Color,
    wrap: bool,
) -> (i32, i32) {
    if text.is_empty() || max_w <= 2 || max_h <= 2 {
        return (0, 0);
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return (0, 0);
        }
        let font = make_font(px_size, weight, "Segoe UI");
        let old_font = SelectObject(dc, font);

        let mut text_w: Vec<u16> = OsStr::new(text).encode_wide().collect();
        let flags = if wrap {
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX
        } else {
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX
        };
        let mut calc = RECT {
            left: 0,
            top: 0,
            right: max_w,
            bottom: max_h,
        };
        DrawTextW(dc, &mut text_w, &mut calc, flags | DT_CALCRECT);
        let tw = (calc.right - calc.left + 2).clamp(1, max_w);
        let th = (calc.bottom - calc.top + 2).clamp(1, max_h);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                biHeight: -th, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        if let Ok(hbmp) = bmp {
            if !bits.is_null() {
                let old_bmp = SelectObject(dc, HGDIOBJ(hbmp.0));
                SetBkColor(dc, windows::Win32::Foundation::COLORREF(0x0000_0000));
                SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: tw,
                    bottom: th,
                };
                DrawTextW(dc, &mut text_w, &mut rc, flags);
                let _ = GdiFlush();

                let src = std::slice::from_raw_parts(bits.cast::<u8>(), (tw as usize) * (th as usize) * 4);
                for row in 0..th {
                    for col in 0..tw {
                        let i = ((row as usize) * (tw as usize) + (col as usize)) * 4;
                        let raw = (src[i] as f64 + src[i + 1] as f64 + src[i + 2] as f64) / (3.0 * 255.0);
                        if raw > 0.01 {
                            let cov = raw.powf(0.45);
                            canvas.blend_px(x + col, y + row, color, cov);
                        }
                    }
                }
                SelectObject(dc, old_bmp);
            }
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
        }

        SelectObject(dc, old_font);
        let _ = DeleteObject(font);
        let _ = DeleteDC(dc);
        (tw, th)
    }
}

/// Measure text `(width, height)` in pixels without allocating a DIB.
pub fn measure_text(text: &str, max_w: i32, px_size: i32, weight: i32, wrap: bool) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return (0, 0);
        }
        let font = make_font(px_size, weight, "Segoe UI");
        let old_font = SelectObject(dc, font);
        let mut text_w: Vec<u16> = OsStr::new(text).encode_wide().collect();
        let flags = if wrap {
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT
        } else {
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT
        };
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: max_w.max(10),
            bottom: 2000,
        };
        DrawTextW(dc, &mut text_w, &mut rc, flags);
        SelectObject(dc, old_font);
        let _ = DeleteObject(font);
        let _ = DeleteDC(dc);
        ((rc.right - rc.left).max(0), (rc.bottom - rc.top).max(0))
    }
}

/// Blit a premultiplied top-down BGRA `Canvas` onto an opaque target `HDC`.
pub fn blit_canvas(hdc: windows::Win32::Graphics::Gdi::HDC, canvas: &Canvas) {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: canvas.width as i32,
            biHeight: -(canvas.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::SetDIBitsToDevice(
            hdc,
            0,
            0,
            canvas.width,
            canvas.height,
            0,
            0,
            0,
            canvas.height,
            canvas.data.as_ptr().cast::<core::ffi::c_void>(),
            &bmi,
            DIB_RGB_COLORS,
        );
    }
}

pub fn app_log_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(std::path::PathBuf::from(base).join(".freefall").join("windows-app.log"))
}

pub fn append_log(message: &str) {
    let Some(path) = app_log_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(file, "{message}");
    }
}
