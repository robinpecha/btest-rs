//! Bridge to the app's Kotlin plugin (`NativePlugin.kt`): password encryption with a key held in the
//! Android Keystore, the share sheet, launch actions from the Quick Settings tile / shortcuts, the
//! home-screen widget and keep-screen-on. Only Rust calls these; no capability exposes them to the
//! web view. Desktop builds (UI development) get harmless fallbacks.

#[cfg(target_os = "android")]
mod imp {
    use std::sync::OnceLock;

    use serde::de::DeserializeOwned;
    use serde::{Deserialize, Serialize};
    use tauri::plugin::{Builder, PluginHandle, TauriPlugin};

    static PLUGIN: OnceLock<PluginHandle<tauri::Wry>> = OnceLock::new();

    pub fn plugin() -> TauriPlugin<tauri::Wry> {
        Builder::new("btestnative")
            .setup(|_app, api| {
                let h = api.register_android_plugin("io.github.btestrs.app", "NativePlugin")?;
                let _ = PLUGIN.set(h);
                Ok(())
            })
            .build()
    }

    fn call<Req: Serialize, Resp: DeserializeOwned>(cmd: &str, req: Req) -> Result<Resp, String> {
        let h = PLUGIN.get().ok_or("native plugin not ready")?;
        h.run_mobile_plugin(cmd, req).map_err(|e| e.to_string())
    }

    #[derive(Serialize)]
    struct Data<'a> {
        data: &'a str,
    }
    #[derive(Deserialize)]
    struct DataResp {
        data: String,
    }
    #[derive(Deserialize)]
    struct Empty {}

    pub fn encrypt(plain: &str) -> Result<String, String> {
        call::<_, DataResp>("encrypt", Data { data: plain }).map(|r| r.data)
    }

    pub fn decrypt(blob: &str) -> Result<String, String> {
        call::<_, DataResp>("decrypt", Data { data: blob }).map(|r| r.data)
    }

    #[derive(Serialize)]
    struct Share<'a> {
        path: &'a str,
        mime: &'a str,
        title: &'a str,
    }

    pub fn share_file(path: &str, mime: &str, title: &str) -> Result<(), String> {
        call::<_, Empty>("shareFile", Share { path, mime, title }).map(|_| ())
    }

    #[derive(Deserialize)]
    struct Action {
        action: Option<String>,
    }

    pub fn take_launch_action() -> Option<String> {
        call::<_, Action>("takeLaunchAction", serde_json::json!({}))
            .ok()
            .and_then(|a| a.action)
    }

    #[derive(Serialize)]
    struct Widget<'a> {
        title: &'a str,
        line1: &'a str,
        line2: &'a str,
    }

    pub fn update_widget(title: &str, line1: &str, line2: &str) {
        let _ = call::<_, Empty>("updateWidget", Widget { title, line1, line2 });
    }

    pub fn keep_screen_on(on: bool) {
        let _ = call::<_, Empty>("keepScreenOn", serde_json::json!({ "on": on }));
    }

    #[derive(Deserialize)]
    struct Pinned {
        requested: bool,
    }

    pub fn pin_shortcut() -> Result<bool, String> {
        call::<_, Pinned>("pinShortcut", serde_json::json!({})).map(|p| p.requested)
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    pub fn plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
        tauri::plugin::Builder::new("btestnative").build()
    }
    pub fn encrypt(_plain: &str) -> Result<String, String> {
        Err("secure password storage is only available on Android".into())
    }
    pub fn decrypt(_blob: &str) -> Result<String, String> {
        Err("secure password storage is only available on Android".into())
    }
    pub fn share_file(path: &str, _mime: &str, _title: &str) -> Result<(), String> {
        Err(format!("sharing is only available on Android; file saved to {path}"))
    }
    pub fn take_launch_action() -> Option<String> {
        None
    }
    pub fn update_widget(_title: &str, _line1: &str, _line2: &str) {}
    pub fn keep_screen_on(_on: bool) {}
    pub fn pin_shortcut() -> Result<bool, String> {
        Ok(false)
    }
}

pub use imp::*;
