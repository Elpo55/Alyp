use crate::{
    host::{Host, Options},
    picker::Location,
    workspace,
};
use alyp_engine::paths::Paths;
use anyhow::{Result, bail};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::time::Duration;
use tauri::{
    Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    webview::{NewWindowResponse, PageLoadEvent},
    window::Color,
};

const OPEN: u8 = 0;
const WAITING: u8 = 1;
const SAVING: u8 = 2;
const CLOSED: u8 = 3;

struct Desktop {
    host: Arc<Host>,
    closing: AtomicU8,
    minimized: AtomicBool,
    maximized: AtomicBool,
    exit_after_calibration: bool,
}

fn emit(window: &WebviewWindow, name: &str, value: Value) {
    let _ = window.eval(format!(
        "window.dispatchEvent(new CustomEvent('alyp:{name}',{{detail:{value}}}))"
    ));
}

#[cfg(windows)]
fn minimize_memory(window: &WebviewWindow, minimized: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW as LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL as NORMAL, ICoreWebView2_19,
    };
    use windows_core::Interface;
    let _ = window.with_webview(move |webview| {
        if let Ok(core) = unsafe { webview.controller().CoreWebView2() }
            && let Ok(view) = core.cast::<ICoreWebView2_19>()
        {
            let _ = unsafe { view.SetMemoryUsageTargetLevel(if minimized { LOW } else { NORMAL }) };
        }
    });
}

impl Desktop {
    fn resized(&self, window: &WebviewWindow) {
        if let Ok(minimized) = window.is_minimized()
            && self.minimized.swap(minimized, Ordering::Relaxed) != minimized
        {
            #[cfg(windows)]
            minimize_memory(window, minimized);
            emit(window, "minimized", minimized.into());
        }
        if let Ok(maximized) = window.is_maximized()
            && self.maximized.swap(maximized, Ordering::Relaxed) != maximized
        {
            emit(window, "maximized", maximized.into());
        }
    }

    fn close(&self, window: &WebviewWindow, value: Option<&Value>, discard: bool) -> Result<Value> {
        if self
            .closing
            .compare_exchange(WAITING, SAVING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(true.into());
        }
        if let Err(error) = self.host.close(value, discard) {
            self.closing.store(OPEN, Ordering::Release);
            return Err(error);
        }
        self.closing.store(CLOSED, Ordering::Release);
        let _ = window.hide();
        window.destroy()?;
        Ok(true.into())
    }

    fn request_close(self: &Arc<Self>, window: &WebviewWindow) {
        if self
            .closing
            .compare_exchange(OPEN, WAITING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        emit(window, "closing", Value::Null);
        let state = self.clone();
        let win = window.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if state.closing.load(Ordering::Acquire) == WAITING {
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(error) = state.close(&win, None, false) {
                        emit(&win, "workspace-error", workspace::message(&error).into());
                    }
                });
            }
        });
    }

    fn request(&self, window: WebviewWindow, cmd: &str, args: Value) -> Result<Value> {
        match cmd {
            #[cfg(feature = "interface-test")]
            "interfaceResult" if testing() => {
                println!("{args}");
                if args["ok"] == true {
                    window.close()?;
                } else {
                    self.host.close(None, true)?;
                    self.closing.store(CLOSED, Ordering::Release);
                    window.destroy()?;
                }
                return Ok(true.into());
            }
            "closeReady" => return self.close(&window, args.get("workspace"), false),
            "discardAndClose" => {
                let _ = self.closing.compare_exchange(
                    OPEN,
                    WAITING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                return self.close(&window, None, true);
            }
            _ => {}
        }
        let mut result = self.host.request(cmd, args)?;
        match cmd {
            "init" => {
                result["minimized"] = window.is_minimized()?.into();
                result["systemLanguages"] = crate::language::preferred().into();
            }
            "calibrate" if self.exit_after_calibration => window.close()?,
            _ => {}
        }
        Ok(result)
    }
}

#[tauri::command]
async fn request(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<Desktop>>,
    cmd: String,
    args: Value,
) -> Result<Value, String> {
    let state = state.inner().clone();
    if cmd == "checkRelease" {
        return Ok(state.host.check_release().await);
    }
    if cmd == "pushPreview" {
        return state
            .host
            .push_preview(args)
            .await
            .map_err(|e| workspace::message(&e));
    }
    tauri::async_runtime::spawn_blocking(move || {
        state
            .request(window, &cmd, args)
            .map_err(|e| workspace::message(&e))
    })
    .await
    .map_err(|_| "The operation stopped unexpectedly.".to_string())?
}

