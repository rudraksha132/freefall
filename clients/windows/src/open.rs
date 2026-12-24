//! Pure target parsing, URL validation, and Private-mode checks for Windows `open`.
//! OS-neutral so unit tests run on every platform in CI.

use std::path::{Path, PathBuf};

use freefall_client_core::backend::OpenKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownFolder {
    Desktop,
    Documents,
    Downloads,
    Music,
    Pictures,
    Videos,
    Home,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedTarget {
    Url(String),
    Mailto(String),
    KnownFolder(KnownFolder),
    Path(String),
    App(String),
}

impl ParsedTarget {
    pub fn kind(&self) -> OpenKind {
        match self {
            ParsedTarget::Url(_) => OpenKind::Url,
            ParsedTarget::Mailto(_) => OpenKind::Draft,
            ParsedTarget::KnownFolder(_) => OpenKind::Folder,
            ParsedTarget::Path(_) => OpenKind::Folder,
            ParsedTarget::App(_) => OpenKind::App,
        }
    }
}

pub fn classify_target(raw: &str) -> Result<ParsedTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("open_not_found: empty open target".into());
    }

    if let Some(scheme) = extract_scheme(trimmed) {
        let lower = scheme.to_ascii_lowercase();
        return match lower.as_str() {
            "http" | "https" => {
                validate_http_url(trimmed)?;
                Ok(ParsedTarget::Url(trimmed.to_string()))
            }
            "mailto" => {
                validate_mailto_url(trimmed)?;
                Ok(ParsedTarget::Mailto(trimmed.to_string()))
            }
            _ => Err(format!("open_scheme_refused: scheme '{lower}' is not permitted")),
        };
    }

    if let Some(kf) = parse_known_folder(trimmed) {
        return Ok(ParsedTarget::KnownFolder(kf));
    }

    if looks_like_path(trimmed) {
        return Ok(ParsedTarget::Path(trimmed.to_string()));
    }

    Ok(ParsedTarget::App(trimmed.to_string()))
}

fn extract_scheme(s: &str) -> Option<&str> {
    let colon = s.find(':')?;
    // A single ASCII letter followed by `:` is a Windows drive path (`C:\...`, `D:/...`).
    if colon == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    if colon == 0 {
        return None;
    }
    let prefix = &s[..colon];
    if !prefix.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    if !prefix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    // Distinguish `scheme://...` or `mailto:...` from incidental colons in filenames.
    let rest = &s[colon + 1..];
    if rest.starts_with("//") || prefix.eq_ignore_ascii_case("mailto") || !rest.contains('\\') {
        Some(prefix)
    } else {
        None
    }
}

fn validate_http_url(url: &str) -> Result<(), String> {
    if url.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return Err("open_invalid_url: URL contains whitespace or control characters".into());
    }
    let Some((_, after_scheme)) = url.split_once("://") else {
        return Err("open_invalid_url: URL is missing '://'".into());
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err("open_invalid_url: URL is missing a host".into());
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, right)| right);
    if host_port.is_empty() {
        return Err("open_invalid_url: URL is missing a host".into());
    }
    if host_port.starts_with('[') {
        if !host_port.contains(']') {
            return Err("open_invalid_url: unclosed IPv6 host literal".into());
        }
    } else if host_port.starts_with(':') {
        return Err("open_invalid_url: URL host cannot be empty before port".into());
    }
    Ok(())
}

fn validate_mailto_url(url: &str) -> Result<(), String> {
    if url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err("open_invalid_url: mailto URL contains whitespace or control characters".into());
    }
    let Some((_, rest)) = url.split_once(':') else {
        return Err("open_invalid_url: invalid mailto URL".into());
    };
    let recipients = rest.split('?').next().unwrap_or_default();
    if recipients.is_empty() {
        return Err("open_invalid_url: mailto URL is missing recipient".into());
    }
    for addr in recipients.split(',') {
        let Some((local, domain)) = addr.split_once('@') else {
            return Err("open_invalid_url: invalid mailto address".into());
        };
        if local.is_empty() || domain.is_empty() || domain.starts_with('.') || domain.ends_with('.') {
            return Err("open_invalid_url: invalid mailto address".into());
        }
    }
    Ok(())
}

