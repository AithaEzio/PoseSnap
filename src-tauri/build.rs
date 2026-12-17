use std::path::{Path, PathBuf};

fn find_rc_exe() -> PathBuf {
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let candidate = dir.join("x64").join("rc.exe");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("rc.exe")
}

fn patch_windows_resources() -> Result<(), String> {
    // Retain Tauri's manifest and icon; replace its default product-name-only description.
    let out_dir = std::env::var_os("OUT_DIR").ok_or("Missing OUT_DIR during build")?;
    let resource = PathBuf::from(out_dir).join("resource.rc");
    let source = std::fs::read_to_string(&resource)
        .map_err(|e| format!("Generated Windows resources unavailable: {e}"))?;
    let description = "PoseSnap — Convert photos into Genesis 8 and 9 poses locally for DAZ Studio.";
    let revised = source
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("VALUE \"FileDescription\",") {
                format!("VALUE \"FileDescription\", \"{description}\"")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&resource, revised)
        .map_err(|e| format!("Could not write PoseSnap Windows metadata: {e}"))?;
    // Tauri already emitted the linker directive. Recompile that same resource once
    // without emitting a second directive, which would duplicate VERSIONINFO.
    let rc_exe = find_rc_exe();
    let status = std::process::Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(resource.with_extension("lib"))
        .arg(&resource)
        .status()
        .map_err(|e| format!("Windows SDK resource compiler ({}) failed to launch: {e}", rc_exe.display()))?;
    if !status.success() {
        return Err("PoseSnap Windows resource compilation failed".into());
    }
    Ok(())
}

fn main() {
    tauri_build::build();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if let Err(error) = patch_windows_resources() {
            eprintln!("cargo:warning={error}");
            std::process::exit(1);
        }
    }
}
