//! App-local component installation; no Python, shell installer or mutable remote manifest.
use crate::download::{cancelled, client, fetch, hash_file, hash_file_progress, TlsPolicy};
use crate::component_reader::JoinedFiles;
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, fs::{self, File}, io::{Read, Write}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, Mutex}, time::UNIX_EPOCH};

#[path = "engine_types.rs"]
mod engine_types;
pub use engine_types::*;

pub struct Engine {
    pub root: PathBuf, pub catalogue: Catalogue, state: Mutex<Snapshot>,
    operation: Mutex<()>, cancel: AtomicBool,
}

impl Engine {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        let bytes = include_bytes!("../engine-catalogue.json.gz");
        let catalogue: Catalogue = serde_json::from_reader(flate2::read::GzDecoder::new(&bytes[..])).map_err(|e| format!("Invalid built-in component catalogue: {e}"))?;
        Self::with_catalogue(root, catalogue)
    }
    fn with_catalogue(root: PathBuf, catalogue: Catalogue) -> Result<Self, String> {
        if catalogue.version != 1 { return Err("Unsupported component catalogue".into()); }
        let mut ids = HashSet::new(); let mut all_files = HashSet::new(); let mut roots: Vec<String> = vec![];
        for c in &catalogue.components {
            if !ids.insert(&c.id) || c.id.is_empty() || !c.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || c.files.is_empty() { return Err("Invalid component identifier or inventory".into()); }
            if c.roots.is_empty() { return Err("Component has no installation location".into()); }
            for root in &c.roots {
                relative(root)?;
                if !root.starts_with("runtime/") && !root.starts_with("models/") && root != "vendor" { return Err("Component cannot replace app or user data".into()); }
                let normalized = root.to_ascii_lowercase();
                if roots.iter().any(|r| *r == normalized || r.starts_with(&format!("{normalized}/")) || normalized.starts_with(&format!("{r}/"))) { return Err("Component installation roots overlap".into()); }
                roots.push(normalized);
            }
            for f in &c.files {
                relative(&f.path)?;
                if f.sha256.len() != 64 || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) || !all_files.insert(f.path.to_ascii_lowercase())
                    || !c.roots.iter().any(|r| f.path == *r || f.path.starts_with(&format!("{r}/"))) { return Err("Invalid or overlapping component inventory".into()); }
            }
            for a in &c.artifacts {
                if a.size == 0 || a.sha256.len() != 64 || !a.sha256.bytes().all(|b| b.is_ascii_hexdigit()) || !["file", "zip"].contains(&a.kind.as_str()) { return Err("Invalid download artifact".into()); }
                if a.parts.len() > 64 || !a.parts.is_empty() && (a.kind != "zip" || a.parts.iter().try_fold(0u64, |n,p| n.checked_add(p.size)) != Some(a.size) || !a.urls.is_empty()) { return Err("Invalid release parts".into()); }
                for part in &a.parts { if part.size == 0 || part.sha256.len() != 64 || !part.sha256.bytes().all(|b| b.is_ascii_hexdigit()) || part.urls.is_empty() { return Err("Invalid release part".into()); } }
                for url in a.urls.iter().chain(a.parts.iter().flat_map(|p|p.urls.iter())) { let parsed = reqwest::Url::parse(url).map_err(|e| e.to_string())?; if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() { return Err("Component sources must be HTTPS without credentials".into()); } }
                let mut entries = HashSet::new(); let mut targets = HashSet::new();
                for m in &a.mappings { relative(&m.entry)?; if !entries.insert(m.entry.to_ascii_lowercase()) { return Err("Duplicate archive mapping".into()); } }
                for target in a.target.iter().chain(a.mappings.iter().map(|m| &m.target)) { if !targets.insert(target.to_ascii_lowercase()) || !c.files.iter().any(|f| f.path == *target) { return Err("Download target is outside its component or duplicated".into()); } }
            }
        }
        for p in ["data/engine", "temp/components"] { fs::create_dir_all(contained(&root, p)?).map_err(|e| e.to_string())?; }
        let components = catalogue.components.iter().map(|c| ComponentStatus {
            id: c.id.clone(), label: c.label.clone(), version: c.version.clone(), required: c.required && (Self::smart_fit(&root) || !["wholebody","hands"].contains(&c.id.as_str())), state: "unchecked".into(),
            locations: c.roots.iter().map(|p| root.join(p).to_string_lossy().into_owned()).collect(), relative_locations: c.roots.clone(),
            installed_bytes: c.files.iter().map(|f| f.size).sum(), download_bytes: (!c.artifacts.is_empty()).then(|| c.artifacts.iter().map(|a| a.size).sum()),
            source: c.source.clone(), download_sources: c.artifacts.iter().flat_map(|a|a.urls.iter().chain(a.parts.iter().flat_map(|p|p.urls.iter())).cloned()).collect(), downloadable: !c.artifacts.is_empty() && c.artifacts.iter().all(|a| !a.urls.is_empty() || !a.parts.is_empty()), message: c.note.clone(),
            manual_files: manual_files_for(c), download_failed: false, mirror_errors: vec![],
        }).collect();
        let engine = Self { state: Mutex::new(Snapshot { version: 1, root: root.to_string_lossy().into_owned(), phase: "checking".into(), ready: false, runtime_ready: false, active: false, message: "Checking private components".into(), components, transfers: vec![], gpu: None, verification: None }), root, catalogue, operation: Mutex::new(()), cancel: AtomicBool::new(false) };
        engine.recover()?;
        Ok(engine)
    }
    fn smart_fit(root:&Path)->bool {
        fs::read(root.join("data/settings.json")).ok().and_then(|b|serde_json::from_slice::<serde_json::Value>(&b).ok()).is_none_or(|s|s["extractionMethod"]!="pure")
    }
    pub fn configure(&self,emit:&dyn Fn(Snapshot)) {
        let smart=Self::smart_fit(&self.root);
        self.update(emit,|s|{
            for c in &mut s.components {c.required=self.catalogue.components.iter().find(|v|v.id==c.id).is_some_and(|v|v.required)&&(smart||!["wholebody","hands"].contains(&c.id.as_str()));}
            s.ready=s.runtime_ready&&s.gpu.is_some()&&s.components.iter().all(|c|!c.required||c.state=="installed");
            if !s.active {s.phase=if s.ready{"ready"}else{"attention"}.into();s.message=if s.ready{"Engine ready · local processing"}else{"Check components required by the selected extraction method"}.into();}
        });
    }
    pub fn snapshot(&self) -> Snapshot { self.state.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    fn update(&self, emit: &dyn Fn(Snapshot), change: impl FnOnce(&mut Snapshot)) {
        let snapshot = { let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner()); change(&mut state); state.clone() }; emit(snapshot);
    }
    pub fn pause(&self) { self.cancel.store(true, Ordering::Relaxed); }
    pub fn health(&self, gpu: Result<String, String>, emit: &dyn Fn(Snapshot)) {
        self.update(emit, |s| { match gpu { Ok(gpu) => { s.gpu = Some(gpu); s.ready = s.components.iter().all(|c| !c.required || c.state == "installed"); s.phase = if s.ready { "ready" } else { "attention" }.into(); s.message = if s.ready { "Engine ready · local processing" } else { "Install missing extraction components" }.into(); }, Err(e) => { s.gpu = None; s.ready = false; s.phase = "attention".into(); s.message = e; } } });
    }
    pub fn availability(&self) -> Availability {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Availability {
            active: state.active,
            ready: state.ready,
            runtime_ready: state.runtime_ready,
        }
    }
    fn component(&self, id: &str) -> Result<&Component, String> { self.catalogue.components.iter().find(|c| c.id == id).ok_or("Unknown component".into()) }
    fn path(&self, file: &Expected) -> Result<PathBuf, String> {
        let target = contained(&self.root, &file.path)?;
        #[cfg(debug_assertions)] {
            if !target.exists() {
                let alternative = match file.path.as_str() {
                    "models/detection/rtmo_body7.onnx" => Some(".tools/rtmo/instance-aware.onnx"),
                    "models/refinement/rtmw-l.onnx" => Some(".tools/refinement/rtmw-l.onnx"),
                    "models/refinement/rtmpose-hand.onnx" => Some(".tools/refinement/rtmpose-hand.onnx"), _ => None,
                };
                if let Some(relative) = alternative { return contained(&self.root, relative); }
            }
        }
        Ok(target)
    }
    fn stamps(&self, component: &Component, progress: &mut dyn FnMut(usize)) -> Result<Vec<Stamp>, String> {
        component.files.iter().enumerate().map(|(index, f)| {
            cancelled(&self.cancel)?;
            let path = self.path(f)?; let m = fs::metadata(&path).map_err(|_| format!("Missing {}", f.path))?;
            if !m.is_file() || m.len() != f.size { return Err(format!("Wrong size: {}", f.path)); }
            let stamp = Stamp { path: path.strip_prefix(&self.root).map_err(|e| e.to_string())?.to_string_lossy().into_owned(), size: m.len(), modified: m.modified().map_err(|e| e.to_string())?.duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos() };
            progress(index + 1);
            Ok(stamp)
        }).collect()
    }
    pub fn verify(&self, mode: VerifyMode, emit: &dyn Fn(Snapshot)) -> Result<Snapshot, String> {
        self.verify_selected(mode, None, emit)
    }
    pub fn verify_browser(&self) -> Result<bool, String> {
        Ok(self.verify_selected(VerifyMode::Cached, Some("browser"), &|_| {})?.components.iter().any(|c| c.id == "browser" && c.state == "installed"))
    }
    fn verify_selected(&self, mode: VerifyMode, only: Option<&str>, emit: &dyn Fn(Snapshot)) -> Result<Snapshot, String> {
        let _lock = self.operation.try_lock().map_err(|_| "A component task is already running")?;
        self.cancel.store(false, Ordering::Relaxed);
        let result = self.verify_inner(mode, only, emit);
        if let Err(e) = &result { self.finish_error(e, emit); }
        result
    }
    fn verify_inner(&self, mode: VerifyMode, only: Option<&str>, emit: &dyn Fn(Snapshot)) -> Result<Snapshot, String> {
        let total = self.catalogue.components.iter().filter(|c| only.is_none_or(|id| c.id == id)).count();
        self.update(emit, |s| { s.active = true; s.phase = "verifying".into(); s.ready = false; s.transfers.clear(); s.verification = Some(Verification { total, ..Default::default() }); s.message = "Verifying private components".into(); });
        let receipt = contained(&self.root, "data/engine/verification.json")?;
        let mut checks: Checks = fs::read(&receipt).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
        use sha2::{Digest, Sha256};
        let signature = format!("{:x}", Sha256::digest(include_bytes!("../engine-catalogue.json.gz")));
        // Migrate an old receipt only when its entire pinned catalogue still matches.
        // New receipts are keyed by each component's file contract, so adding a facial
        // module or changing a source URL cannot invalidate unrelated large runtimes.
        let mut dirty = checks.catalogue != signature;
        let old_component_count = checks.components.len();
        let old_signature_count = checks.signatures.len();
        if !dirty {
            for component in &self.catalogue.components {
                if checks.components.contains_key(&component.id) && !checks.signatures.contains_key(&component.id) {
                    checks.signatures.insert(component.id.clone(), component_signature(component)?);
                    dirty = true;
                }
            }
        } else { checks.components.retain(|id, _| checks.signatures.contains_key(id)); }
        checks.catalogue = signature;
        checks.components.retain(|id, _| self.catalogue.components.iter().any(|c| c.id == *id));
        checks.signatures.retain(|id, _| checks.components.contains_key(id));
        dirty |= checks.components.len() != old_component_count
            || checks.signatures.len() != old_signature_count;
        let mut buffer = vec![0; 1024 * 1024];
        for component in self.catalogue.components.iter().filter(|c| only.is_none_or(|id| c.id == id)) {
            if let Err(e) = cancelled(&self.cancel) { self.finish_error(&e, emit); return Err(e); }
            self.update(emit, |s| {
                s.message = format!("Checking {}", component.label);
                if let Some(entry) = s.components.iter_mut().find(|c| c.id == component.id) {
                    entry.state = "checking".into();
                }
                if let Some(v) = &mut s.verification { v.stage = Some("inventory".into()); v.files_examined = 0; v.files_total = component.files.len(); v.bytes_read = 0; v.bytes_total = component.files.iter().map(|f| f.size).sum(); }
            });
            let mut last_update = std::time::Instant::now();
            let stamps = self.stamps(component, &mut |count| {
                if last_update.elapsed() >= std::time::Duration::from_millis(180) {
                    self.update(emit, |s| { if let Some(v) = &mut s.verification { v.files_examined = count; } }); last_update = std::time::Instant::now();
                }
            });
            cancelled(&self.cancel)?;
            let contract = component_signature(component)?;
            let result = match &stamps {
                Ok(stamps) if mode == VerifyMode::Cached && checks.signatures.get(&component.id) == Some(&contract) && checks.components.get(&component.id) == Some(stamps) => Ok(()),
                Ok(_) => {
                    self.update(emit, |s| { if let Some(v) = &mut s.verification { v.stage = Some("hashing".into()); v.files_examined = component.files.len(); } });
                    let mut read = 0;
                    component.files.iter().try_for_each(|f| {
                        let digest = hash_file_progress(&self.path(f)?, &self.cancel, &mut buffer, &mut |count| {
                            if last_update.elapsed() >= std::time::Duration::from_millis(180) {
                                self.update(emit, |s| { if let Some(v) = &mut s.verification { v.bytes_read = read + count; } }); last_update = std::time::Instant::now();
                            }
                        })?;
                        read += f.size;
                        if digest == f.sha256 { Ok(()) } else { Err(format!("Checksum mismatch: {}", f.path)) }
                    })
                },
                Err(e) => Err(e.clone()),
            };
            cancelled(&self.cancel)?;
            if let (true, Ok(stamps)) = (result.is_ok(), stamps) {
                if checks.components.get(&component.id) != Some(&stamps)
                    || checks.signatures.get(&component.id) != Some(&contract)
                {
                    checks.components.insert(component.id.clone(), stamps);
                    checks.signatures.insert(component.id.clone(), contract);
                    dirty = true;
                }
            } else {
                dirty |= checks.components.remove(&component.id).is_some();
                dirty |= checks.signatures.remove(&component.id).is_some();
            }
            // Keep completed, verified work across an interrupted launch.
            if dirty {
                atomic_json(&receipt, &checks)?;
                dirty = false;
            }
            self.update(emit, |s| {
                if let Some(c) = s.components.iter_mut().find(|c| c.id == component.id) {
                    c.state = if result.is_ok() { "installed" } else if result.as_ref().err().is_some_and(|e| e.starts_with("Missing")) { "missing" } else { "attention" }.into();
                    c.message = result.err().unwrap_or_else(|| component.note.clone());
                    if c.state == "installed" {
                        c.download_failed = false;
                        c.mirror_errors.clear();
                    }
                    if c.state == "installed" && component.files.len() == 1 {
                        if let Ok(path) = self.path(&component.files[0]) { c.locations = vec![path.to_string_lossy().into_owned()]; }
                    }
                }
                if let Some(progress) = &mut s.verification { progress.completed += 1; progress.stage = None; }
            });
        }
        if dirty {
            atomic_json(&receipt, &checks)?;
        }
        self.update(emit, |s| { s.active = false; s.runtime_ready = s.components.iter().find(|c| c.id == "python").is_some_and(|c| c.state == "installed");
            let complete = s.components.iter().all(|c| !c.required || c.state == "installed"); s.phase = if complete { "booting" } else { "attention" }.into();
            s.message = if complete { "Starting the isolated worker health check" } else { "Install or import missing components" }.into(); });
        Ok(self.snapshot())
    }
    fn finish_error(&self, message: &str, emit: &dyn Fn(Snapshot)) {
        self.update(emit, |s| { s.active = false; s.ready = false; s.phase = "attention".into(); s.message = message.into(); });
    }
    pub fn install(&self, id: &str, source: Option<&Path>, browser: BrowserState, emit: &(dyn Fn(Snapshot) + Sync)) -> Result<Snapshot, String> {
        let _lock = self.operation.try_lock().map_err(|_| "A component task is already running")?;
        let component = self.component(id)?;
        if id == "browser" && browser == BrowserState::Open { return Err("Close PoseSnap before replacing its browser. Relaunch with --engine-setup to import or repair it in the native setup window.".into()); }
        self.cancel.store(false, Ordering::Relaxed);
        self.update(emit, |s| {
            s.active = true; s.ready = false; s.phase = "downloading".into();
            s.message = format!("Preparing {}", component.label); s.transfers.clear(); s.verification = None;
            if let Some(entry) = s.components.iter_mut().find(|c| c.id == component.id) {
                entry.download_failed = false;
                entry.mirror_errors.clear();
            }
        });
        let result = self.install_inner(component, source, emit).and_then(|_| self.verify_inner(VerifyMode::Cached, Some(&component.id), emit));
        if let Err(e) = &result {
            if !self.root.join("data/engine/install-journal.json").exists() { let _ = remove_owned(&contained(&self.root, &format!("temp/components/{}/incoming", component.id))?); }
            self.finish_error(e, emit);
        }
        result
    }
    fn install_inner(&self, component: &Component, source: Option<&Path>, emit: &(dyn Fn(Snapshot) + Sync)) -> Result<(), String> {
        let base = contained(&self.root, &format!("temp/components/{}", component.id))?;
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        let stage = base.join("incoming");
        remove_owned(&stage)?; fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        let expanded: u64 = component.files.iter().map(|f| f.size).sum();
        let downloads: u64 = if source.is_none() { component.artifacts.iter().map(|a| a.size).sum() } else { 0 };
        space(&self.root, expanded.saturating_add(downloads).saturating_add(64 * 1024 * 1024))?;
        if let Some(source) = source {
            self.update(emit, |s| { s.phase = "verifying".into(); s.message = "Importing and checking local component files".into(); });
            if source.is_dir() {
                for f in &component.files {
                    let full = contained(source, &f.path)?;
                    let candidate = if full.is_file() { full } else {
                        let suffix = component.roots.iter().find_map(|r| f.path.strip_prefix(&format!("{r}/"))).unwrap_or(&f.path);
                        let relative = contained(source, suffix)?;
                        if relative.is_file() { relative } else { source.join(Path::new(&f.path).file_name().ok_or("Invalid component filename")?) }
                    };
                    self.copy(&candidate, &contained(&stage, &f.path)?, f.size)?;
                }
            } else if component.files.len() == 1 && fs::metadata(source).map(|m| m.len() == component.files[0].size).unwrap_or(false)
                && hash_file(source, &self.cancel)? == component.files[0].sha256 {
                self.copy(source, &contained(&stage, &component.files[0].path)?, component.files[0].size)?;
            } else {
                let matched = component.artifacts.iter().find(|a| a.kind == "zip" && fs::metadata(source).map(|m| m.len() == a.size).unwrap_or(false));
                if let Some(a) = matched { if hash_file(source, &self.cancel)? != a.sha256 { return Err("Imported archive checksum does not match".into()); } self.extract(source, &stage, component, a)?; }
                else { return Err("Import a component folder, complete PoseSnap folder, or its exact verified archive. This file does not match the catalogue.".into()); }
            }
        } else {
            if component.artifacts.is_empty() { return Err(component.note.clone()); }
            let client = client(TlsPolicy::HttpsOnly)?;
            // At most two streamed artifact transfers, independent of file size.
            for pair in component.artifacts.chunks(2) {
                let results: Vec<Result<Vec<PathBuf>, String>> = std::thread::scope(|scope| {
                    let handles: Vec<_> = pair.iter().map(|a| { let client = &client; let base = &base;
                        scope.spawn(move || {
                            let single = Part { urls:a.urls.clone(), size:a.size, sha256:a.sha256.clone() };
                            let parts = if a.parts.is_empty() { std::slice::from_ref(&single) } else { &a.parts };
                            let mut files = Vec::new(); let mut completed = 0;
                            for part in parts {
                            let file = contained(base, &format!("{}.partial", part.sha256))?;
                            fetch(client, &part.urls, &file, part.size, &part.sha256, &self.cancel, &|p| self.update(emit, |s| {
                                let label = a.target.clone().unwrap_or_else(|| component.label.clone());
                                if p.source_index > 1 {
                                    s.message = format!("Downloading {} · Mirror {}/{} ({})", component.label, p.source_index, p.source_count, p.source_host);
                                } else {
                                    s.message = format!("Downloading {} ({})", component.label, p.source_host);
                                }
                                if let Some(t) = s.transfers.iter_mut().find(|t| t.label == label) {
                                    t.bytes = completed + p.bytes;
                                    t.bytes_per_second = p.bytes_per_second;
                                    t.source_index = p.source_index;
                                    t.source_count = p.source_count;
                                    t.source_host = p.source_host;
                                } else {
                                    s.transfers.push(Transfer {
                                        component_id: component.id.clone(),
                                        label,
                                        bytes: completed + p.bytes,
                                        total: a.size,
                                        bytes_per_second: p.bytes_per_second,
                                        source_index: p.source_index,
                                        source_count: p.source_count,
                                        source_host: p.source_host,
                                    });
                                }
                            })).map_err(|err| {
                                if !err.paused {
                                    self.update(emit, |s| {
                                        if let Some(entry) = s.components.iter_mut().find(|c| c.id == component.id) {
                                            entry.download_failed = true;
                                            entry.mirror_errors = err.attempts.clone();
                                            entry.message = err.message.clone();
                                        }
                                    });
                                }
                                err.message
                            })?; completed += part.size; files.push(file);
                            }
                            if !a.parts.is_empty() {
                                let mut reader = JoinedFiles::open(&files).map_err(|e|e.to_string())?; let mut hash=Sha256::new(); let mut buffer=vec![0;1024*1024];
                                loop { cancelled(&self.cancel)?; let n=reader.read(&mut buffer).map_err(|e|e.to_string())?; if n==0 {break;} hash.update(&buffer[..n]); }
                                if format!("{:x}",hash.finalize()) != a.sha256 {return Err("Release parts do not match the pinned complete artifact".into());}
                            }
                            Ok(files) })
                    }).collect();
                    handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("Download task stopped".into()))).collect()
                });
                for (a, result) in pair.iter().zip(results) {
                    let files = result?;
                    self.update(emit, |s| { s.phase = "verifying".into(); s.message = format!("Validating {}", component.label); });
                    if a.kind == "zip" { self.extract_reader(JoinedFiles::open(&files).map_err(|e|e.to_string())?, &stage, component, a)?; }
                    else if files.len()==1 { self.copy(&files[0], &contained(&stage, a.target.as_deref().ok_or("Missing download target")?)?, a.size)?; }
                    else { return Err("Multipart raw files are not supported; use a verified archive".into()); }
                }
            }
        }
        for f in &component.files {
            let file = contained(&stage, &f.path)?;
            if fs::metadata(&file).map(|m| m.len()).ok() != Some(f.size) || hash_file(&file, &self.cancel)? != f.sha256 { return Err(format!("Rejected imported component: {} does not match", f.path)); }
        }
        cancelled(&self.cancel)?;
        self.promote(component, &base, &stage)?;
        remove_owned(&base)?;
        Ok(())
    }
    fn copy(&self, source: &Path, target: &Path, size: u64) -> Result<(), String> {
        if linked(&fs::symlink_metadata(source).map_err(|e| format!("Missing import file {}: {e}", source.display()))?) { return Err("Do not import linked files".into()); }
        let parent = target.parent().ok_or("Invalid import destination")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let mut input = File::open(source).map_err(|e| e.to_string())?; let mut output = File::create(target).map_err(|e| e.to_string())?;
        let mut buffer = vec![0; 256 * 1024]; let mut total = 0;
        loop { cancelled(&self.cancel)?; let n = input.read(&mut buffer).map_err(|e| e.to_string())?; if n == 0 { break; } total += n as u64;
            if total > size { return Err("Import exceeded its expected size".into()); } output.write_all(&buffer[..n]).map_err(|e| e.to_string())?; }
        if total != size { return Err("Imported file is incomplete".into()); } output.sync_all().map_err(|e| e.to_string())
    }
    fn extract(&self, source: &Path, stage: &Path, component: &Component, artifact: &Artifact) -> Result<(), String> {
        self.extract_reader(File::open(source).map_err(|e| e.to_string())?,stage,component,artifact)
    }
    fn extract_reader<R: Read + std::io::Seek>(&self, reader:R, stage: &Path, component: &Component, artifact: &Artifact) -> Result<(), String> {
        let mut archive = zip::ZipArchive::new(reader).map_err(|e| e.to_string())?;
        if archive.len() > 50000 { return Err("Archive has too many entries".into()); }
        let expected_files: HashMap<_, _> = component.files.iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let mapped_files: HashMap<_, _> = artifact.mappings.iter()
            .filter_map(|mapping| {
                expected_files.get(mapping.target.as_str())
                    .map(|file| (mapping.entry.as_str(), *file))
            })
            .collect();
        let files = if artifact.mappings.is_empty() { &expected_files } else { &mapped_files };
        let mut buffer = vec![0; 256 * 1024];
        let mut names = HashSet::new();
        let mut found = HashSet::new();
        for index in 0..archive.len() {
            cancelled(&self.cancel)?;
            let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
            let name = entry.name().trim_end_matches('/'); relative(name)?;
            if !names.insert(name.to_ascii_lowercase()) || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) { return Err("Archive contains duplicate names or links".into()); }
            if entry.is_dir() { continue; }
            let Some(expected) = files.get(name) else { continue; };
            if entry.size() != expected.size || !found.insert(&expected.path) { return Err("Archive entry size or mapping is invalid".into()); }
            let target = contained(stage, &expected.path)?;
            let parent = target.parent().ok_or("Invalid archive destination")?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let mut output = File::create(target).map_err(|e| e.to_string())?;
            let mut total = 0;
            loop { cancelled(&self.cancel)?; let n = entry.read(&mut buffer).map_err(|e| e.to_string())?; if n == 0 { break; } total += n as u64;
                if total > expected.size { return Err("Archive expanded beyond its declared size".into()); } output.write_all(&buffer[..n]).map_err(|e| e.to_string())?; }
            if total != expected.size { return Err("Truncated archive entry".into()); } output.sync_all().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn promote(&self, component: &Component, base: &Path, stage: &Path) -> Result<(), String> {
        let journal_path = contained(&self.root, "data/engine/install-journal.json")?;
        let backup = base.join("rollback"); fs::create_dir_all(&backup).map_err(|e| e.to_string())?;
        let mut journal = Journal { component: component.id.clone(), committed: false, moves: vec![] };
        let result = (|| {
            for path in &component.roots {
                let target = contained(&self.root, path)?; let incoming = contained(stage, path)?; let old = contained(&backup, path)?;
                if !incoming.exists() { return Err("Component stage is incomplete".into()); }
                journal.moves.push(Move { path: path.clone(), existed: target.exists() }); atomic_json(&journal_path, &journal)?;
                let target_parent = target.parent().ok_or("Invalid target directory")?;
                let old_parent = old.parent().ok_or("Invalid backup directory")?;
                fs::create_dir_all(target_parent).map_err(|e| e.to_string())?;
                fs::create_dir_all(old_parent).map_err(|e| e.to_string())?;
                if target.exists() { fs::rename(&target, &old).map_err(|e| e.to_string())?; }
                fs::rename(incoming, target).map_err(|e| e.to_string())?;
            }
            journal.committed = true; atomic_json(&journal_path, &journal)?;
            remove_owned(&backup)?; fs::remove_file(&journal_path).map_err(|e| e.to_string())?; Ok(())
        })();
        if result.is_err() { self.recover()?; }
        result
    }
    fn recover(&self) -> Result<(), String> {
        let path = contained(&self.root, "data/engine/install-journal.json")?;
        if !path.is_file() { return Ok(()); }
        let journal: Journal = serde_json::from_reader(File::open(&path).map_err(|e| e.to_string())?).map_err(|_| "Cannot read the install recovery journal. Keep the folder and contact support.")?;
        let component = self.component(&journal.component)?;
        let base = contained(&self.root, &format!("temp/components/{}", component.id))?;
        for movement in journal.moves.iter().rev() {
            if !component.roots.contains(&movement.path) { return Err("Invalid install recovery path".into()); }
            let target = contained(&self.root, &movement.path)?;
            let backup = contained(&base.join("rollback"), &movement.path)?;
            let incoming = contained(&base.join("incoming"), &movement.path)?;
            if !journal.committed {
                if backup.exists() { remove_owned(&target)?; fs::rename(backup, target).map_err(|e| e.to_string())?; }
                else if !movement.existed && !incoming.exists() { remove_owned(&target)?; }
            }
        }
        remove_owned(&base)?; fs::remove_file(path).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