fn parse_known_folder(name: &str) -> Option<KnownFolder> {
    let normalized = name.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "desktop" => Some(KnownFolder::Desktop),
        "documents" | "my documents" => Some(KnownFolder::Documents),
        "downloads" => Some(KnownFolder::Downloads),
        "music" | "my music" => Some(KnownFolder::Music),
        "pictures" | "my pictures" => Some(KnownFolder::Pictures),
        "videos" | "my videos" => Some(KnownFolder::Videos),
        "home" | "userprofile" | "~" => Some(KnownFolder::Home),
        _ => None,
    }
}

fn looks_like_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    s.starts_with("~/")
        || s.starts_with("~\\")
        || s.starts_with("\\\\")
        || s.starts_with('/')
        || s.starts_with('\\')
        || s.starts_with("./")
        || s.starts_with(".\\")
        || s.starts_with("../")
        || s.starts_with("..\\")
}

/// Normalize an application or executable name for comparison and matching.
pub fn normalize_app_key(name: &str) -> String {
    let trimmed = name.trim().trim_matches('"');
    let stem = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    let lower = stem.to_ascii_lowercase();
    let no_ext = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".lnk"))
        .unwrap_or(&lower);
    no_ext.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

fn canonical_app_family(key: &str) -> &str {
    match key {
        "notepad" => "notepad",
        "calc" | "calculator" | "calculatorapp" | "win32calc" => "calculator",
        "msedge" | "edge" | "microsoftedge" => "msedge",
        "chrome" | "googlechrome" => "chrome",
        "firefox" | "mozillafirefox" => "firefox",
        "explorer" | "fileexplorer" | "windowsexplorer" => "explorer",
        "mspaint" | "paint" => "mspaint",
        "code" | "vscode" | "visualstudiocode" => "vscode",
        "wt" | "windowsterminal" | "terminal" => "windowsterminal",
        "powershell" | "pwsh" | "windowspowershell" => "powershell",
        "cmd" | "commandprompt" => "cmd",
        "taskmgr" | "taskmanager" => "taskmgr",
        "winword" | "word" | "microsoftword" => "word",
        "excel" | "microsoftexcel" => "excel",
        "powerpnt" | "powerpoint" | "microsoftpowerpoint" => "powerpoint",
        other => other,
    }
}

pub fn app_matches(requested: &str, bound: &str) -> bool {
    let req_key = normalize_app_key(requested);
    let bound_key = normalize_app_key(bound);
    if req_key.is_empty() || bound_key.is_empty() {
        return false;
    }
    req_key == bound_key || canonical_app_family(&req_key) == canonical_app_family(&bound_key)
}

pub fn check_private_binding(parsed: &ParsedTarget, bound: Option<&str>) -> Result<(), String> {
    let Some(bound_app) = bound else {
        return Ok(());
    };
    match parsed {
        ParsedTarget::App(app) if app_matches(app, bound_app) => Ok(()),
        ParsedTarget::Path(path) if app_matches(path, bound_app) => Ok(()),
        _ => Err(format!(
            "off_target_app: cannot open something outside '{bound_app}' in Private mode"
        )),
    }
}

