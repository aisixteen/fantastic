//! AISIXTEEN FANTASTIC, the desktop app: a thin Tauri 2 shell, one window on a
//! canvas. It runs the chosen folder's canvas kernel IN ITS OWN PROCESS (linked from
//! the fantastic crates; no subprocess, no CLI), its web on the loopback at a port the app
//! picks, and the window opens that canvas's URL. Wiring only — no agentic logic lives here.
//!
//! ```text
//!   args · runtime
//!   └─ Tauri: setup (window, backdrop, SIGTERM, menu, the canvas to open) · run(on_event)
//!      └─ on exit: the kernel's orderly stop
//! ```
//!
//! ```text
//!   args      argv → {fullscreen, target}
//!   open      a folder's paths and canvas URL, a URL target
//!   ports     each folder's port, the app's pick, kept in its data folder
//!   kernel    the folder's kernel in this process: serve, stop
//!   intents   what the user opens → the window's canvas; the folder dialog
//!   shell     the shell's state and its warnings
//!   menu      the menu spec → native menus; a click → its intent
//!   flag      the `__FANTASTIC_SHELL__` initialization script
//!   page      which top-level URLs the window may show
//!   fatal     the one failure path
//!   sys       every platform call
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod args;
mod fatal;
mod flag;
mod intents;
mod kernel;
mod menu;
mod open;
mod page;
mod ports;
mod shell;
mod sys;

use std::process::ExitCode;
use std::sync::Arc;

use tauri::{
    App, AppHandle, DragDropEvent, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

use crate::args::Args;
use crate::fatal::fatal;
use crate::shell::Shell;
use crate::sys::Backdrop;

fn main() -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => return die(1, &format!("the current directory: {e}")),
    };
    let args = match args::parse(std::env::args_os().skip(1), &cwd) {
        Ok(a) => a,
        Err(e) => return die(2, &e),
    };
    // THE RUNTIME, shared with Tauri before anything else; alive for all of `main`.
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return die(1, &format!("the runtime: {e}")),
    };
    tauri::async_runtime::set(rt.handle().clone());

    let backdrop = sys::backdrop();
    let built = tauri::Builder::default()
        .manage(Arc::new(Shell::new(args.fullscreen)))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            setup(app, args, backdrop);
            Ok(())
        })
        .build(tauri::generate_context!());
    match built {
        Ok(app) => app.run(on_event),
        Err(e) => return die(1, &format!("tauri: {e}")),
    }
    drop(rt);
    ExitCode::SUCCESS
}

fn die(code: u8, text: &str) -> ExitCode {
    eprintln!("fantastic-app: {text}");
    ExitCode::from(code)
}

/// On the main thread: the window and its backdrop, SIGTERM, the menu, then
/// the canvas: the argument's, or (with none, outside fullscreen mode) a folder
/// the user picks; a cancel with no canvas shown quits. A folder's kernel boots
/// on the runtime, off the main thread.
fn setup(app: &mut App, args: Args, backdrop: Backdrop) {
    let handle = app.handle().clone();
    if let Err(e) = window(&handle, &args, backdrop) {
        fatal(&handle, &e);
        return;
    }
    sys::on_terminate(&handle);
    if !args.fullscreen {
        if let Err(e) = menu::apply(&handle) {
            fatal(&handle, &e);
            return;
        }
    }
    eprintln!("fantastic-app: the backdrop: {}", backdrop.name());
    match args.target {
        Some(target) => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = intents::open(&handle, &target).await {
                    fatal(&handle, &e);
                }
            });
        }
        None if args.fullscreen => fatal(&handle, "nothing to open: give a folder or a canvas URL"),
        None => {
            tauri::async_runtime::spawn(async move {
                match intents::ask_folder(&handle).await {
                    // cancelled, and nothing else opened meanwhile (a Dock drop)
                    Ok(None) if shell::shell(&handle).canvases().is_empty() => handle.exit(0),
                    Ok(None) => {}
                    Ok(Some(folder)) => {
                        if let Err(e) = intents::open(&handle, &open::Target::Folder(folder)).await
                        {
                            fatal(&handle, &e);
                        }
                    }
                    Err(e) => fatal(&handle, &e),
                }
            });
        }
    }
}

/// The one window, on the boot page until the canvas shows.
fn window(app: &AppHandle, args: &Args, backdrop: Backdrop) -> Result<(), String> {
    let shell = shell::shell(app);
    let mut b = WebviewWindowBuilder::new(app, shell::WINDOW, WebviewUrl::App("index.html".into()))
        .title(shell::TITLE)
        .inner_size(1280.0, 800.0)
        .min_inner_size(720.0, 480.0)
        .transparent(backdrop != Backdrop::None)
        .initialization_script_for_all_frames(flag::script(sys::OS, sys::WEBVIEW, backdrop.flag()))
        .on_navigation(move |url| page::allowed(url, &shell.canvases()));
    // ONE glass token set: a native material is always the dark one, whatever the OS
    // appearance (a light look is the light skin, which the page paints itself).
    if backdrop != Backdrop::None {
        b = b.theme(Some(tauri::Theme::Dark));
    }
    if let Some([r, g, bl]) = backdrop.window_color() {
        b = b.background_color(tauri::window::Color(r, g, bl, 255));
    }
    if args.fullscreen {
        b = b.fullscreen(true).decorations(false);
    } else {
        b = sys::style(b);
    }
    let w = b.build().map_err(|e| format!("the window: {e}"))?;
    sys::apply_backdrop(&w, backdrop)
}

fn on_event(app: &AppHandle, event: RunEvent) {
    for opened in sys::opened_paths(&event) {
        match opened {
            Ok(p) => intents::open_paths(app, vec![p]),
            Err(e) => shell::warn(app, &e),
        }
    }
    match &event {
        RunEvent::MenuEvent(e) => menu::clicked(app, e.id().as_ref()),
        // THE QUIT (SIGTERM, the last window closed, a failure): the kernel's orderly
        // stop, before the process ends.
        RunEvent::Exit => tauri::async_runtime::block_on(intents::close(app)),
        RunEvent::WindowEvent {
            event: WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }),
            ..
        } => intents::open_paths(app, paths.clone()),
        _ => {}
    }
}
