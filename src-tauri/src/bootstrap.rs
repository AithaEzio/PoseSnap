//! Native first-run recovery: deliberately independent of WebView2 and Python.
use crate::engine::{BrowserState, Engine, VerifyMode};
use std::{
    ptr::{null, null_mut},
    sync::{Arc, Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

struct State {
    engine: Arc<Engine>,
    closing: bool,
    continued: bool,
    rendered: String,
}

struct ChildSpec<'a> {
    class: &'a str,
    title: &'a str,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: usize,
}

static STATE: OnceLock<Mutex<Option<State>>> = OnceLock::new();

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

// SAFETY: `parent` must be a valid Win32 window handle belonging to the current thread.
unsafe fn child(parent: HWND, spec: ChildSpec<'_>) -> HWND {
    let class = wide(spec.class);
    let title = wide(spec.title);
    // SAFETY: `class` and `title` are NUL-terminated UTF-16 buffers that outlive `CreateWindowExW`,
    // and `parent` is guaranteed valid by the caller.
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_CHILD | WS_VISIBLE | spec.style,
            spec.x,
            spec.y,
            spec.width,
            spec.height,
            parent,
            spec.id as HMENU,
            GetModuleHandleW(null()),
            null(),
        )
    };
    // SAFETY: `window` is the newly created child HWND (null is safely ignored by SendMessageW).
    unsafe {
        SendMessageW(window, WM_SETFONT, GetStockObject(DEFAULT_GUI_FONT) as usize, 1);
    }
    window
}

// SAFETY: `window` must be a valid Win32 control handle.
unsafe fn text(window: HWND) -> String {
    // SAFETY: `window` is valid per caller contract; buffer length includes space for NUL terminator.
    let len = unsafe { GetWindowTextLengthW(window) };
    let cap = usize::try_from(len).unwrap_or(0) + 1;
    let mut buffer = vec![0u16; cap];
    // SAFETY: `buffer` has capacity `cap`, which fits into `i32` for Win32 edit controls.
    let count = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), i32::try_from(buffer.len()).unwrap_or(i32::MAX)) };
    let valid = usize::try_from(count).unwrap_or(0).min(buffer.len());
    String::from_utf16_lossy(&buffer[..valid])
}

