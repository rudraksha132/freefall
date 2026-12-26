use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    for tool in ["rc.exe", "llvm-rc.exe", "llvm-rc"] {
        if Command::new(tool).arg("/?").output().is_ok() {
            return Some(PathBuf::from(tool));
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        versions.sort();
        for ver in versions.into_iter().rev() {
            let candidate = ver.join("x64").join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=freefall-windows.manifest");
    println!("cargo:rerun-if-changed=packaging/freefall.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
        let manifest = manifest_dir.join("freefall-windows.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());

        let ico = manifest_dir.join("packaging").join("freefall.ico");
        if ico.is_file()
            && let Some(out_dir) = std::env::var_os("OUT_DIR").map(PathBuf::from)
            && let Some(rc_bin) = find_rc()
        {
            let rc_path = out_dir.join("freefall-icon.rc");
            let res_path = out_dir.join("freefall-icon.res");
            let ico_escaped = ico.display().to_string().replace('\\', "\\\\");
            let rc_body = format!("1 ICON \"{ico_escaped}\"\n");
            if std::fs::write(&rc_path, rc_body).is_ok()
                && Command::new(&rc_bin)
                    .arg("/nologo")
                    .arg("/fo")
                    .arg(&res_path)
                    .arg(&rc_path)
                    .status()
                    .is_ok_and(|s| s.success())
                && res_path.is_file()
            {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
        }
    }
}