/// Ordered list of executable filenames to probe for an app name.
pub fn candidate_exe_names(query: &str) -> Vec<String> {
    let trimmed = query.trim().trim_matches('"');
    let mut out = Vec::new();
    let mut push = |name: &str| {
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    };
    if trimmed.to_ascii_lowercase().ends_with(".exe") {
        push(trimmed);
    } else {
        push(&format!("{trimmed}.exe"));
    }
    match canonical_app_family(&normalize_app_key(trimmed)) {
        "notepad" => push("notepad.exe"),
        "calculator" => {
            push("calc.exe");
            push("CalculatorApp.exe");
        }
        "msedge" => push("msedge.exe"),
        "chrome" => push("chrome.exe"),
        "firefox" => push("firefox.exe"),
        "explorer" => push("explorer.exe"),
        "mspaint" => push("mspaint.exe"),
        "vscode" => push("Code.exe"),
        "windowsterminal" => {
            push("wt.exe");
            push("WindowsTerminal.exe");
        }
        "powershell" => {
            push("pwsh.exe");
            push("powershell.exe");
        }
        "cmd" => push("cmd.exe"),
        "taskmgr" => push("Taskmgr.exe"),
        "word" => push("WINWORD.EXE"),
        "excel" => push("EXCEL.EXE"),
        "powerpoint" => push("POWERPNT.EXE"),
        _ => {}
    }
    out
}

pub fn expand_tilde(path: &str, home_dir: Option<&Path>) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
        && let Some(home) = home_dir
    {
        return home.join(rest);
    }
    if path == "~"
        && let Some(home) = home_dir
    {
        return home.to_path_buf();
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_allowed_urls_and_refuses_unsafe_schemes() {
        assert_eq!(
            classify_target("https://example.com/path?q=1").unwrap(),
            ParsedTarget::Url("https://example.com/path?q=1".into())
        );
        assert_eq!(
            classify_target("http://localhost:8080").unwrap(),
            ParsedTarget::Url("http://localhost:8080".into())
        );
        assert_eq!(
            classify_target("mailto:alice@example.com").unwrap(),
            ParsedTarget::Mailto("mailto:alice@example.com".into())
        );

        for refused in [
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "ms-msdt:id",
            "ftp://example.com",
            "cmd://calc",
        ] {
            let err = classify_target(refused).unwrap_err();
            assert!(err.starts_with("open_scheme_refused:"), "{refused}: {err}");
        }

        for invalid in ["https://", "http://bad host", "https://[::1", "mailto:", "mailto:nope"] {
            let err = classify_target(invalid).unwrap_err();
            assert!(err.starts_with("open_invalid_url:"), "{invalid}: {err}");
        }
    }

    #[test]
    fn classifies_known_folders_paths_and_apps() {
        assert_eq!(
            classify_target("Downloads").unwrap(),
            ParsedTarget::KnownFolder(KnownFolder::Downloads)
        );
        assert_eq!(
            classify_target(r"C:\Work\Documents").unwrap(),
            ParsedTarget::Path(r"C:\Work\Documents".into())
        );
        assert_eq!(classify_target("Notepad").unwrap(), ParsedTarget::App("Notepad".into()));
    }

    #[test]
    fn enforces_private_mode_target_binding() {
        let notepad = classify_target("notepad.exe").unwrap();
        assert!(check_private_binding(&notepad, Some("Notepad")).is_ok());

        let calc = classify_target("Calculator").unwrap();
        let err = check_private_binding(&calc, Some("Notepad")).unwrap_err();
        assert!(err.starts_with("off_target_app:"), "{err}");

        let url = classify_target("https://example.com").unwrap();
        let err = check_private_binding(&url, Some("Notepad")).unwrap_err();
        assert!(err.starts_with("off_target_app:"), "{err}");

        let folder = classify_target("Desktop").unwrap();
        let err = check_private_binding(&folder, Some("Notepad")).unwrap_err();
        assert!(err.starts_with("off_target_app:"), "{err}");
    }

    #[test]
    fn matches_windows_app_aliases_and_candidate_exes() {
        assert!(app_matches("Notepad", "notepad.exe"));
        assert!(app_matches("Microsoft Edge", "msedge.exe"));
        assert!(app_matches("Visual Studio Code", "Code.exe"));
        assert!(!app_matches("Calculator", "notepad.exe"));

        let cands = candidate_exe_names("Visual Studio Code");
        assert!(cands.iter().any(|c| c == "Code.exe"));
    }
}
