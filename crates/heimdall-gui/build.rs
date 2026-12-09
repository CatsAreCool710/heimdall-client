//! Platform fix-ups for the desktop app's build:
//! - On Windows, puts the screen reader helper DLLs next to the executable,
//!   where Tolk looks for them at run time.
//! - On Linux, links SDL3 when it is installed: wxWidgets 3.3 builds its
//!   sound support against SDL3 if it finds it, but wxdragon-sys only adds
//!   SDL2 to the link. The linker drops it again if nothing uses it.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=windows");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => copy_screen_reader_dlls(),
        Ok("linux") => {
            // Only the link flags are wanted; a missing SDL3 is fine.
            let _ = pkg_config::Config::new().probe("sdl3");
        }
        _ => {}
    }
}

fn copy_screen_reader_dlls() {
    // OUT_DIR sits somewhere under target/<profile>; walk up to it.
    let profile = std::env::var("PROFILE").unwrap();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let Some(bin_dir) = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == profile.as_str()))
    else {
        println!(
            "cargo:warning=could not find the {profile} folder to copy screen reader DLLs into"
        );
        return;
    };
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("windows");
    for dll in ["nvdaControllerClient64.dll", "SAAPI64.dll"] {
        if let Err(e) = std::fs::copy(src.join(dll), bin_dir.join(dll)) {
            println!("cargo:warning=copying {dll}: {e}");
        }
    }
}
