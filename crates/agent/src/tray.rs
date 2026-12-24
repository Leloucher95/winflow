//! Winflow icon in the Windows notification area (spec §8): shows that the agent runs or is paused, opens the app,
//! pauses and resumes, quits the agent. Runs on its own thread with a Win32 message loop; the process exits with `main`.

use crate::pause::{pause_label, TrayPause, TRAY_PAUSE};
use crate::power::TRAY_LINK;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};
use winflow_ipc::{Request, Response};

const ICON_PNG: &[u8] = include_bytes!("../../../apps/desktop/src-tauri/icons/32x32.png");
const TOOLTIP: &str = "Winflow — agent actif";
/// Offered lengths of a pause, in minutes; the UI offers the same.
const PAUSES: [(&str, Option<u32>); 5] = [
    ("15 minutes", Some(15)),
    ("30 minutes", Some(30)),
    ("1 heure", Some(60)),
    ("4 heures", Some(240)),
    ("Jusqu'à ce que je reprenne", None),
];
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

/// Asks this very agent, over the same way as the UI.
fn ask(runtime: &Handle, request: Request) {
    runtime.spawn(async move {
        match winflow_ipc::request(&request).await {
            Ok(Response::Error { message }) => tracing::warn!("icône de notification : {message}"),
            Ok(_) => {}
            Err(e) => tracing::warn!("icône de notification : {e}"),
        }
    });
}

/// `grey`: the rules are suspended.
fn load_icon(grey: bool) -> Option<Icon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    if grey {
        for p in rgba.chunks_exact_mut(4) {
            let mean = (u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2])) / 3;
            p[..3].fill(mean as u8);
        }
    }
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// Starts the tray icon thread. Failure only costs the icon: the agent keeps running.
pub fn spawn(shutdown: CancellationToken, runtime: Handle) {
    let spawned = std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            if let Err(e) = run(shutdown, runtime) {
                tracing::warn!("icône de notification indisponible : {e}");
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("icône de notification indisponible : {e}");
    }
}

fn run(shutdown: CancellationToken, runtime: Handle) -> Result<(), Box<dyn std::error::Error>> {
    let open = MenuItem::new("Ouvrir Winflow", true, None);
    let cancel_power = MenuItem::new("Annuler l'action programmée", false, None);
    let quit = MenuItem::new("Quitter l'agent", true, None);
    let pause = Submenu::new("Mettre en pause", true);
    let mut commands = vec![];
    for (label, minutes) in PAUSES {
        let item = MenuItem::new(label, true, None);
        pause.append(&item)?;
        commands.push((item.id().clone(), Request::Pause { minutes }));
    }
    let resume = MenuItem::new("Reprendre maintenant", false, None);
    let process = MenuItem::new(process_label(0), false, None);
    let ignore = MenuItem::new("Ignorer ces fichiers", false, None);
    commands.extend([
        (resume.id().clone(), Request::Resume),
        (process.id().clone(), Request::DecideHeld { process: true }),
        (ignore.id().clone(), Request::DecideHeld { process: false }),
    ]);
    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &PredefinedMenuItem::separator(),
        &pause,
        &resume,
        &process,
        &ignore,
        &PredefinedMenuItem::separator(),
        &cancel_power,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(TOOLTIP);
    if let Some(icon) = load_icon(false) {
        builder = builder.with_icon(icon);
    }
    // Must stay alive (and on this thread) for the icon to stay visible.
    let tray = builder.build()?;

    let (open_id, quit_id, cancel_id) = (
        open.id().clone(),
        quit.id().clone(),
        cancel_power.id().clone(),
    );
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some((_, request)) = commands.iter().find(|(id, _)| *id == event.id) {
            ask(&runtime, request.clone());
        } else if event.id == open_id {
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

    let mut shown = TrayPause::default();
    message_loop(|| {
        cancel_power.set_enabled(TRAY_LINK.pending.load(Ordering::SeqCst));
        let now = TRAY_PAUSE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if now == shown {
            return;
        }
        let label = now
            .pause
            .as_ref()
            .map(|p| pause_label(p, chrono::Local::now()));
        resume.set_enabled(now.pause.is_some());
        process.set_text(process_label(now.held));
        process.set_enabled(now.held > 0);
        ignore.set_enabled(now.held > 0);
        let tooltip = label.map_or(TOOLTIP.into(), |l| format!("Winflow — {l}"));
        if let Err(e) = tray
            .set_tooltip(Some(tooltip))
            .and_then(|()| tray.set_icon(load_icon(now.pause.is_some())))
        {
            tracing::warn!("icône de notification : {e}");
        }
        shown = now;
    });
    Ok(())
}

fn process_label(held: usize) -> String {
    match held {
        0 => "Traiter les fichiers arrivés pendant la pause".into(),
        n => format!("Traiter les fichiers arrivés pendant la pause ({n})"),
    }
}

/// Win32 message pump: the tray icon's hidden window receives its events through it. `refresh` runs at
/// least every 250 ms (the pending-action menu item follows the runner).
fn message_loop(mut refresh: impl FnMut()) {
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
        assert!(super::load_icon(false).is_some());
        assert!(super::load_icon(true).is_some());
    }

    #[test]
    fn desktop_exe_sits_next_to_the_agent() {
        assert_eq!(
            super::desktop_exe_path().file_name().unwrap(),
            "winflow-desktop.exe"
        );
    }
}
