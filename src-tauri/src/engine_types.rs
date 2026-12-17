//! Engine catalogue types, atomic JSON writer, path containment, and disk-space helpers.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Deserialize)]
pub struct Catalogue { pub version: u32, pub components: Vec<Component> }
#[derive(Clone, Deserialize)]
pub struct Component {
    pub id: String, pub label: String, pub version: String, pub required: bool,
    pub roots: Vec<String>, pub files: Vec<Expected>, pub artifacts: Vec<Artifact>,
    pub source: Option<String>, pub note: String,
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Expected { pub path: String, pub size: u64, pub sha256: String }
#[derive(Clone, Deserialize)]
pub struct Artifact {
    pub urls: Vec<String>, pub size: u64, pub sha256: String, pub kind: String,
    pub target: Option<String>, pub mappings: Vec<Mapping>,
    #[serde(default)] pub parts: Vec<Part>,
}
#[derive(Clone, Deserialize)]
pub struct Part { pub urls: Vec<String>, pub size: u64, pub sha256: String }
#[derive(Clone, Deserialize)]
pub struct Mapping { pub entry: String, pub target: String }
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualDownloadFile {
    pub label: String,
    pub target_path: String,
    pub size: u64,
    pub sha256: String,
    pub urls: Vec<String>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentStatus {
    pub id: String, pub label: String, pub version: String, pub required: bool,
    pub state: String, pub locations: Vec<String>, pub relative_locations: Vec<String>,
    pub installed_bytes: u64, pub download_bytes: Option<u64>, pub source: Option<String>,
    pub download_sources: Vec<String>, pub downloadable: bool, pub message: String,
    pub manual_files: Vec<ManualDownloadFile>,
    pub download_failed: bool,
    pub mirror_errors: Vec<String>,
}
#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub component_id: String, pub label: String, pub bytes: u64, pub total: u64, pub bytes_per_second: u64,
    pub source_index: usize, pub source_count: usize, pub source_host: String,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub version: u32, pub root: String, pub phase: String, pub ready: bool, pub runtime_ready: bool,
    pub active: bool, pub message: String, pub components: Vec<ComponentStatus>, pub transfers: Vec<Transfer>,
    pub gpu: Option<String>, pub verification: Option<Verification>,
}
#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub completed: usize, pub total: usize, pub stage: Option<String>,
    pub files_examined: usize, pub files_total: usize, pub bytes_read: u64, pub bytes_total: u64,
}
#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub(super) struct Stamp { pub path: String, pub size: u64, pub modified: u128 }
#[derive(Deserialize, Serialize, Default)]
pub(super) struct Checks {
    #[serde(default)] pub catalogue: String,
    pub components: BTreeMap<String, Vec<Stamp>>,
    #[serde(default)] pub signatures: BTreeMap<String, String>,
}
#[derive(Deserialize, Serialize)]
pub(super) struct Move { pub path: String, pub existed: bool }
#[derive(Deserialize, Serialize)]
pub(super) struct Journal { pub component: String, pub committed: bool, pub moves: Vec<Move> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyMode {
    Cached,
    FullHash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserState {
    Closed,
    Open,
}

pub struct Availability {
    pub active: bool,
    pub ready: bool,
    pub runtime_ready: bool,
}

pub(super) fn manual_files_for(component: &Component) -> Vec<ManualDownloadFile> {
    let default_target = component.roots.first().cloned().unwrap_or_default();
    let filename_from_url = |url: &str| -> String {
        url.split('?')
            .next()
            .and_then(|base| base.rsplit('/').next())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| component.label.clone())
    };
    if component.artifacts.is_empty() {
        return component
            .files
            .iter()
            .map(|f| ManualDownloadFile {
                label: Path::new(&f.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| f.path.clone()),
                target_path: f.path.clone(),
                size: f.size,
                sha256: f.sha256.clone(),
                urls: vec![],
            })
            .collect();
    }
    let mut out = Vec::new();
    for artifact in &component.artifacts {
        if !artifact.parts.is_empty() {
            for part in &artifact.parts {
                let label = part
                    .urls
                    .first()
                    .map(|u| filename_from_url(u))
                    .unwrap_or_else(|| component.label.clone());
                out.push(ManualDownloadFile {
                    label,
                    target_path: default_target.clone(),
                    size: part.size,
                    sha256: part.sha256.clone(),
                    urls: part.urls.clone(),
                });
            }
        } else {
            let target_path = artifact.target.clone().unwrap_or_else(|| default_target.clone());
            let label = artifact
                .target
                .as_deref()
                .and_then(|t| Path::new(t).file_name().map(|n| n.to_string_lossy().into_owned()))
                .or_else(|| artifact.urls.first().map(|u| filename_from_url(u)))
                .unwrap_or_else(|| component.label.clone());
            out.push(ManualDownloadFile {
                label,
                target_path,
                size: artifact.size,
                sha256: artifact.sha256.clone(),
                urls: artifact.urls.clone(),
            });
        }
    }
    out
}

pub(super) fn component_signature(component: &Component) -> Result<String, String> {
    let contract = serde_json::to_vec(&(&component.version, &component.roots, &component.files)).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(contract)))
}

pub(super) fn atomic_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let pending = path.with_extension("pending");
    let mut output = std::io::BufWriter::new(File::create(&pending).map_err(|e| e.to_string())?);
    serde_json::to_writer(&mut output, value).map_err(|e| e.to_string())?;
    output.flush().map_err(|e| e.to_string())?;
    output.get_ref().sync_all().map_err(|e| e.to_string())?;
    drop(output);
    fs::rename(pending, path).map_err(|e| e.to_string())
}

pub(super) fn relative(value: &str) -> Result<(), String> {
    if value.is_empty() || value.contains(['\\', ':']) || value.starts_with('/') || value.len() > 500 {
        return Err("Invalid component path".into());
    }
    for segment in value.split('/') {
        let upper = segment.split('.').next().unwrap_or("").to_ascii_uppercase();
        if segment.is_empty() || segment == "." || segment == ".." || segment.ends_with(['.', ' ']) || segment.chars().any(|c| c.is_control())
            || ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"].contains(&upper.as_str()) {
            return Err("Unsafe component path".into());
        }
    }
    Ok(())
}

pub(super) fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; metadata.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { metadata.file_type().is_symlink() }
}

/// Check existing ancestors, including junctions; lexical containment alone is insufficient.
pub fn contained(root: &Path, value: &str) -> Result<PathBuf, String> {
    relative(value)?;
    let mut path = root.to_path_buf();
    for segment in value.split('/') {
        path.push(segment);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if linked(&metadata) => return Err("Component paths cannot pass through links or junctions".into()),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(path)
}

pub(super) fn remove_owned(path: &Path) -> Result<(), String> {
    if !path.exists() { return Ok(()); }
    if fs::symlink_metadata(path).map_err(|e| e.to_string())?.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }.map_err(|e| e.to_string())
}

pub(super) fn space(root: &Path, needed: u64) -> Result<(), String> {
    #[cfg(windows)] {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let path: Vec<u16> = root.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        let mut free = 0;
        // SAFETY: `path` is NUL-terminated UTF-16 and `free` is a valid aligned `u64` out-parameter.
        if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
            return Err("Cannot check available disk space".into());
        }
        if free < needed {
            return Err(format!("Not enough space. This task needs approximately {:.1} GB free, including staging.", needed as f64 / 1e9));
        }
    }
    #[cfg(not(windows))] { let _ = (root, needed); }
    Ok(())
}
