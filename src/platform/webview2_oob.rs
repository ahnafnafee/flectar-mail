//! Embedded WebView2 host for Outlook Graph out-of-band (`urn:ietf:wg:oauth:2.0:oob`)
//! authorization code capture.
//!
//! On Windows, opens an owned Win32 window hosting a Chromium-based WebView2
//! controller on a dedicated STA thread, navigates it to the Microsoft authorize
//! URL, and captures the authorization code in two ways, in order:
//!   (a) `NavigationStarting` interception of `urn:ietf:wg:oauth:2.0:oob?code=...&state=...`;
//!   (b) fallback DOM/text read via `ExecuteScript` after `NavigationCompleted`.
//!
//! Android delegates to its native WebView activity. Other platforms return
//! `OobCaptureResult::Unavailable` and use the browser + paste fallback.

use flectar_mail_core::oauth::oob_capture::OobCaptureResult;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

#[cfg(target_os = "windows")]
use flectar_mail_core::oauth::oob_capture::{
    parse_embedded_redirect_code, parse_oob_dom_payload,
};

#[derive(Clone)]
struct ActiveHost {
    outcome: Arc<Mutex<Option<OobCaptureResult>>>,
    close_window: Arc<dyn Fn() + Send + Sync>,
}

/// Handle allowing the Slint UI thread to close an active embedded WebView2
/// sign-in window when the user clicks "Use browser instead" or "Cancel sign-in".
#[derive(Clone, Default)]
pub(crate) struct EmbeddedOobHostHandle {
    active: Arc<Mutex<Option<ActiveHost>>>,
}

impl EmbeddedOobHostHandle {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Close the active embedded sign-in window because the user chose
    /// "Use browser instead". Returns `true` if a live window was signaled.
    pub(crate) fn switch_to_browser(&self) -> bool {
        self.finish_active(OobCaptureResult::SwitchedToBrowser)
    }

    /// Close the active embedded sign-in window because the user canceled sign-in.
    /// Returns `true` if a live window was signaled.
    pub(crate) fn cancel(&self) -> bool {
        self.finish_active(OobCaptureResult::Cancelled)
    }

    fn finish_active(&self, result: OobCaptureResult) -> bool {
        let active = {
            let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            guard.take()
        };
        let Some(active) = active else {
            return false;
        };
        {
            let mut slot = active
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(result);
            }
        }
        (active.close_window)();
        true
    }

    #[cfg(any(target_os = "windows", target_os = "android"))]
    fn set_active(&self, host: ActiveHost) {
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(host);
    }

    #[cfg(target_os = "windows")]
    fn clear_active(&self) {
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = None;
    }
}

/// Run an embedded OOB sign-in capture session.
///
/// On Windows, opens an owned WebView2 window and awaits code capture, user
/// cancel, timeout, or runtime unavailability. Android uses a WebView activity.
pub(crate) async fn capture_oob_code(
    auth_url: String,
    expected_state: String,
    owner_hwnd: Option<isize>,
    timeout: Duration,
    host_handle: EmbeddedOobHostHandle,
) -> OobCaptureResult {
    capture_embedded_code(auth_url, expected_state, None, owner_hwnd, timeout, host_handle).await
}

/// Run an embedded sign-in capture session. `expected_redirect` is the
/// loopback redirect (`http://127.0.0.1:<port>/`) for Gmail Desktop clients
/// or `None` for Microsoft OOB (`urn:ietf:wg:oauth:2.0:oob`) rounds.
pub(crate) async fn capture_embedded_code(
    auth_url: String,
    expected_state: String,
    expected_redirect: Option<String>,
    owner_hwnd: Option<isize>,
    timeout: Duration,
    host_handle: EmbeddedOobHostHandle,
) -> OobCaptureResult {
    // An empty expected state must never silently accept any code: without a
    // state to bind against, the capture falls through to the paste field
    // instead of guessing.
    if expected_state.trim().is_empty() {
        return OobCaptureResult::Unavailable(
            "sign-in round carried no state; using the browser paste field".into(),
        );
    }
    #[cfg(target_os = "windows")]
    {
        windows_impl::capture_embedded_code(
            auth_url,
            expected_state,
            expected_redirect,
            owner_hwnd,
            timeout,
            host_handle,
        )
        .await
    }

    #[cfg(target_os = "android")]
    {
        let _ = owner_hwnd;
        android_impl::capture(auth_url, expected_state, expected_redirect, timeout, host_handle)
            .await
    }

    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        let _ = (auth_url, expected_state, expected_redirect, owner_hwnd, timeout, host_handle);
        OobCaptureResult::Unavailable("Embedded WebView2 sign-in is only supported on Windows".into())
    }
}