#[tauri::command]
async fn caption(window: WebviewWindow, name: String) -> Result<(), String> {
    let action = || -> Result<()> {
        match name.as_str() {
            "minimize" => window.minimize()?,
            "maximize" if window.is_maximized()? => window.unmaximize()?,
            "maximize" => window.maximize()?,
            "drag" => window.start_dragging()?,
            "close" => window.close()?,
            _ => bail!("Unknown window action"),
        }
        Ok(())
    };
    action().map_err(|e| e.to_string())
}

#[cfg(feature = "interface-test")]
fn testing() -> bool {
    [
        "ALYP_TEST_RENDERER",
        "ALYP_DATA",
        "ALYP_OFFLINE",
        "ALYP_ADB",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_some())
}

fn initial_size() -> (f64, f64) {
    #[cfg(feature = "interface-test")]
    if testing() {
        match std::env::var("ALYP_TEST_SIZE").as_deref() {
            Ok("compact") => return (780., 540.),
            Ok("wide") => return (1650., 950.),
            _ => {}
        }
    }
    (1180., 780.)
}

pub fn run(paths: Paths, mut options: Options) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("alyp-ui")
        .enable_all()
        .build()?;
    tauri::async_runtime::set(runtime.handle().clone());
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![request, caption])
        .setup(move |app| {
            let resolver = app.path();
            for (name, path) in [
                ("Home", resolver.home_dir()),
                ("Desktop", resolver.desktop_dir()),
                ("Documents", resolver.document_dir()),
                ("Downloads", resolver.download_dir()),
            ] {
                if let Ok(path) = path {
                    options.locations.push(Location { name, path });
                }
            }
            let handle = app.handle().clone();
            let webview_storage = paths.history.join("WebView");
            let exit_after_calibration = options.output.is_some();
            let state = Arc::new(Desktop {
                host: Host::new(paths, options, move |message| {
                    if let Some(window) = handle.get_webview_window("main") {
                        emit(&window, "workspace-error", message.into());
                    }
                })?,
                closing: AtomicU8::new(OPEN),
                minimized: AtomicBool::new(false),
                maximized: AtomicBool::new(false),
                exit_after_calibration,
            });
            app.manage(state.clone());
            let (width, height) = initial_size();
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .inner_size(width, height)
                    .min_inner_size(780., 540.)
                    .title("Alyp")
                    .center()
                    .visible(false)
                    .decorations(!cfg!(windows))
                    .disable_drag_drop_handler()
                    .background_color(Color(0, 0, 0, 255))
                    .data_directory(webview_storage)
                    .initialization_script(include_str!("bridge.js"))
                    .on_navigation(|url| {
                        matches!(
                            (url.scheme(), url.host_str()),
                            ("tauri", Some("localhost"))
                                | ("http" | "https", Some("tauri.localhost"))
                        ) && matches!(url.path(), "/" | "/index.html")
                    })
                    .on_new_window(|_, _| NewWindowResponse::Deny)
                    .on_page_load(|win, payload| {
                        if matches!(payload.event(), PageLoadEvent::Finished) {
                            #[cfg(feature = "interface-test")]
                            if testing() {
                                #[cfg(not(windows))]
                                let _ = win.show();
                                let session =
                                    std::env::var("ALYP_TEST_SIZE").as_deref() == Ok("wide");
                                let test = include_str!("../../tests/interface.js");
                                let _ = win.eval(format!("({test})({session})"));
                                return;
                            }
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    })
                    .build()?;
            let win = window.clone();
            window.on_window_event(move |event| match event {
                WindowEvent::CloseRequested { api, .. }
                    if state.closing.load(Ordering::Acquire) != CLOSED =>
                {
                    api.prevent_close();
                    state.request_close(&win);
                }
                WindowEvent::Resized(_) | WindowEvent::Focused(true) => state.resized(&win),
                _ => {}
            });
            Ok(())
        })
        .build(tauri::generate_context!())?
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event
                && let Some(state) = app.try_state::<Arc<Desktop>>()
                && state.closing.load(Ordering::Acquire) != CLOSED
                && let Some(window) = app.get_webview_window("main")
            {
                api.prevent_exit();
                state.request_close(&window);
            }
        });
    Ok(())
}
