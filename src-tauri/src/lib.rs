mod audio_capture;
mod audio_codec;
mod broadcast;
mod capture;
mod gpu;
mod h264;
mod net;
mod pipeline;
mod profile;
mod quality;
mod relay;
mod rtc;
mod video_encoder;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::UpdaterExt;

use broadcast::{Broadcast, BroadcastEvent, BroadcastInfo};
use quality::StreamSettings;

/// Native notification — the window may be hidden in the tray while
/// broadcasting, where in-app text wouldn't be seen. Best effort.
fn notify(app: &tauri::AppHandle, body: &str) {
    let _ = app.notification().builder().title("Screen Sharing").body(body).show();
}

#[derive(Default)]
struct AppState {
    broadcast: tokio::sync::Mutex<Option<Broadcast>>,
    /// Latest router/internet status of the running broadcast, kept so a
    /// reloaded page can show it again (the event only fires once).
    internet: std::sync::Mutex<Option<net::InternetAccess>>,
}

/// What `current_broadcast` returns: the broadcast plus its last known
/// internet status.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RunningBroadcast {
    #[serde(flatten)]
    info: BroadcastInfo,
    internet: Option<net::InternetAccess>,
}

/// Everything the "Fonte" picker can offer.
#[derive(serde::Serialize)]
struct Sources {
    monitors: Vec<capture::MonitorInfo>,
    windows: Vec<capture::CapturableWindow>,
}

