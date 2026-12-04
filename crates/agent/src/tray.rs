//! Winflow icon in the Windows notification area (spec §8): shows that the agent runs, opens the app,
//! quits the agent. Runs on its own thread with a Win32 message loop; the process exits with `main`.

use crate::power::TRAY_LINK;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use tokio_util::sync::CancellationToken;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};

const ICON_PNG: &[u8] = include_bytes!("../../../apps/desktop/src-tauri/icons/32x32.png");
const DESKTOP_EXE: &str = "winflow-desktop.exe";

/// The desktop app sits next to the agent, in development (`target/…`) as once installed.
pub fn desktop_exe_path() -> PathBuf {
    std::env::current_exe()
        .unwrap_or_else(|_| PathBuf::from(DESKTOP_EXE))
        .with_file_name(DESKTOP_EXE)
}

fn open_desktop() {
    let exe = desktop_exe_path();
    if let Err(e) = Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        tracing::warn!(exe = %exe.display(), "ouverture de Winflow impossible : {e}");
    }
}

fn load_icon() -> Option<Icon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// Starts the tray icon thread. Failure only costs the icon: the agent keeps running.
pub fn spawn(shutdown: CancellationToken) {
    let spawned = std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            if let Err(e) = run(shutdown) {
                tracing::warn!("icône de notification indisponible : {e}");
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("icône de notification indisponible : {e}");
    }
}

fn run(shutdown: CancellationToken) -> Result<(), Box<dyn std::error::Error>> {
    let open = MenuItem::new("Ouvrir Winflow", true, None);
    let cancel_power = MenuItem::new("Annuler l'action programmée", false, None);
    let quit = MenuItem::new("Quitter l'agent", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &cancel_power,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Winflow — agent actif");
    if let Some(icon) = load_icon() {
        builder = builder.with_icon(icon);
    }
    // Must stay alive (and on this thread) for the icon to stay visible.
    let _tray = builder.build()?;

    let (open_id, quit_id, cancel_id) = (
        open.id().clone(),
        quit.id().clone(),
        cancel_power.id().clone(),
    );
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == open_id {
            open_desktop();
        } else if event.id == cancel_id {
            TRAY_LINK.cancel_requested.store(true, Ordering::SeqCst);
        } else if event.id == quit_id {
            tracing::info!("arrêt demandé depuis l'icône de notification");
            shutdown.cancel();
        }
    }));
    TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } = event
        {
            open_desktop();
        }
    }));
    tracing::info!("icône de notification prête");

    message_loop(|| cancel_power.set_enabled(TRAY_LINK.pending.load(Ordering::SeqCst)));
    Ok(())
}

/// Win32 message pump: the tray icon's hidden window receives its events through it. `refresh` runs at
/// least every 250 ms (the pending-action menu item follows the runner).
fn message_loop(refresh: impl Fn()) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG,
        PM_REMOVE, QS_ALLINPUT, WM_QUIT,
    };
    // SAFETY: standard Win32 message loop on the thread that owns the tray window; `msg` is a
    // zero-initialised plain C struct that PeekMessageW fills in.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        loop {
            refresh();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 250, QS_ALLINPUT);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_icon_decodes() {
        assert!(super::load_icon().is_some());
    }

    #[test]
    fn desktop_exe_sits_next_to_the_agent() {
        assert_eq!(
            super::desktop_exe_path().file_name().unwrap(),
            "winflow-desktop.exe"
        );
    }
}
