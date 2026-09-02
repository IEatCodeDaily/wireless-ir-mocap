fn main() {
    tauri_build::build();
    copy_opencv_dll();
}

/// Copies the OpenCV shared library next to the compiled artifact so the app
/// can load it at runtime, and so the Tauri bundler picks it up for the
/// MSI/NSIS installer.
///
/// Source priority:
///   1. Project-local copy at `<manifest>/libs/opencv_world4130.dll`
///      (keeps the build self-contained, independent of the choco path).
///   2. `$OPENCV_DIR/bin/opencv_world4130.dll`.
///   3. Hard-coded fallback `C:\tools\opencv\build\x64\vc16\bin\`.
fn copy_opencv_dll() {
    // Only meaningful when targeting Windows.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    // Re-run this script if any of the inputs change.
    println!("cargo:rerun-if-env-changed=OPENCV_DIR");
    println!("cargo:rerun-if-changed=libs/opencv_world4130.dll");

    const DLL_NAME: &str = "opencv_world4130.dll";
    const FALLBACK_DIR: &str = r"C:\tools\opencv\build\x64\vc16\bin";

    let manifest_dir = std::path::PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"),
    );
    let local_dll = manifest_dir.join("libs").join(DLL_NAME);

    // Build the ordered list of candidate source paths.
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    candidates.push(local_dll.clone());
    if let Ok(opencv_dir) = std::env::var("OPENCV_DIR") {
        candidates.push(
            std::path::PathBuf::from(&opencv_dir)
                .join("bin")
                .join(DLL_NAME),
        );
    }
    candidates.push(std::path::PathBuf::from(FALLBACK_DIR).join(DLL_NAME));

    let source = match candidates.iter().find(|p| p.exists()) {
        Some(p) => p.clone(),
        None => {
            let tried: Vec<String> = candidates.iter().map(|p| p.display().to_string()).collect();
            println!(
        "cargo:warning=OpenCV DLL not found in any candidate location; skipping copy. Tried: {}",
        tried.join(", ")
      );
            return;
        }
    };

    // OUT_DIR looks like `target/<profile>/build/<crate-hash>/out`; the profile
    // dir (e.g. `target/debug`) is three ancestors up.
    let target_profile_dir = match std::env::var("OUT_DIR").ok().and_then(|d| {
        std::path::PathBuf::from(d)
            .ancestors()
            .nth(3)
            .map(|p| p.to_path_buf())
    }) {
        Some(p) => p,
        None => {
            println!(
                "cargo:warning=Could not resolve target dir from OUT_DIR; skipping OpenCV DLL copy"
            );
            return;
        }
    };

    let dest = target_profile_dir.join(DLL_NAME);
    match std::fs::copy(&source, &dest) {
        Ok(bytes) => {
            println!(
                "cargo:warning=Copied OpenCV DLL ({} bytes): {} -> {}",
                bytes,
                source.display(),
                dest.display()
            );
        }
        Err(e) => {
            println!(
                "cargo:warning=Failed to copy OpenCV DLL {} -> {}: {}",
                source.display(),
                dest.display(),
                e
            );
        }
    }
}
