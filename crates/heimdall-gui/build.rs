//! On Windows, puts the screen reader helper DLLs next to the executable,
//! where Tolk looks for them at run time.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=windows");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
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