/// # Safety
/// Invoked by Win32 window message dispatch with valid `HWND`, message ID, and parameters.
unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_COMMAND => {
            let id = wparam & 0xffff;
            let Some(mut guard) = STATE.get().and_then(|s| s.lock().ok()) else { return 0; };
            let Some(state) = guard.as_mut() else { return 0; };
            let snapshot = state.engine.snapshot();
            if id == 15 {
                state.engine.pause();
                return 0;
            }
            if id == 14 && !snapshot.active && snapshot.components.iter().any(|c| c.id == "browser" && c.state == "installed") {
                state.continued = true;
                // SAFETY: `window` is the active dialog HWND from Win32 dispatch.
                unsafe { DestroyWindow(window); }
                return 0;
            }
            if [11, 12, 13].contains(&id) && !snapshot.active {
                // SAFETY: Control IDs 10 and 16 are child controls created in `run` on `window`.
                let selected = unsafe { SendMessageW(GetDlgItem(window, 10), CB_GETCURSEL, 0, 0) }.max(0) as usize;
                let Some(component) = state.engine.catalogue.components.get(selected) else { return 0; };
                let component = component.id.clone();
                let engine = state.engine.clone();
                // SAFETY: Control ID 16 is the edit control created in `run` on `window`.
                let source = unsafe { text(GetDlgItem(window, 16)) }.trim().trim_matches('"').to_owned();
                std::thread::spawn(move || {
                    let result = if id == 13 {
                        engine.verify(VerifyMode::FullHash, &|_| {})
                    } else if id == 12 && source.trim().is_empty() {
                        Err("Paste the component folder or exact archive path, then choose Import.".into())
                    } else {
                        engine.install(
                            &component,
                            (id == 12).then(|| std::path::Path::new(source.trim())),
                            BrowserState::Closed,
                            &|_| {},
                        )
                    };
                    if let Err(error) = result {
                        engine.health(Err(error), &|_| {});
                    }
                });
            }
            0
        }
        WM_TIMER => {
            let Some(mut guard) = STATE.get().and_then(|s| s.lock().ok()) else { return 0; };
            let Some(state) = guard.as_mut() else { return 0; };
            let snapshot = state.engine.snapshot();
            let mut message = format!("{}\r\n\r\n", snapshot.message);
            for c in &snapshot.components {
                let status = match c.state.as_str() {
                    "installed" => "Installed",
                    "missing" => "Missing",
                    "unchecked" => "Not checked",
                    "checking" => "Checking",
                    _ => "Needs attention",
                };
                message += &format!("{}: {}\r\n  {}\r\n", c.label, status, c.locations.join("; "));
            }
            for t in &snapshot.transfers {
                let mirror = if t.source_count > 1 {
                    format!(" [Mirror {}/{}: {}]", t.source_index, t.source_count, t.source_host)
                } else {
                    String::new()
                };
                message += &format!("\r\n{}{}: {:.1} / {:.1} MB", t.label, mirror, t.bytes as f64 / 1e6, t.total as f64 / 1e6);
            }
            // SAFETY: Child control handles belong to `window` created in `run`.
            unsafe {
                let selected = SendMessageW(GetDlgItem(window, 10), CB_GETCURSEL, 0, 0).max(0) as usize;
                if let Some(c) = snapshot.components.get(selected) {
                    if !c.message.is_empty() {
                        message += &format!("\r\n\r\n{}", c.message);
                    }
                    if c.download_failed {
                        message += "\r\n\r\nManual web download guide:";
                        for err in &c.mirror_errors {
                            message += &format!("\r\n  - {err}");
                        }
                        if let Some(src) = &c.source {
                            message += &format!("\r\n  Official source: {src}");
                        }
                        for mf in &c.manual_files {
                            message += &format!("\r\n  File: {} ({:.1} MB) -> {}", mf.label, mf.size as f64 / 1e6, mf.target_path);
                            for (idx, url) in mf.urls.iter().enumerate() {
                                message += &format!("\r\n    Mirror {}: {url}", idx + 1);
                            }
                        }
                        message += "\r\n  Download the file(s) in your web browser, paste the file or folder path above, and click Import from disk.";
                    }
                    EnableWindow(GetDlgItem(window, 11), i32::from(!snapshot.active && c.downloadable));
                }
                if message != state.rendered {
                    let wide_msg = wide(&message);
                    SetWindowTextW(GetDlgItem(window, 17), wide_msg.as_ptr());
                    state.rendered = message;
                }
                for id in [10, 12, 13, 16] {
                    EnableWindow(GetDlgItem(window, id), i32::from(!snapshot.active));
                }
                EnableWindow(GetDlgItem(window, 15), i32::from(snapshot.active));
                EnableWindow(
                    GetDlgItem(window, 14),
                    i32::from(!snapshot.active && snapshot.components.iter().any(|c| c.id == "browser" && c.state == "installed")),
                );
                if state.closing && !snapshot.active {
                    DestroyWindow(window);
                }
            }
            0
        }
        WM_CLOSE => {
            let Some(mut guard) = STATE.get().and_then(|s| s.lock().ok()) else { return 0; };
            let Some(state) = guard.as_mut() else { return 0; };
            if state.engine.snapshot().active {
                state.closing = true;
                state.engine.pause();
            } else {
                // SAFETY: `window` is the active dialog HWND from Win32 dispatch.
                unsafe { DestroyWindow(window); }
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: Standard Win32 quit signal on main setup window teardown.
            unsafe { PostQuitMessage(0); }
            0
        }
        // SAFETY: Forwarding unhandled messages to `DefWindowProcW` with unchanged Win32 arguments.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

pub fn run(engine: Arc<Engine>) -> Result<bool, String> {
    let slot = STATE.get_or_init(|| Mutex::new(None));
    *slot.lock().map_err(|_| "Setup state failed")? = Some(State {
        engine: engine.clone(),
        closing: false,
        continued: false,
        rendered: String::new(),
    });
    // SAFETY: Creates and runs a modal Win32 setup window on the calling thread using valid
    // NUL-terminated UTF-16 class/title strings and zero-initialized Win32 POD structs.
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("PoseSnapEngineSetup");
        let title = wide("PoseSnap · Portable engine setup");
        let registration = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_WINDOW + 1) as HBRUSH,
            ..std::mem::zeroed()
        };
        RegisterClassW(&registration);
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            780,
            650,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err("Could not open the portable setup window".into());
        }
        child(window, ChildSpec { class: "STATIC", title: "Prepare your local PoseSnap engine", style: 0, x: 24, y: 20, width: 720, height: 26, id: 1 });
        child(window, ChildSpec { class: "STATIC", title: "Components stay in this folder. No system Python, browser installer or administrator access is used.", style: 0, x: 24, y: 52, width: 720, height: 40, id: 2 });
        let combo = child(window, ChildSpec { class: "COMBOBOX", title: "", style: CBS_DROPDOWNLIST as u32 | WS_VSCROLL, x: 24, y: 96, width: 710, height: 280, id: 10 });
        for c in &engine.catalogue.components {
            let label = wide(&c.label);
            SendMessageW(combo, CB_ADDSTRING, 0, label.as_ptr() as isize);
        }
        SendMessageW(combo, CB_SETCURSEL, 0, 0);
        child(window, ChildSpec { class: "STATIC", title: "Offline fallback: paste a component folder, complete PoseSnap folder or verified archive path.", style: 0, x: 24, y: 137, width: 710, height: 38, id: 3 });
        child(window, ChildSpec { class: "EDIT", title: "", style: WS_BORDER | ES_AUTOHSCROLL as u32, x: 24, y: 178, width: 710, height: 28, id: 16 });
        child(window, ChildSpec { class: "BUTTON", title: "Download / resume", style: 0, x: 24, y: 220, width: 170, height: 32, id: 11 });
        child(window, ChildSpec { class: "BUTTON", title: "Import from disk", style: 0, x: 206, y: 220, width: 155, height: 32, id: 12 });
        child(window, ChildSpec { class: "BUTTON", title: "Verify files", style: 0, x: 373, y: 220, width: 130, height: 32, id: 13 });
        child(window, ChildSpec { class: "BUTTON", title: "Pause", style: 0, x: 515, y: 220, width: 98, height: 32, id: 15 });
        child(window, ChildSpec { class: "EDIT", title: "Checking private components…", style: WS_BORDER | WS_VSCROLL | ES_MULTILINE as u32 | ES_READONLY as u32 | ES_AUTOVSCROLL as u32, x: 24, y: 270, width: 710, height: 275, id: 17 });
        child(window, ChildSpec { class: "BUTTON", title: "Open workspace", style: BS_DEFPUSHBUTTON as u32, x: 564, y: 563, width: 170, height: 32, id: 14 });
        child(window, ChildSpec { class: "STATIC", title: "Missing browser? Import it here first. Remaining components can be managed in Settings.", style: 0, x: 24, y: 565, width: 520, height: 38, id: 4 });
        SetTimer(window, 1, 150, None);
        ShowWindow(window, SW_SHOW);
        UpdateWindow(window);
        std::thread::spawn(move || {
            if let Err(e) = engine.verify_browser() {
                engine.health(Err(e), &|_| {});
            }
        });
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(window, &message) == 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    let state = slot.lock().map_err(|_| "Setup state failed")?.take().ok_or("Setup state missing")?;
    Ok(state.continued)
}
