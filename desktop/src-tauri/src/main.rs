#![cfg_attr(windows, windows_subsystem = "windows")]

mod benchmark;
mod cli;
mod host;
mod http;
mod integrations;
mod language;
mod notifications;
mod picker;
mod roster;
mod updates;
mod vault;
mod window;
mod workspace;

#[cfg(windows)]
fn attach_terminal() {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE},
    };
    if matches!(
        std::env::args_os()
            .nth(1)
            .as_deref()
            .and_then(|arg| arg.to_str()),
        None | Some(
            "desktop" | "desktop-service" | "session-worker" | "inference-worker" | "probe"
        )
    ) {
        return;
    }
    unsafe {
        let output = GetStdHandle(STD_OUTPUT_HANDLE);
        if output.is_null() || output == INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(windows)]
fn startup_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
    let title: Vec<_> = "Alyp".encode_utf16().chain([0]).collect();
    let body: Vec<_> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_ICONERROR,
        );
    }
}

#[cfg(target_os = "macos")]
fn startup_error(message: &str) {
    use objc2::{MainThreadMarker, rc::autoreleasepool};
    use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication};
    use objc2_foundation::NSString;

    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    autoreleasepool(|_| {
        let _app = NSApplication::sharedApplication(main);
        let alert = NSAlert::new(main);
        alert.setAlertStyle(NSAlertStyle::Critical);
        alert.setMessageText(&NSString::from_str("Alyp couldn’t open"));
        alert.setInformativeText(&NSString::from_str(message));
        alert.runModal();
    });
}

fn main() {
    #[cfg(windows)]
    attach_terminal();
    if let Err(error) = cli::run() {
        eprintln!("{error:#}");
        #[cfg(any(windows, target_os = "macos"))]
        if std::env::args_os().len() == 1 && std::env::var_os("ALYP_OFFLINE").is_none() {
            startup_error(&format!("{error:#}"));
        }
        std::process::exit(1);
    }
}
