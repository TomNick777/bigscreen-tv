use std::path::PathBuf;
use tauri::WebviewWindow;
use uuid::Uuid;

// The runner checks this capability marker before starting older installed binaries.
const RUN_ID: &str = "BIGSCREEN_ACCEPTANCE_ISOLATED_V1";

pub fn directory() -> Option<PathBuf> {
    let id = Uuid::parse_str(&std::env::var(RUN_ID).ok()?).ok()?;
    Some(std::env::temp_dir().join(format!("bigscreen-acceptance-{id}")))
}

#[tauri::command]
pub fn main_ui_ready(window: WebviewWindow) -> Result<(), String> {
    let Some(dir) = directory() else { return Ok(()) };
    if window.label() != "main" || !window.is_visible().map_err(|e| e.to_string())? {
        return Err("Main window is not visible".into());
    }
    #[cfg(windows)]
    {
        let signal = serde_json::json!({
            "pid": std::process::id(),
            "hwnd": window.hwnd().map_err(|e| e.to_string())?.0 as usize,
            "commit": option_env!("BIGSCREEN_BUILD_COMMIT")
        });
        crate::config::write_json_atomic(&dir.join("ready.json"), &signal)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