#[tauri::command]
async fn list_sources() -> Result<Sources, String> {
    tauri::async_runtime::spawn_blocking(|| {
        Ok(Sources {
            monitors: capture::list_monitors().map_err(|e| e.to_string())?,
            windows: capture::list_capturable_windows().map_err(|e| e.to_string())?,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_audio_devices() -> Result<Vec<audio_capture::AudioDeviceInfo>, String> {
    tauri::async_runtime::spawn_blocking(audio_capture::list_playback_devices)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// This PC's name, the default for "Seu nome".
#[tauri::command]
fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Starts broadcasting: the pairing code comes back right away;
/// capture/encoding starts by itself when the first viewer connects.
#[tauri::command]
async fn start_broadcast(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    settings: StreamSettings,
    name: String,
    max_viewers: Option<u32>,
) -> Result<BroadcastInfo, String> {
    let mut slot = state.broadcast.lock().await;
    if let Some(old) = slot.take() {
        old.stop().await;
    }
    *state.internet.lock().unwrap() = None;
    let events_app = app.clone();
    let events = std::sync::Arc::new(move |event: BroadcastEvent| on_broadcast_event(&events_app, event));
    let photo = profile::load(&app_data_folder(&app));
    let broadcast = Broadcast::start(settings, name, photo, max_viewers, events).await.map_err(|e| e.to_string())?;
    let info = broadcast.info.clone();
    *slot = Some(broadcast);
    set_tray_live(&app, true);
    Ok(info)
}

/// Fallback folder for the profile photo (see profile.rs).
fn app_data_folder(app: &tauri::AppHandle) -> std::path::PathBuf {
    app.path().app_local_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("Screen Sharing"))
}

/// The saved profile photo (a JPEG `data:` URL), if any.
#[tauri::command]
fn load_profile_photo(app: tauri::AppHandle) -> Option<String> {
    profile::load(&app_data_folder(&app))
}

/// Saves the photo the user cropped in "Foto de perfil".
#[tauri::command]
fn save_profile_photo(app: tauri::AppHandle, photo: String) -> Result<(), String> {
    profile::save(&photo, &app_data_folder(&app))
}

#[tauri::command]
fn remove_profile_photo(app: tauri::AppHandle) -> Result<(), String> {
    profile::remove(&app_data_folder(&app))
}

fn on_broadcast_event(app: &tauri::AppHandle, event: BroadcastEvent) {
    match &event {
        BroadcastEvent::ViewerJoined { name, .. } => notify(app, &format!("{name} entrou na transmissão.")),
        BroadcastEvent::ViewerLeft { name, .. } => notify(app, &format!("{name} saiu da transmissão.")),
        BroadcastEvent::Warning { message } => notify(app, message),
        BroadcastEvent::InternetAccess(access) => {
            *app.state::<AppState>().internet.lock().unwrap() = Some(access.clone());
        }
        BroadcastEvent::Ended { .. } => {
            set_tray_live(app, false);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                // Drop the handle of the broadcast that ended — but never a
                // newer one started in the meantime.
                let state = app.state::<AppState>();
                let mut slot = state.broadcast.lock().await;
                if slot.as_ref().is_some_and(|b| b.is_finished()) {
                    slot.take();
                }
            });
        }
        _ => {}
    }
    let _ = app.emit("broadcast-event", event);
}

#[tauri::command]
async fn apply_broadcast_settings(state: tauri::State<'_, AppState>, settings: StreamSettings) -> Result<(), String> {
    let slot = state.broadcast.lock().await;
    slot.as_ref().ok_or("não está transmitindo")?.apply(settings);
    Ok(())
}

/// The broadcast running right now, if any — so the page can show it again
/// after the interface reloads (the broadcast itself lives here, in Rust,
/// and keeps going).
#[tauri::command]
async fn current_broadcast(state: tauri::State<'_, AppState>) -> Result<Option<RunningBroadcast>, String> {
    let slot = state.broadcast.lock().await;
    Ok(slot.as_ref().filter(|b| !b.is_finished()).map(|b| RunningBroadcast {
        info: b.info.clone(),
        internet: state.internet.lock().unwrap().clone(),
    }))
}

#[tauri::command]
async fn stop_broadcast(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let broadcast = state.broadcast.lock().await.take();
    if let Some(broadcast) = broadcast {
        broadcast.stop().await;
    }
    set_tray_live(&app, false);
    Ok(())
}

/// A newer version published on GitHub Releases (`scripts/release.mjs`
/// puts it there; `plugins.updater` in tauri.conf.json says where to look).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    version: String,
    notes: Option<String>,
}

/// Asks GitHub whether there is a newer version than this one.
#[tauri::command]
async fn check_update(app: tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    let update = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    Ok(update.map(|u| UpdateInfo { version: u.version.clone(), notes: u.body.clone() }))
}

/// Downloads the new version (reporting `update-progress` events), checks
/// its signature against the public key in tauri.conf.json, ends a running
/// broadcast cleanly and runs the installer. On Windows the installer closes
/// this app and opens the new version by itself when it's done.
#[tauri::command]
async fn install_update(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("nenhuma atualização disponível")?;

    let progress = app.clone();
    let mut downloaded: u64 = 0;
    let bytes = update
        .download(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = progress.emit("update-progress", serde_json::json!({ "downloaded": downloaded, "total": total }));
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;

    // Only once the new version is safely on disk: stop the broadcast so
    // viewers are told it ended and the router ports are closed.
    let broadcast = state.broadcast.lock().await.take();
    if let Some(broadcast) = broadcast {
        broadcast.stop().await;
    }
    set_tray_live(&app, false);

    update.install(bytes).map_err(|e| e.to_string())?;
    app.restart();
}

/// Puts the app window itself in (or out of) fullscreen. The player's
/// "Tela cheia" uses the HTML fullscreen API, which inside WebView2 only
/// fills the window's content area (title bar and borders stay); the page
/// calls this whenever it enters/leaves fullscreen so the video really
/// covers the whole monitor.
#[tauri::command]
fn set_window_fullscreen(window: tauri::WebviewWindow, fullscreen: bool) -> Result<(), String> {
    window.set_fullscreen(fullscreen).map_err(|e| e.to_string())
}

#[tauri::command]
fn firewall_status() -> bool {
    net::firewall_rule_exists()
}

/// Shows the Windows administrator prompt to create the firewall rule.
#[tauri::command]
async fn fix_firewall() -> Result<bool, String> {
    net::add_firewall_rule_elevated().map_err(|e| e.to_string())?;
    // netsh runs asynchronously in its own elevated process.
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        if net::firewall_rule_exists() {
            return Ok(true);
        }
    }
    Ok(net::firewall_rule_exists())
}

/// Id the tray icon is built with — needed to look it up again later (via
/// `AppHandle::tray_by_id`) from wherever a broadcast starts/stops, to swap
/// its icon between idle and "live" (see [`set_tray_live`]).
const TRAY_ICON_ID: &str = "main-tray";

/// Badges `icon` with a small solid red circle in the bottom-right corner —
/// drawn directly into the RGBA buffer rather than shipped as a second
/// static asset file, so there's exactly one real icon file to keep in
/// sync with the app's branding. Used for the tray icon while a broadcast
/// is actually live, so closing the main window (see
/// [`setup_tray_and_background_close`]) can never make it easy to forget a
/// transmission is still running in the background.
fn with_live_badge(icon: &tauri::image::Image<'_>) -> tauri::image::Image<'static> {
    let (width, height) = (icon.width(), icon.height());
    let mut rgba = icon.rgba().to_vec();

    let radius = (width.min(height) as f32 * 0.32).max(3.0);
    let (cx, cy) = (width as f32 - radius - 1.0, height as f32 - radius - 1.0);
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            if dx * dx + dy * dy <= radius * radius {
                let i = ((y * width + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[235, 60, 70, 255]); // opaque red
            }
        }
    }

    tauri::image::Image::new_owned(rgba, width, height)
}

/// Swaps the tray icon between idle and "live" (red-badged) — called when
/// a broadcast starts ([`start_broadcast`]) and when it ends. A no-op if
/// the tray icon somehow
/// isn't there (shouldn't happen outside of tests, which don't build one).
fn set_tray_live(app: &tauri::AppHandle, live: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ICON_ID) else { return };
    let Some(default_icon) = app.default_window_icon().cloned() else { return };
    let icon = if live { with_live_badge(&default_icon) } else { default_icon };
    let _ = tray.set_icon(Some(icon));
    let _ = tray.set_tooltip(Some(if live { "Screen Sharing — transmitindo" } else { "Screen Sharing" }));
}

/// Lets the main window be closed without ending whatever's running — a
/// broadcast (or a watch session) has no reason to stop just because
/// nobody's looking at the window right now. Closing the window hides it
/// instead of exiting the process; a tray icon is what brings it back (or
/// actually quits the app) since otherwise there'd be no way to reach it
/// again short of killing the process from Task Manager.
fn setup_tray_and_background_close<R: tauri::Runtime>(
    app: &tauri::App<R>,
) -> Result<(), Box<dyn std::error::Error>> {
    let show_item = MenuItem::with_id(app, "show", "Abrir", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

    fn show_main_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }

    TrayIconBuilder::with_id(TRAY_ICON_ID)
        .icon(app.default_window_icon().cloned().expect("app icon configured in tauri.conf.json"))
        .menu(&menu)
        .tooltip("Screen Sharing")
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } =
                event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    if let Some(window) = app.get_webview_window("main") {
        let window_to_hide = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window_to_hide.hide();
            }
        });
    }

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be first: a second launch just focuses this window (two
        // copies would fight over the media ports and the tray icon).
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .setup(|app| setup_tray_and_background_close(app))
        .invoke_handler(tauri::generate_handler![
            list_sources,
            list_audio_devices,
            computer_name,
            start_broadcast,
            apply_broadcast_settings,
            stop_broadcast,
            current_broadcast,
            set_window_fullscreen,
            firewall_status,
            fix_firewall,
            check_update,
            install_update,
            load_profile_photo,
            save_profile_photo,
            remove_profile_photo,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `current_broadcast` must give the page exactly what it reads after
    /// a reload: `code` at the top level (like `start_broadcast`) and the
    /// last internet status in the same shape as the live event.
    #[test]
    fn running_broadcast_has_the_shape_the_page_reads() {
        let running = RunningBroadcast {
            info: BroadcastInfo { code: "K7PM3QXD".into() },
            internet: Some(net::InternetAccess::Unavailable { reason: "sem UPnP".into() }),
        };
        assert_eq!(
            serde_json::to_value(&running).unwrap(),
            serde_json::json!({"code": "K7PM3QXD", "internet": {"status": "unavailable", "reason": "sem UPnP"}})
        );
        let none = RunningBroadcast { info: BroadcastInfo { code: "K7PM3QXD".into() }, internet: None };
        assert_eq!(serde_json::to_value(&none).unwrap()["internet"], serde_json::Value::Null);
    }
}