/// Snapshot the rendered OOB code page after navigation completes.
#[cfg(any(target_os = "windows", target_os = "android"))]
const DOM_READ_SCRIPT: &str = r#"(() => {
    const fields = [];
    const nodes = document.querySelectorAll('input[name="code"], input[readonly], textarea[readonly], code, pre');
    for (const el of nodes) {
        const v = (typeof el.value === 'string' ? el.value : (el.innerText || el.textContent || '')).trim();
        if (v) fields.push(v);
    }
    return JSON.stringify({
        url: window.location ? String(window.location.href || '') : '',
        title: String(document.title || ''),
        fields: fields,
        body: document.body ? String(document.body.innerText || '') : ''
    });
})()"#;

#[cfg(any(target_os = "windows", target_os = "android"))]
#[derive(serde::Deserialize)]
struct DomSnapshot {
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    body: String,
}

#[cfg(target_os = "android")]
#[path = "android/embedded_capture.rs"]
mod android_impl;

#[cfg(target_os = "android")]
pub use android_impl::{
    EmbeddedCaptureLaunch, configure_embedded_capture, matches_embedded_redirect,
};

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
        ICoreWebView2Environment,
    };
    use webview2_com::{
        CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler,
        NavigationCompletedEventHandler, NavigationStartingEventHandler, take_pwstr,
        wait_with_pump,
    };
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GWLP_USERDATA, GetClientRect, GetMessageW, GetWindowLongPtrW, GetWindowRect,
        HICON, IDC_ARROW, IMAGE_ICON, KillTimer, LR_SHARED, LoadCursorW, LoadImageW, MSG,
        PostMessageW, PostQuitMessage, RegisterClassExW,
        SW_SHOWNORMAL, SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow,
        TranslateMessage, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY, WM_NCDESTROY, WM_SIZE, WM_TIMER,
        WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_THICKFRAME,
    };
    use windows::core::{PCWSTR, PWSTR};

    const WINDOW_CLASS_NAME: &str = "FlectarMailWebView2OobHost";
    const WINDOW_TITLE: &str = "Sign in to Microsoft";
    const DEFAULT_WIDTH: i32 = 520;
    const DEFAULT_HEIGHT: i32 = 720;
    const TIMER_TIMEOUT_ID: usize = 1;

    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }

    struct WindowUserData {
        controller: RefCell<Option<ICoreWebView2Controller>>,
        outcome: Arc<Mutex<Option<OobCaptureResult>>>,
    }

    /// Close the WebView2 controller if one is installed. `Close()` is what
    /// tells Chromium to release its GPU compositor surfaces; dropping the
    /// COM interface alone only drops a reference count.
    fn close_controller(data: &WindowUserData) {
        // Take the controller out of the RefCell first: `Close()` can
        // synchronously re-enter `wnd_proc` (e.g. WM_SIZE), and a held
        // `borrow_mut` would panic on the next `borrow()`.
        let controller = data.controller.borrow_mut().take();
        if let Some(controller) = controller {
            unsafe {
                let _ = controller.SetIsVisible(false);
                let _ = controller.Close();
            }
        }
    }

    /// Free the `Box<WindowUserData>` stored in GWLP_USERDATA.
    /// Must only run from WM_NCDESTROY, after WM_DESTROY has
    /// already closed the controller. The pointer is cleared
    /// before the Box is dropped, so a re-entrant `wnd_proc`
    /// sees a null pointer and the Box is freed exactly once.
    unsafe fn free_user_data(hwnd: HWND) {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowUserData;
        if !ptr.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
        }
    }

    fn to_wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn record_outcome(slot: &Arc<Mutex<Option<OobCaptureResult>>>, result: OobCaptureResult) {
        let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_none() {
            *guard = Some(result);
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowUserData;
        if !ptr.is_null() {
            let data = unsafe { &*ptr };
            match msg {
                WM_SIZE => {
                    if let Some(controller) = data.controller.borrow().as_ref() {
                        let mut rect = RECT::default();
                        if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
                            let _ = unsafe { controller.SetBounds(rect) };
                        }
                    }
                    return LRESULT(0);
                }
                WM_TIMER if wparam.0 == TIMER_TIMEOUT_ID => {
                    let _ = unsafe { KillTimer(Some(hwnd), TIMER_TIMEOUT_ID) };
                    record_outcome(&data.outcome, OobCaptureResult::TimedOut);
                    let _ = unsafe { DestroyWindow(hwnd) };
                    return LRESULT(0);
                }
                WM_CLOSE => {
                    record_outcome(&data.outcome, OobCaptureResult::Cancelled);
                    let _ = unsafe { DestroyWindow(hwnd) };
                    return LRESULT(0);
                }
                WM_DESTROY => {
                    let _ = unsafe { KillTimer(Some(hwnd), TIMER_TIMEOUT_ID) };
                    close_controller(data);
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(0);
                }
                WM_NCDESTROY => {
                    unsafe { free_user_data(hwnd) };
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                }
                _ => {}
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(super) async fn capture_embedded_code(
        auth_url: String,
        expected_state: String,
        expected_redirect: Option<String>,
        owner_hwnd: Option<isize>,
        timeout: Duration,
        host_handle: EmbeddedOobHostHandle,
    ) -> OobCaptureResult {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawn = std::thread::Builder::new()
            .name("flectar-webview2-oob".into())
            .spawn(move || {
                let result = run_webview2_sta_loop(
                    &auth_url,
                    &expected_state,
                    expected_redirect.as_deref(),
                    owner_hwnd,
                    timeout,
                    &host_handle,
                );
                host_handle.clear_active();
                let _ = tx.send(result);
            });
        if let Err(err) = spawn {
            return OobCaptureResult::Unavailable(format!(
                "could not spawn WebView2 sign-in thread: {err}"
            ));
        }
        rx.await.unwrap_or(OobCaptureResult::Cancelled)
    }

    fn run_webview2_sta_loop(
        auth_url: &str,
        expected_state: &str,
        expected_redirect: Option<&str>,
        owner_hwnd: Option<isize>,
        timeout: Duration,
        host_handle: &EmbeddedOobHostHandle,
    ) -> OobCaptureResult {
        let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if com_hr.is_err() {
            return OobCaptureResult::Unavailable(format!(
                "COM STA initialization failed: {com_hr:?}"
            ));
        }
        let _com_guard = ComGuard;

        let hinstance = match unsafe { GetModuleHandleW(None) } {
            Ok(module) => module,
            Err(err) => {
                return OobCaptureResult::Unavailable(format!("GetModuleHandleW failed: {err}"));
            }
        };

        let class_wide = to_wide(WINDOW_CLASS_NAME);
        let title_wide = to_wide(WINDOW_TITLE);
        let icon = unsafe {
            LoadImageW(Some(hinstance.into()), PCWSTR(1 as _), IMAGE_ICON, 0, 0, LR_SHARED)
        }
        .map(|handle| HICON(handle.0))
        .unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hIcon: icon,
            hIconSm: icon,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: PCWSTR(class_wide.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }

        let owner = owner_hwnd
            .filter(|&raw| raw != 0)
            .map(|raw| HWND(raw as *mut std::ffi::c_void));
        let (x, y) = owner
            .and_then(|parent| {
                let mut rect = RECT::default();
                unsafe { GetWindowRect(parent, &mut rect) }.ok().map(|()| {
                    let cx = rect.left + ((rect.right - rect.left) - DEFAULT_WIDTH) / 2;
                    let cy = rect.top + ((rect.bottom - rect.top) - DEFAULT_HEIGHT) / 2;
                    (cx.max(0), cy.max(0))
                })
            })
            .unwrap_or((CW_USEDEFAULT, CW_USEDEFAULT));

        let hwnd = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX,
                x,
                y,
                DEFAULT_WIDTH,
                DEFAULT_HEIGHT,
                owner,
                None,
                Some(hinstance.into()),
                None,
            )
        } {
            Ok(hwnd) if !hwnd.is_invalid() => hwnd,
            Ok(_) => {
                return OobCaptureResult::Unavailable(
                    "CreateWindowExW returned an invalid window handle".into(),
                );
            }
            Err(err) => {
                return OobCaptureResult::Unavailable(format!("CreateWindowExW failed: {err}"));
            }
        };

        let outcome = Arc::new(Mutex::new(None));
        // Leaked on purpose: `WM_NCDESTROY` owns the Box and frees
        // it via `free_user_data`. Early-return paths below that
        // `DestroyWindow` before the message loop also go through
        // `WM_NCDESTROY`, so the Box is freed exactly once.
        let user_data: *mut WindowUserData = Box::leak(Box::new(WindowUserData {
            controller: RefCell::new(None),
            outcome: outcome.clone(),
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, user_data as isize);
        }

        let raw_hwnd = hwnd.0 as isize;
        host_handle.set_active(ActiveHost {
            outcome: outcome.clone(),
            close_window: Arc::new(move || {
                let target = HWND(raw_hwnd as *mut std::ffi::c_void);
                let _ = unsafe { PostMessageW(Some(target), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }),
        });

        let timeout_ms = timeout
            .as_millis()
            .clamp(1_000, u32::MAX as u128) as u32;
        unsafe {
            SetTimer(Some(hwnd), TIMER_TIMEOUT_ID, timeout_ms, None);
        }

        // Create WebView2 environment in a writable user-data folder.
        // One folder per capture: a reused profile keeps the previous
        // Chromium GPU process pinned (its VRAM is only reclaimed when
        // the last environment in that profile is destroyed), so a
        // shared folder leaks ~1 GB of GPU memory per sign-in.
        let user_data_dir = std::env::temp_dir().join(format!(
            "flectar-mail-webview2-oob-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let user_data_wide = to_wide(&user_data_dir.to_string_lossy());
        let (env_tx, env_rx) = mpsc::channel::<Result<ICoreWebView2Environment, String>>();
        let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, environment| {
                let payload = result
                    .map_err(|e| format!("WebView2 environment error: {e}"))
                    .and_then(|()| {
                        environment.ok_or_else(|| "WebView2 environment was null".to_owned())
                    });
                let _ = env_tx.send(payload);
                Ok(())
            },
        ));
        if let Err(err) = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(user_data_wide.as_ptr()),
                None,
                &env_handler,
            )
        } {
            let _ = unsafe { DestroyWindow(hwnd) };
            return OobCaptureResult::Unavailable(format!(
                "CreateCoreWebView2EnvironmentWithOptions failed: {err}"
            ));
        }

        let environment = match wait_with_pump(env_rx) {
            Ok(Ok(env)) => env,
            Ok(Err(err)) => {
                let _ = unsafe { DestroyWindow(hwnd) };
                return OobCaptureResult::Unavailable(err);
            }
            Err(err) => {
                let _ = unsafe { DestroyWindow(hwnd) };
                return outcome
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    .unwrap_or_else(|| {
                        OobCaptureResult::Unavailable(format!(
                            "WebView2 environment wait failed: {err}"
                        ))
                    });
            }
        };

        // Create WebView2 controller bound to our owned HWND.
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<Result<ICoreWebView2Controller, String>>();
        let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let payload = result
                    .map_err(|e| format!("WebView2 controller error: {e}"))
                    .and_then(|()| {
                        controller.ok_or_else(|| "WebView2 controller was null".to_owned())
                    });
                let _ = ctrl_tx.send(payload);
                Ok(())
            },
        ));
        if let Err(err) = unsafe { environment.CreateCoreWebView2Controller(hwnd, &ctrl_handler) } {
            let _ = unsafe { DestroyWindow(hwnd) };
            return OobCaptureResult::Unavailable(format!(
                "CreateCoreWebView2Controller failed: {err}"
            ));
        }

        let controller = match wait_with_pump(ctrl_rx) {
            Ok(Ok(ctrl)) => ctrl,
            Ok(Err(err)) => {
                let _ = unsafe { DestroyWindow(hwnd) };
                return OobCaptureResult::Unavailable(err);
            }
            Err(err) => {
                let _ = unsafe { DestroyWindow(hwnd) };
                return outcome
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    .unwrap_or_else(|| {
                        OobCaptureResult::Unavailable(format!(
                            "WebView2 controller wait failed: {err}"
                        ))
                    });
            }
        };

        let webview: ICoreWebView2 = match unsafe { controller.CoreWebView2() } {
            Ok(wv) => wv,
            Err(err) => {
                let _ = unsafe { controller.Close() };
                let _ = unsafe { DestroyWindow(hwnd) };
                return OobCaptureResult::Unavailable(format!("CoreWebView2 failed: {err}"));
            }
        };

        // Capture way (a): NavigationStarting interception of the OOB urn
        // or the expected loopback redirect.
        let expected_state_nav = expected_state.to_owned();
        let expected_redirect_nav = expected_redirect.map(str::to_owned);
        let outcome_nav = outcome.clone();
        let nav_starting_handler = NavigationStartingEventHandler::create(Box::new(
            move |_sender, args| {
                if let Some(args) = args {
                    let mut uri_ptr = PWSTR::null();
                    if unsafe { args.Uri(&mut uri_ptr) }.is_ok() {
                        let uri = take_pwstr(uri_ptr);
                        if let Some(parsed) = parse_embedded_redirect_code(
                            &uri,
                            Some(&expected_state_nav),
                            expected_redirect_nav.as_deref(),
                        ) {
                            let _ = unsafe { args.SetCancel(true) };
                            match parsed {
                                Ok(code) => {
                                    record_outcome(&outcome_nav, OobCaptureResult::Captured(code));
                                }
                                Err(err) => {
                                    let lower = err.to_ascii_lowercase();
                                    let res = if lower.contains("access_denied")
                                        || lower.contains("cancelled")
                                        || lower.contains("canceled")
                                    {
                                        OobCaptureResult::Cancelled
                                    } else {
                                        OobCaptureResult::Unavailable(err)
                                    };
                                    record_outcome(&outcome_nav, res);
                                }
                            }
                            let target = HWND(raw_hwnd as *mut std::ffi::c_void);
                            let _ =
                                unsafe { PostMessageW(Some(target), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                        }
                    }
                }
                Ok(())
            },
        ));
        let mut nav_starting_token = 0i64;
        if let Err(err) =
            unsafe { webview.add_NavigationStarting(&nav_starting_handler, &mut nav_starting_token) }
        {
            let _ = unsafe { controller.Close() };
            let _ = unsafe { DestroyWindow(hwnd) };
            return OobCaptureResult::Unavailable(format!(
                "add_NavigationStarting failed: {err}"
            ));
        }

        // Capture way (b): fallback DOM/text read after NavigationCompleted.
        let expected_state_dom = expected_state.to_owned();
        let outcome_dom = outcome.clone();
        let script_wide = Rc::new(to_wide(DOM_READ_SCRIPT));
        let nav_completed_handler = NavigationCompletedEventHandler::create(Box::new(
            move |sender, _args| {
                if outcome_dom
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some()
                {
                    return Ok(());
                }
                if let Some(webview) = sender {
                    let expected_inner = expected_state_dom.clone();
                    let outcome_inner = outcome_dom.clone();
                    let script_handler = ExecuteScriptCompletedHandler::create(Box::new(
                        move |hr, raw_json| {
                            if hr.is_err() || raw_json.is_empty() || raw_json == "null" {
                                return Ok(());
                            }
                            // ExecuteScript returns a JSON-encoded string literal.
                            let decoded_str = serde_json::from_str::<String>(&raw_json)
                                .unwrap_or(raw_json);
                            if let Ok(snapshot) = serde_json::from_str::<DomSnapshot>(&decoded_str)
                                && let Some(Ok(code)) = parse_oob_dom_payload(
                                    &snapshot.url,
                                    &snapshot.title,
                                    &snapshot.fields,
                                    &snapshot.body,
                                    Some(&expected_inner),
                                )
                            {
                                record_outcome(&outcome_inner, OobCaptureResult::Captured(code));
                                let target = HWND(raw_hwnd as *mut std::ffi::c_void);
                                let _ = unsafe {
                                    PostMessageW(Some(target), WM_CLOSE, WPARAM(0), LPARAM(0))
                                };
                            }
                            Ok(())
                        },
                    ));
                    let _ = unsafe {
                        webview.ExecuteScript(PCWSTR(script_wide.as_ptr()), &script_handler)
                    };
                }
                Ok(())
            },
        ));
        let mut nav_completed_token = 0i64;
        let _ = unsafe {
            webview.add_NavigationCompleted(&nav_completed_handler, &mut nav_completed_token)
        };

        // Size controller to the host client area and show the window.
        let mut rect = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
            let _ = unsafe { controller.SetBounds(rect) };
        }
        let _ = unsafe { controller.SetIsVisible(true) };
        // The creation pumps above can destroy the window already (the user
        // cancelled or the timeout fired while the controller was being
        // created, and the callback message was queued before WM_CLOSE):
        // WM_NCDESTROY then owns and freed `user_data`. Only store the
        // controller while the window still holds it; a dead window gets an
        // explicit `Close()` so Chromium still releases its GPU surfaces.
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != 0 {
            unsafe {
                (*user_data).controller.borrow_mut().replace(controller);
            }
        } else {
            let _ = unsafe { controller.Close() };
        }

        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNORMAL) };
        let _ = unsafe { SetForegroundWindow(hwnd) };

        let auth_url_wide = to_wide(auth_url);
        if let Err(err) = unsafe { webview.Navigate(PCWSTR(auth_url_wide.as_ptr())) } {
            let _ = unsafe { DestroyWindow(hwnd) };
            return OobCaptureResult::Unavailable(format!("WebView2 Navigate failed: {err}"));
        }

        // Standard Win32 STA message loop until WM_QUIT (from WM_DESTROY).
        let mut msg = MSG::default();
        loop {
            let status = unsafe { GetMessageW(&mut msg, None, 0, 0).0 };
            if status <= 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Normal exit is WM_DESTROY (controller `Close()`ed) then
        // WM_NCDESTROY (`user_data` freed). If `GetMessageW` errored
        // out instead, neither ran, so destroy the window now to
        // close the controller and free `user_data` exactly once.
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != 0 {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        // Drop the remaining COM references so Chromium's GPU
        // process can exit: `webview` alone keeps the compositor
        // alive until it is dropped.
        drop(webview);
        drop(environment);
        eprintln!("FLECTAR_WEBVIEW2 gpu_release: controller closed, webview+environment dropped");

        outcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or(OobCaptureResult::Cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_handle_signals_switch_to_browser_and_cancel_once() {
        let handle = EmbeddedOobHostHandle::new();
        assert!(!handle.cancel());
        assert!(!handle.switch_to_browser());

        let outcome = Arc::new(Mutex::new(None));
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closed_clone = closed.clone();
        {
            let mut guard = handle.active.lock().unwrap();
            *guard = Some(ActiveHost {
                outcome: outcome.clone(),
                close_window: Arc::new(move || {
                    closed_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                }),
            });
        }

        assert!(handle.switch_to_browser());
        assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            *outcome.lock().unwrap(),
            Some(OobCaptureResult::SwitchedToBrowser)
        );
        // Second call is a no-op once consumed.
        assert!(!handle.cancel());
    }
}
