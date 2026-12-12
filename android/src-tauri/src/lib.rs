//! BTest — Android app (Tauri 2) for the MikroTik Bandwidth Test on top of the btest-rs library.
//!
//! The UI (`../ui`, plain HTML/JS) calls the commands below; long-running work lives in
//! [`runner`]. Passwords are encrypted with a key held in the Android Keystore ([`native`]) and
//! never reach the UI again after they were entered, nor any log.

mod csv;
mod model;
mod native;
mod runner;
mod store;

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use model::{
    AppSettings, Profile, ProfileInput, ProfileView, Record, RecordHead, ServerAuth, SettingsView,
    TestSettings,
};
use store::Store;

pub struct AppState {
    store: Store,
    runs: runner::Runs,
    cache_dir: PathBuf,
}

type CmdResult<T> = Result<T, String>;

fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "{:x}{:x}",
        runner::now_ms(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

// ── profiles ────────────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn profiles_list(app: AppHandle) -> CmdResult<Vec<ProfileView>> {
    let st = app.state::<AppState>();
    Ok(st.store.profiles().iter().map(ProfileView::from).collect())
}

#[tauri::command]
async fn profile_save(app: AppHandle, profile: ProfileInput) -> CmdResult<ProfileView> {
    let st = app.state::<AppState>();
    let host = profile.host.trim().to_string();
    if host.is_empty() {
        return Err("Address is required".into());
    }
    if profile.port == 0 {
        return Err("Port must be 1–65535".into());
    }
    let mut all = st.store.profiles();
    let idx = profile
        .id
        .as_ref()
        .and_then(|id| all.iter().position(|p| &p.id == id));
    let mut p = match idx {
        Some(i) => all[i].clone(),
        None => Profile {
            id: new_id(),
            name: String::new(),
            host: String::new(),
            port: 2000,
            user: String::new(),
            secret: None,
        },
    };
    p.name = if profile.name.trim().is_empty() {
        host.clone()
    } else {
        profile.name.trim().to_string()
    };
    p.host = host;
    p.port = profile.port;
    p.user = profile.user.trim().to_string();
    match profile.password {
        None => {}
        Some(pw) if pw.is_empty() => p.secret = None,
        Some(pw) => p.secret = Some(native::encrypt(&pw)?),
    }
    let view = ProfileView::from(&p);
    match idx {
        Some(i) => all[i] = p,
        None => all.push(p),
    }
    st.store.save_profiles(&all)?;
    Ok(view)
}

#[tauri::command]
async fn profile_delete(app: AppHandle, id: String) -> CmdResult<()> {
    let st = app.state::<AppState>();
    let mut all = st.store.profiles();
    all.retain(|p| p.id != id);
    st.store.save_profiles(&all)
}

// ── settings ────────────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn settings_get(app: AppHandle) -> CmdResult<SettingsView> {
    let st = app.state::<AppState>();
    Ok(SettingsView::from(&st.store.settings()))
}

#[tauri::command]
async fn settings_set(
    app: AppHandle,
    test: Option<TestSettings>,
    last_profile: Option<String>,
    theme: Option<String>,
) -> CmdResult<SettingsView> {
    let st = app.state::<AppState>();
    let mut s: AppSettings = st.store.settings();
    if let Some(t) = test {
        s.test = t.sanitized();
    }
    if let Some(p) = last_profile {
        s.last_profile = Some(p);
    }
    if let Some(t) = theme {
        s.theme = Some(if t == "light" { "light".into() } else { "dark".into() });
    }
    st.store.save_settings(&s)?;
    Ok(SettingsView::from(&s))
}

// ── client test ─────────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn test_start(app: AppHandle, profile_id: String, settings: TestSettings) -> CmdResult<u64> {
    runner::start_client(app, profile_id, settings).await
}

#[tauri::command]
async fn test_stop(app: AppHandle) -> CmdResult<bool> {
    Ok(runner::stop_client(&app))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    client_run: Option<u64>,
    server: runner::ServerInfo,
}

#[tauri::command]
async fn status(app: AppHandle) -> CmdResult<Status> {
    Ok(Status {
        client_run: runner::client_running(&app),
        server: runner::server_info(&app),
    })
}

// ── server mode ─────────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn server_start(
    app: AppHandle,
    port: u16,
    auth: ServerAuth,
    user: String,
    password: Option<String>,
) -> CmdResult<runner::ServerInfo> {
    runner::start_server(app, port, auth, user, password).await
}

#[tauri::command]
async fn server_stop(app: AppHandle) -> CmdResult<bool> {
    Ok(runner::stop_server(&app))
}

#[tauri::command]
async fn server_info(app: AppHandle) -> CmdResult<runner::ServerInfo> {
    Ok(runner::server_info(&app))
}

// ── history ─────────────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn history_list(app: AppHandle) -> CmdResult<Vec<RecordHead>> {
    Ok(app.state::<AppState>().store.history())
}

#[tauri::command]
async fn history_get(app: AppHandle, id: String) -> CmdResult<Record> {
    app.state::<AppState>().store.record(&id)
}

#[tauri::command]
async fn history_delete(app: AppHandle, id: String) -> CmdResult<()> {
    app.state::<AppState>().store.delete_record(&id)
}

#[tauri::command]
async fn history_clear(app: AppHandle) -> CmdResult<()> {
    app.state::<AppState>().store.clear_history()
}

/// Writes the CSV (one test, or the whole history when `id` is `None`) into the cache directory
/// and opens the share sheet. Returns the file path.
#[tauri::command]
async fn history_share_csv(app: AppHandle, id: Option<String>) -> CmdResult<String> {
    let st = app.state::<AppState>();
    let (name, body) = match &id {
        Some(id) => {
            let r = st.store.record(id)?;
            let stamp = csv::iso_time(r.started_ms).replace([':', '-'], "");
            (format!("btest-{stamp}.csv"), csv::record_csv(&r))
        }
        None => (
            format!(
                "btest-history-{}.csv",
                csv::iso_time(runner::now_ms()).replace([':', '-'], "")
            ),
            csv::history_csv(&st.store.history()),
        ),
    };
    let dir = st.cache_dir.join("exports");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // keep only the newest exports around
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let path = dir.join(name);
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    let p = path.to_string_lossy().to_string();
    native::share_file(&p, "text/csv", "Share btest results")?;
    Ok(p)
}

// ── Android integration ─────────────────────────────────────────────────────────────────────────

/// Pending launch action from the Quick Settings tile, shortcut or widget ("quick-test"), taken
/// once.
#[tauri::command]
async fn launch_action_take() -> CmdResult<Option<String>> {
    Ok(native::take_launch_action())
}

#[tauri::command]
async fn shortcut_pin() -> CmdResult<bool> {
    native::pin_shortcut()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    btest_rs::cpu::start_sampler();
    btest_rs::csv_output::set_quiet(true);
    tauri::Builder::default()
        .plugin(native::plugin())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            let cache_dir = app.path().app_cache_dir()?;
            let store = Store::new(data)?;
            app.manage(AppState {
                store,
                runs: runner::Runs::default(),
                cache_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            profiles_list,
            profile_save,
            profile_delete,
            settings_get,
            settings_set,
            test_start,
            test_stop,
            status,
            server_start,
            server_stop,
            server_info,
            history_list,
            history_get,
            history_delete,
            history_clear,
            history_share_csv,
            launch_action_take,
            shortcut_pin,
        ])
        .run(tauri::generate_context!())
        .expect("error while running BTest");
}
