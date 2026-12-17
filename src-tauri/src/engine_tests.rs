use super::*;
use sha2::{Digest, Sha256};

#[test] fn bundled_catalogue_initializes_without_engines_or_overlapping_roots() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::new(root.path().into()).expect("Bundled startup catalogue is invalid");
    let camera = engine.component("camera").unwrap();
    assert!(engine.component("guidance-moge3-model").is_err());
    assert!(engine.component("guidance-moge3-runtime").is_err());
    assert_eq!(camera.roots, vec!["models/camera/model.pt"]);
    assert!(!root.path().join("models").exists());
    assert!(!engine.snapshot().runtime_ready);
}
#[test] fn repairing_sibling_model_files_preserves_the_other_component() {
    let root = tempfile::tempdir().unwrap();
    let contents = b"valid";
    let components = [("camera", "models/camera/model.pt"), ("trial", "models/camera/moge3-vitl.pt")].into_iter().map(|(id, path)| {
        fs::create_dir_all(root.path().join("models/camera")).unwrap();
        fs::write(root.path().join(path), contents).unwrap();
        Component { id: id.into(), label: id.into(), version: "1".into(), required: false,
            roots: vec![path.into()], files: vec![Expected { path: path.into(), size: 5, sha256: format!("{:x}", Sha256::digest(contents)) }],
            artifacts: vec![], source: None, note: String::new() }
    }).collect();
    let engine = Engine::with_catalogue(root.path().into(), Catalogue { version: 1, components }).unwrap();
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("model"), contents).unwrap();
    for id in ["camera", "trial"] {
        let result = engine.install(id, Some(&source.path().join("model")), BrowserState::Closed, &|_| {}).unwrap();
        assert_eq!(result.components.iter().find(|component| component.id == id).unwrap().state, "installed");
        assert_eq!(fs::read(root.path().join("models/camera/model.pt")).unwrap(), contents);
        assert_eq!(fs::read(root.path().join("models/camera/moge3-vitl.pt")).unwrap(), contents);
    }
}
#[test] fn extraction_choice_changes_requirements_without_faking_gpu_health() {
    let root=tempfile::tempdir().unwrap();let mut catalogue=fixture(root.path());
    catalogue.components[0].id="wholebody".into();
    let e=Engine::with_catalogue(root.path().into(),catalogue).unwrap();
    fs::write(root.path().join("data/settings.json"),b"{\"extractionMethod\":\"pure\"}").unwrap();
    e.configure(&|_|{});assert!(!e.snapshot().components[0].required);assert!(!e.snapshot().ready);
    e.update(&|_|{},|s|{s.runtime_ready=true;s.gpu=Some("Test GPU".into());s.components[0].state="missing".into();});
    e.configure(&|_|{});assert!(e.snapshot().ready);
    for choice in ["smart","auto"] {
        fs::write(root.path().join("data/settings.json"),format!("{{\"extractionMethod\":\"{choice}\"}}")).unwrap();
        e.configure(&|_|{});assert!(e.snapshot().components[0].required);assert!(!e.snapshot().ready);
    }
    e.health(Err("GPU test failed".into()),&|_|{});
    fs::write(root.path().join("data/settings.json"),b"{\"extractionMethod\":\"pure\"}").unwrap();
    e.configure(&|_|{});assert!(!e.snapshot().ready);
}
fn fixture(root: &Path) -> Catalogue {
    let contents = b"valid"; fs::create_dir_all(root.join("models/test")).unwrap(); fs::write(root.join("models/test/file"), contents).unwrap();
    Catalogue { version: 1, components: vec![Component { id: "test".into(), label: "Test".into(), version: "1".into(), required: true, roots: vec!["models/test".into()], files: vec![Expected { path: "models/test/file".into(), size: 5, sha256: format!("{:x}", Sha256::digest(contents)) }], artifacts: vec![], source: None, note: String::new() }] }
}
fn second_component(root: &Path) -> Component {
    fs::create_dir_all(root.join("models/second")).unwrap();fs::write(root.join("models/second/file"),b"second").unwrap();
    Component {id:"second".into(),label:"Second".into(),version:"1".into(),required:false,roots:vec!["models/second".into()],
        files:vec![Expected{path:"models/second/file".into(),size:6,sha256:format!("{:x}",Sha256::digest(b"second"))}],artifacts:vec![],source:None,note:String::new()}
}
#[derive(Clone, Copy)]
enum DigestFixture { Valid, Corrupt }
fn multipart_fixture(root:&Path,digest:DigestFixture)->Catalogue {
    use std::io::Cursor;
    let mut catalogue=fixture(root);let mut writer=zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer.start_file("models/test/file",zip::write::SimpleFileOptions::default()).unwrap();writer.write_all(b"fresh").unwrap();
    let bytes=writer.finish().unwrap().into_inner();let mut parts=Vec::new();let cache=root.join("temp/components/test");fs::create_dir_all(&cache).unwrap();
    for chunk in bytes.chunks(29){let sha=format!("{:x}",Sha256::digest(chunk));fs::write(cache.join(format!("{sha}.partial")),chunk).unwrap();parts.push(Part{urls:vec!["https://example.invalid/unused-cached-part".into()],size:chunk.len() as u64,sha256:sha});}
    catalogue.components[0].files[0].sha256=format!("{:x}",Sha256::digest(b"fresh"));
    catalogue.components[0].artifacts=vec![Artifact{urls:vec![],size:bytes.len() as u64,sha256:if matches!(digest,DigestFixture::Corrupt){"0".repeat(64)}else{format!("{:x}",Sha256::digest(&bytes))},kind:"zip".into(),target:None,mappings:vec![],parts}];
    catalogue
}
#[test] fn multipart_release_installs_from_checked_resume_cache_without_a_joined_copy() {
    let root=tempfile::tempdir().unwrap();let catalogue=multipart_fixture(root.path(),DigestFixture::Valid);let engine=Engine::with_catalogue(root.path().into(),catalogue).unwrap();
    assert!(engine.snapshot().components[0].downloadable);
    assert_eq!(engine.install("test",None,BrowserState::Closed,&|_|{}).unwrap().components[0].state,"installed");
    assert_eq!(fs::read(root.path().join("models/test/file")).unwrap(),b"fresh");
    assert!(!root.path().join("temp/components/test").exists());
}
#[test] fn bad_complete_digest_keeps_old_component_and_resumable_parts() {
    let root=tempfile::tempdir().unwrap();let catalogue=multipart_fixture(root.path(),DigestFixture::Corrupt);let engine=Engine::with_catalogue(root.path().into(),catalogue).unwrap();
    assert!(engine.install("test",None,BrowserState::Closed,&|_|{}).err().unwrap().contains("pinned complete artifact"));
    assert_eq!(fs::read(root.path().join("models/test/file")).unwrap(),b"valid");
    assert!(root.path().join("temp/components/test").exists());
}
#[test] fn multipart_base_and_runtime_helper_are_verified_before_promotion() {
    let root=tempfile::tempdir().unwrap();let mut catalogue=multipart_fixture(root.path(),DigestFixture::Valid);
    let helper=b"runtime helper";let sha=format!("{:x}",Sha256::digest(helper));let target="models/test/tests/helper.py";
    fs::write(root.path().join(format!("temp/components/test/{sha}.partial")),helper).unwrap();
    catalogue.components[0].files.push(Expected{path:target.into(),size:helper.len() as u64,sha256:sha.clone()});
    catalogue.components[0].artifacts.push(Artifact{urls:vec!["https://example.invalid/cached-helper".into()],size:helper.len() as u64,sha256:sha,kind:"file".into(),target:Some(target.into()),mappings:vec![],parts:vec![]});
    let engine=Engine::with_catalogue(root.path().into(),catalogue).unwrap();
    assert_eq!(engine.install("test",None,BrowserState::Closed,&|_|{}).unwrap().components[0].state,"installed");
    assert_eq!(fs::read(root.path().join("models/test/file")).unwrap(),b"fresh");
    assert_eq!(fs::read(root.path().join(target)).unwrap(),helper);
}
#[test] fn malformed_part_inventory_is_rejected_before_installation() {
    let root=tempfile::tempdir().unwrap();let mut catalogue=multipart_fixture(root.path(),DigestFixture::Valid);
    catalogue.components[0].artifacts[0].parts[0].size+=1;
    assert!(Engine::with_catalogue(root.path().into(),catalogue).is_err());
    let mut catalogue=multipart_fixture(root.path(),DigestFixture::Valid);catalogue.components[0].artifacts[0].parts[0].urls=vec!["https://user:secret@example.invalid/part".into()];
    assert!(Engine::with_catalogue(root.path().into(),catalogue).is_err());
}
#[test] fn a_new_component_keeps_unrelated_verified_receipts() {
    let root=tempfile::tempdir().unwrap();let mut catalogue=fixture(root.path());
    Engine::with_catalogue(root.path().into(),catalogue.clone()).unwrap().verify(VerifyMode::Cached,&|_|{}).unwrap();
    catalogue.components.push(second_component(root.path()));
    let engine=Engine::with_catalogue(root.path().into(),catalogue).unwrap();let hashed=Mutex::new(Vec::new());
    engine.verify(VerifyMode::Cached,&|s|{if s.verification.as_ref().is_some_and(|v|v.stage.as_deref()==Some("hashing")){hashed.lock().unwrap().push(s.message);}}).unwrap();
    assert_eq!(*hashed.lock().unwrap(),vec!["Checking Second"]);
}
#[test] fn changed_pinned_digest_and_forced_verification_cannot_reuse_cache() {
    let root=tempfile::tempdir().unwrap();let mut catalogue=fixture(root.path());
    let engine=Engine::with_catalogue(root.path().into(),catalogue.clone()).unwrap();engine.verify(VerifyMode::Cached,&|_|{}).unwrap();
    let hashed=Mutex::new(0);engine.verify(VerifyMode::FullHash,&|s|{if s.verification.as_ref().is_some_and(|v|v.stage.as_deref()==Some("hashing")){*hashed.lock().unwrap()+=1;}}).unwrap();assert_eq!(*hashed.lock().unwrap(),1);
    catalogue.components[0].files[0].sha256=format!("{:x}",Sha256::digest(b"other"));
    let changed=Engine::with_catalogue(root.path().into(),catalogue).unwrap().verify(VerifyMode::Cached,&|_|{}).unwrap();
    assert_eq!(changed.components[0].state,"attention");assert!(changed.components[0].message.contains("Checksum mismatch"));
}
#[test] fn completed_components_survive_a_cancelled_following_check() {
    let root=tempfile::tempdir().unwrap();let mut catalogue=fixture(root.path());catalogue.components.push(second_component(root.path()));
    let engine=Engine::with_catalogue(root.path().into(),catalogue).unwrap();
    assert!(engine.verify(VerifyMode::Cached,&|s|{if s.message=="Checking Second"{engine.pause();}}).is_err());
    let receipt:Checks=serde_json::from_slice(&fs::read(root.path().join("data/engine/verification.json")).unwrap()).unwrap();
    assert!(receipt.components.contains_key("test"));assert!(!receipt.components.contains_key("second"));assert!(!engine.snapshot().active);
    let hashed=Mutex::new(Vec::new());engine.verify(VerifyMode::Cached,&|s|{if s.verification.as_ref().is_some_and(|v|v.stage.as_deref()==Some("hashing")){hashed.lock().unwrap().push(s.message);}}).unwrap();
    assert_eq!(*hashed.lock().unwrap(),vec!["Checking Second"]);
}
#[test] fn legacy_receipts_need_their_original_catalogue_signature() {
    let root=tempfile::tempdir().unwrap();let catalogue=fixture(root.path());
    let engine=Engine::with_catalogue(root.path().into(),catalogue.clone()).unwrap();engine.verify(VerifyMode::Cached,&|_|{}).unwrap();
    let path=root.path().join("data/engine/verification.json");let mut receipt:serde_json::Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    receipt.as_object_mut().unwrap().remove("signatures");atomic_json(&path,&receipt).unwrap();
    let hashed=Mutex::new(0);engine.verify(VerifyMode::Cached,&|s|{if s.verification.as_ref().is_some_and(|v|v.stage.as_deref()==Some("hashing")){*hashed.lock().unwrap()+=1;}}).unwrap();assert_eq!(*hashed.lock().unwrap(),0);
    receipt["catalogue"]=serde_json::json!("old-contract");atomic_json(&path,&receipt).unwrap();
    engine.verify_selected(VerifyMode::Cached,Some("absent"),&|_|{}).unwrap();
    engine.verify(VerifyMode::Cached,&|s|{if s.verification.as_ref().is_some_and(|v|v.stage.as_deref()==Some("hashing")){*hashed.lock().unwrap()+=1;}}).unwrap();assert_eq!(*hashed.lock().unwrap(),1);
}
#[test]
fn verification_leaves_an_equivalent_receipt_in_place() {
    use std::time::Duration;
    let root = tempfile::tempdir().unwrap();
    let catalogue = fixture(root.path());
    let engine = Engine::with_catalogue(root.path().into(), catalogue).unwrap();
    engine.verify(VerifyMode::Cached, &|_| {}).unwrap();
    let receipt = root.path().join("data/engine/verification.json");
    let saved_time = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    File::options().write(true).open(&receipt).unwrap().set_modified(saved_time).unwrap();
    let installed = fs::read(&receipt).unwrap();
    for mode in [VerifyMode::Cached, VerifyMode::FullHash] {
        engine.verify(mode, &|_| {}).unwrap();
        assert_eq!(fs::metadata(&receipt).unwrap().modified().unwrap(), saved_time);
        assert_eq!(fs::read(&receipt).unwrap(), installed);
    }
    fs::remove_file(root.path().join("models/test/file")).unwrap();
    engine.verify(VerifyMode::Cached, &|_| {}).unwrap();
    assert_ne!(fs::read(&receipt).unwrap(), installed);
}
#[test] fn verification_catches_changes_and_missing_files() {
    let root = tempfile::tempdir().unwrap(); let catalog = fixture(root.path()); let e = Engine::with_catalogue(root.path().into(), catalog).unwrap();
    assert_eq!(e.verify(VerifyMode::Cached, &|_| {}).unwrap().components[0].state, "installed");
    fs::write(root.path().join("models/test/file"), b"wrong").unwrap(); assert_eq!(e.verify(VerifyMode::FullHash, &|_| {}).unwrap().components[0].state, "attention");
    fs::remove_file(root.path().join("models/test/file")).unwrap(); assert_eq!(e.verify(VerifyMode::Cached, &|_| {}).unwrap().components[0].state, "missing");
}
#[test] fn verification_reports_completed_checks_without_claiming_gpu_readiness() {
    let root = tempfile::tempdir().unwrap(); let c = fixture(root.path());
    let e = Engine::with_catalogue(root.path().into(), c).unwrap();
    let events = Mutex::new(Vec::new());
    let result = e.verify(VerifyMode::Cached, &|s| { if let Some(v) = s.verification { events.lock().unwrap().push((v.completed,v.total,s.ready)); } }).unwrap();
    let events = events.into_inner().unwrap();
    assert_eq!(events.first(),Some(&(0,1,false)));
    assert_eq!(events.last(),Some(&(1,1,false)));
    assert!(events.windows(2).all(|w| w[0].0 <= w[1].0));
    assert!(!result.ready);
}
#[test] fn import_rejects_corruption_without_replacing_old_files() {
    let root = tempfile::tempdir().unwrap(); let c = fixture(root.path()); let e = Engine::with_catalogue(root.path().into(), c).unwrap();
    let source = tempfile::tempdir().unwrap(); fs::write(source.path().join("file"), b"wrong").unwrap();
    assert!(e.install("test", Some(source.path()), BrowserState::Closed, &|_| {}).is_err());
    assert_eq!(fs::read(root.path().join("models/test/file")).unwrap(), b"valid");
    fs::write(source.path().join("file"), b"valid").unwrap(); assert_eq!(e.install("test", Some(source.path()), BrowserState::Closed, &|_| {}).unwrap().components[0].state, "installed");
    assert!(!root.path().join("data/engine/install-journal.json").exists());
}
#[test] fn cancelled_import_keeps_the_existing_component() {
    let root=tempfile::tempdir().unwrap(); let c=fixture(root.path()); let e=Engine::with_catalogue(root.path().into(),c).unwrap();
    let source=tempfile::tempdir().unwrap(); fs::write(source.path().join("file"),b"valid").unwrap();
    let result=e.install("test",Some(source.path()),BrowserState::Closed,&|s|{if s.message=="Importing and checking local component files"{e.pause();}});
    assert!(result.is_err()); assert_eq!(fs::read(root.path().join("models/test/file")).unwrap(),b"valid");
    assert!(!e.snapshot().active); assert!(!root.path().join("temp/components/test/incoming").exists());
}
#[cfg(windows)]
#[test] fn insufficient_space_is_actionable() {
    let root=tempfile::tempdir().unwrap(); assert!(space(root.path(),u64::MAX).unwrap_err().contains("Not enough space"));
}
#[test] fn paths_and_busy_tasks_are_rejected() {
    let root = tempfile::tempdir().unwrap(); let c = fixture(root.path()); let e = Engine::with_catalogue(root.path().into(), c).unwrap();
    for path in ["../data/file", "models/../../escape", "C:/outside", "models/file:stream", "models/NUL", "models/x.", "models\\file"] { assert!(contained(root.path(), path).is_err()); }
    let _lock = e.operation.lock().unwrap(); assert!(e.verify(VerifyMode::Cached, &|_| {}).is_err());
    assert!(e.install("test", None, BrowserState::Closed, &|_| {}).is_err());
}
#[test] fn interrupted_promotion_restores_backup() {
    let root = tempfile::tempdir().unwrap(); let c = fixture(root.path()); let e = Engine::with_catalogue(root.path().into(), c.clone()).unwrap();
    let base = root.path().join("temp/components/test"); fs::create_dir_all(base.join("rollback/models")).unwrap();
    fs::rename(root.path().join("models/test"), base.join("rollback/models/test")).unwrap();
    fs::create_dir_all(root.path().join("models/test")).unwrap(); fs::write(root.path().join("models/test/file"), b"wrong").unwrap();
    atomic_json(&root.path().join("data/engine/install-journal.json"), &Journal { component: "test".into(), committed: false, moves: vec![Move { path: "models/test".into(), existed: true }] }).unwrap();
    drop(e); let e = Engine::with_catalogue(root.path().into(), c).unwrap();
    assert_eq!(e.verify(VerifyMode::Cached, &|_| {}).unwrap().components[0].state, "installed");
}
fn archive_case(entry: &str, contents: &[u8], target: &str, size: u64) -> (tempfile::TempDir, Engine, PathBuf, Artifact) {
    let root = tempfile::tempdir().unwrap(); let c = fixture(root.path()); let e = Engine::with_catalogue(root.path().into(), c).unwrap();
    let path = root.path().join("fixture.zip");
    let mut archive = zip::ZipWriter::new(File::create(&path).unwrap());
    archive.start_file(entry, zip::write::SimpleFileOptions::default()).unwrap(); archive.write_all(contents).unwrap(); archive.finish().unwrap();
    let artifact = Artifact { urls: vec![], size, sha256: String::new(), kind: "zip".into(), target: None, mappings: vec![Mapping { entry: entry.into(), target: target.into() }], parts:vec![] };
    (root, e, path, artifact)
}
#[test] fn archives_reject_traversal_and_expansion_mismatch() {
    for entry in ["../outside", "models/test/file:stream", "C:/outside"] {
        let (root,e,archive,a) = archive_case(entry,b"valid","models/test/file",5);
        assert!(e.extract(&archive,&root.path().join("stage"),&e.catalogue.components[0],&a).is_err());
        assert!(!root.path().join("outside").exists());
    }
    let (root,e,archive,a) = archive_case("payload",b"oversized","models/test/file",9);
    assert!(e.extract(&archive,&root.path().join("stage"),&e.catalogue.components[0],&a).is_err());
}
#[test] fn archive_maps_only_declared_files_and_checks_final_digest() {
    let (root,e,archive,a) = archive_case("nested/end2end.onnx",b"valid","models/test/file",5);
    let stage = root.path().join("stage"); e.extract(&archive,&stage,&e.catalogue.components[0],&a).unwrap();
    assert_eq!(fs::read(stage.join("models/test/file")).unwrap(),b"valid");
    assert!(!stage.join("nested").exists());
}
#[test] fn catalogue_cannot_target_settings_or_share_component_files() {
    let root = tempfile::tempdir().unwrap(); let mut c = fixture(root.path()); c.components[0].roots = vec!["data/settings.json".into()];
    assert!(Engine::with_catalogue(root.path().into(), c).is_err());
    let mut c = fixture(root.path()); let mut duplicate = c.components[0].clone(); duplicate.id = "other".into(); c.components.push(duplicate);
    assert!(Engine::with_catalogue(root.path().into(),c).is_err());
    let mut c = fixture(root.path()); let mut nested = c.components[0].clone(); nested.id = "nested".into(); nested.roots=vec!["models/test/sub".into()];
    nested.files[0].path="models/test/sub/file".into(); c.components.push(nested);
    assert!(Engine::with_catalogue(root.path().into(),c).is_err());
    let mut c = fixture(root.path()); let digest=c.components[0].files[0].sha256.clone(); c.components[0].files.push(Expected{path:"models/test/FILE".into(),size:5,sha256:digest});
    assert!(Engine::with_catalogue(root.path().into(),c).is_err());
}
#[test] fn archives_reject_case_collisions_and_symbolic_links() {
    let root=tempfile::tempdir().unwrap(); let c=fixture(root.path()); let e=Engine::with_catalogue(root.path().into(),c).unwrap();
    let path=root.path().join("duplicate.zip"); let mut writer=zip::ZipWriter::new(File::create(&path).unwrap());
    for name in ["payload","PAYLOAD"] { writer.start_file(name,zip::write::SimpleFileOptions::default()).unwrap(); writer.write_all(b"valid").unwrap(); } writer.finish().unwrap();
    let a=Artifact{urls:vec![],size:0,sha256:String::new(),kind:"zip".into(),target:None,mappings:vec![Mapping{entry:"payload".into(),target:"models/test/file".into()}],parts:vec![]};
    assert!(e.extract(&path,&root.path().join("stage"),&e.catalogue.components[0],&a).is_err());
    let path=root.path().join("link.zip"); let mut writer=zip::ZipWriter::new(File::create(&path).unwrap());
    writer.add_symlink("payload","../../outside",zip::write::SimpleFileOptions::default()).unwrap(); writer.finish().unwrap();
    assert!(e.extract(&path,&root.path().join("stage"),&e.catalogue.components[0],&a).is_err());
}
#[test] fn file_changes_invalidate_cached_verification_and_health() {
    let root=tempfile::tempdir().unwrap(); let c=fixture(root.path()); let e=Engine::with_catalogue(root.path().into(),c).unwrap();
    assert_eq!(e.snapshot().components[0].state,"unchecked");
    e.verify(VerifyMode::Cached,&|_|{}).unwrap(); e.health(Ok("Fixture GPU".into()),&|_|{}); assert!(e.snapshot().ready);
    let file=root.path().join("models/test/file");
    let handle=File::options().write(true).open(&file).unwrap(); handle.set_modified(UNIX_EPOCH+std::time::Duration::from_secs(1)).unwrap(); drop(handle);
    fs::write(file,b"wrong").unwrap();
    let changed=e.verify(VerifyMode::Cached,&|_|{}).unwrap(); assert!(!changed.ready); assert_eq!(changed.components[0].state,"attention");
}
#[test] fn ready_needs_health_and_failed_health_is_visible() {
    let root = tempfile::tempdir().unwrap(); let c = fixture(root.path()); let e = Engine::with_catalogue(root.path().into(), c).unwrap();
    assert!(!e.verify(VerifyMode::Cached,&|_|{}).unwrap().ready); e.health(Ok("Fixture GPU".into()),&|_|{}); assert!(e.snapshot().ready);
    e.health(Err("GPU unavailable".into()),&|_|{}); assert!(!e.snapshot().ready); assert_eq!(e.snapshot().message,"GPU unavailable");
}
#[test] fn bundled_catalogue_has_three_mirrors_and_manual_files_metadata() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::new(root.path().into()).expect("Bundled startup catalogue is invalid");
    let snap = engine.snapshot();
    for component in &engine.catalogue.components {
        let status = snap.components.iter().find(|c| c.id == component.id).unwrap();
        assert!(!status.manual_files.is_empty(), "{} should expose manual_files", component.id);
        assert!(!status.download_failed);
        assert!(status.mirror_errors.is_empty());
        if !component.artifacts.is_empty() {
            for artifact in &component.artifacts {
                if !artifact.parts.is_empty() {
                    for part in &artifact.parts {
                        assert!(part.urls.len() >= 3, "{} part should have >=3 mirrors", component.id);
                    }
                } else {
                    assert!(artifact.urls.len() >= 3, "{} artifact should have >=3 mirrors", component.id);
                }
            }
        }
    }
    let camera = snap.components.iter().find(|c| c.id == "camera").unwrap();
    assert_eq!(camera.source.as_deref(), Some("https://huggingface.co/microsoft/moge-2-vitl-normal"));
    assert!(camera.manual_files[0].urls[0].contains("microsoft/moge-2-vitl-normal"));
}
#[test] fn import_works_after_unicode_folder_relocation() {
    let base = tempfile::tempdir().unwrap(); let original = base.path().join("Original"); fs::create_dir(&original).unwrap();
    let c = fixture(&original); let moved = base.path().join("PoseSnap moved — தமிழ்"); fs::rename(&original,&moved).unwrap();
    let e = Engine::with_catalogue(moved.clone(),c).unwrap(); assert_eq!(e.verify(VerifyMode::Cached,&|_|{}).unwrap().components[0].state,"installed");
    let source = base.path().join("file"); fs::write(&source,b"valid").unwrap(); e.install("test",Some(&source),BrowserState::Closed,&|_|{}).unwrap();
    assert_eq!(fs::read(moved.join("models/test/file")).unwrap(),b"valid");
}
