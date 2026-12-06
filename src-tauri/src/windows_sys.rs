use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition};

static OVERLAY_VISIBLE: AtomicBool = AtomicBool::new(false);

pub fn is_overlay_visible() -> bool {
    OVERLAY_VISIBLE.load(Ordering::Relaxed)
}

pub(crate) fn sync_overlay_visible(visible: bool) {
    OVERLAY_VISIBLE.store(visible, Ordering::Relaxed);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub name: String,
    pub friendly_name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Default)]
pub struct SystemBackupState {
    pub original_primary_display: Mutex<Option<String>>,
    pub original_audio_device_id: Mutex<Option<String>>,
}

impl SystemBackupState {
    pub(crate) fn capture_if_empty(
        &self,
        primary_display: Option<String>,
        default_audio: Option<String>,
    ) {
        if let Some(mon) = primary_display {
            if let Ok(mut g) = self.original_primary_display.lock() {
                if g.is_none() {
                    *g = Some(mon);
                }
            }
        }
        if let Some(audio) = default_audio {
            if let Ok(mut g) = self.original_audio_device_id.lock() {
                if g.is_none() {
                    *g = Some(audio);
                }
            }
        }
    }

    pub(crate) fn take_backup(&self) -> (Option<String>, Option<String>) {
        let display = self
            .original_primary_display
            .lock()
            .ok()
            .and_then(|mut g| g.take());
        let audio = self
            .original_audio_device_id
            .lock()
            .ok()
            .and_then(|mut g| g.take());
        (display, audio)
    }
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::{GUID, HRESULT, PCWSTR};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW,
        CDS_NORESET, CDS_SET_PRIMARY, CDS_UPDATEREGISTRY, DEVMODEW, DISPLAY_DEVICEW, HDC, HMONITOR,
        MONITORINFOEXW,
    };
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eConsole, eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
        STGM_READ,
    };
    use windows::Win32::System::Power::SetSuspendState;
    use windows::Win32::System::Shutdown::{
        ExitWindowsEx, EWX_POWEROFF, SHTDN_REASON_MAJOR_APPLICATION,
    };

    fn utf16_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .to_string()
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<DisplayInfo>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo).as_bool() {
            let name = utf16_to_string(&info.szDevice);
            let mut dev = DISPLAY_DEVICEW::default();
            dev.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            let mut friendly = name.clone();
            if EnumDisplayDevicesW(PCWSTR(info.szDevice.as_ptr()), 0, &mut dev, 0).as_bool() {
                let s = utf16_to_string(&dev.DeviceString);
                if !s.is_empty() {
                    friendly = s;
                }
            }
            let r = info.monitorInfo.rcMonitor;
            list.push(DisplayInfo {
                name,
                friendly_name: friendly,
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
                is_primary: (info.monitorInfo.dwFlags & 1) != 0,
            });
        }
        BOOL(1)
    }

    pub fn list_displays() -> Vec<DisplayInfo> {
        let mut list: Vec<DisplayInfo> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_monitor_cb),
                LPARAM(&mut list as *mut _ as isize),
            );
        }
        list
    }

    pub fn set_primary_display(target_name: &str) -> Result<(), String> {
        let displays = list_displays();
        let target = displays
            .iter()
            .find(|d| d.name == target_name)
            .ok_or_else(|| format!("Monitor not found: {target_name}"))?;

        if target.is_primary {
            return Ok(());
        }

        let offset_x = target.x;
        let offset_y = target.y;

        unsafe {
            for d in &displays {
                let wide_name: Vec<u16> = d.name.encode_utf16().chain(Some(0)).collect();
                let mut dm = DEVMODEW::default();
                dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
                dm.dmFields = windows::Win32::Graphics::Gdi::DM_POSITION;
                dm.Anonymous1.Anonymous2.dmPosition.x = d.x - offset_x;
                dm.Anonymous1.Anonymous2.dmPosition.y = d.y - offset_y;

                let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
                if d.name == target_name {
                    flags |= CDS_SET_PRIMARY;
                }
                let res = ChangeDisplaySettingsExW(
                    PCWSTR(wide_name.as_ptr()),
                    Some(&dm),
                    None,
                    flags,
                    None,
                );
                if res.0 != 0 {
                    return Err(format!("Could not stage display {} (code {})", d.name, res.0));
                }
            }
            let res = ChangeDisplaySettingsExW(None, None, None, Default::default(), None);
            if res.0 != 0 {
                return Err(format!("ChangeDisplaySettingsExW failed with code {}", res.0));
            }
        }
        Ok(())
    }

    fn init_com() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    pub fn list_audio_devices() -> Vec<AudioDeviceInfo> {
        init_com();
        let mut devices = Vec::new();
        unsafe {
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return devices;
            };

            let default_id = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .ok()
                .and_then(|d| d.GetId().ok())
                .map(|pw| {
                    let s = pw.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pw.0 as _));
                    s
                });

            let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
                return devices;
            };
            let count = collection.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(dev) = collection.Item(i) {
                    let id = match dev.GetId() {
                        Ok(pw) => {
                            let s = pw.to_string().unwrap_or_default();
                            CoTaskMemFree(Some(pw.0 as _));
                            s
                        }
                        Err(_) => continue,
                    };
                    let mut name = id.clone();
                    if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                        if let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) {
                            let s = prop.to_string();
                            if !s.is_empty() {
                                name = s;
                            }
                        }
                    }
                    devices.push(AudioDeviceInfo {
                        is_default: default_id.as_deref() == Some(id.as_str()),
                        id,
                        name,
                    });
                }
            }
        }
        devices
    }

    // Undocumented Windows IPolicyConfig COM interface for switching default audio device
    #[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn get_mix_format(&self) -> HRESULT;
        fn get_device_format(&self) -> HRESULT;
        fn reset_device_format(&self) -> HRESULT;
        fn set_device_format(&self) -> HRESULT;
        fn get_processing_period(&self) -> HRESULT;
        fn set_processing_period(&self) -> HRESULT;
        fn get_share_mode(&self) -> HRESULT;
        fn set_share_mode(&self) -> HRESULT;
        fn get_property_value(&self) -> HRESULT;
        fn set_property_value(&self) -> HRESULT;
        fn set_default_endpoint(&self, wsz_device_id: PCWSTR, role: i32) -> HRESULT;
        fn set_endpoint_visibility(&self) -> HRESULT;
    }

    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    pub fn set_default_audio_device(device_id: &str) -> Result<(), String> {
        init_com();
        unsafe {
            let policy: IPolicyConfig =
                CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)
                    .map_err(|e| format!("IPolicyConfig unavailable: {e}"))?;
            let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
            for role in [eConsole.0, eMultimedia.0] {
                let hr = policy.set_default_endpoint(PCWSTR(wide.as_ptr()), role);
                if hr.is_err() {
                    return Err(format!("SetDefaultEndpoint failed: {:?}", hr));
                }
            }
        }
        Ok(())
    }

    pub fn get_master_volume() -> Result<f32, String> {
        init_com();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|e| e.to_string())?;
            let vol: IAudioEndpointVolume = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| e.to_string())?;
            vol.GetMasterVolumeLevelScalar().map_err(|e| e.to_string())
        }
    }

    pub fn set_master_volume(level: f32) -> Result<(), String> {
        init_com();
        let clamped = level.clamp(0.0, 1.0);
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|e| e.to_string())?;
            let vol: IAudioEndpointVolume = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| e.to_string())?;
            vol.SetMasterVolumeLevelScalar(clamped, std::ptr::null())
                .map_err(|e| e.to_string())
        }
    }

    pub fn sleep_system() -> Result<(), String> {
        unsafe {
            let ok = SetSuspendState(false, false, false);
            if !ok.as_bool() {
                return Err("SetSuspendState failed".to_string());
            }
        }
        Ok(())
    }

    pub fn shutdown_system() -> Result<(), String> {
        enable_shutdown_privilege();
        let exit_res = unsafe {
            ExitWindowsEx(EWX_POWEROFF, SHTDN_REASON_MAJOR_APPLICATION).map_err(|e| e.to_string())
        };
        if exit_res.is_ok() {
            return Ok(());
        }
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let status = std::process::Command::new("shutdown")
            .args(["/s", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("关机失败：{e}"))?;
        if status.success() {
            Ok(())
        } else {
            exit_res
        }
    }

    fn enable_shutdown_privilege() {
        use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
        use windows::Win32::System::Threading::GetCurrentProcess;

        const TOKEN_ADJUST_PRIVILEGES: u32 = 0x0020;
        const TOKEN_QUERY: u32 = 0x0008;
        const SE_PRIVILEGE_ENABLED: u32 = 0x0000_0002;

        #[repr(C)]
        struct LuidAndAttributes {
            luid: LUID,
            attributes: u32,
        }

        #[repr(C)]
        struct TokenPrivileges {
            privilege_count: u32,
            privileges: [LuidAndAttributes; 1],
        }

        #[link(name = "advapi32")]
        extern "system" {
            fn OpenProcessToken(
                process_handle: HANDLE,
                desired_access: u32,
                token_handle: *mut HANDLE,
            ) -> i32;
            fn LookupPrivilegeValueW(
                lp_system_name: PCWSTR,
                lp_name: PCWSTR,
                lp_luid: *mut LUID,
            ) -> i32;
            fn AdjustTokenPrivileges(
                token_handle: HANDLE,
                disable_all_privileges: i32,
                new_state: *const TokenPrivileges,
                buffer_length: u32,
                previous_state: *mut TokenPrivileges,
                return_length: *mut u32,
            ) -> i32;
        }

        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            ) == 0
            {
                return;
            }
            let name: Vec<u16> = "SeShutdownPrivilege\0".encode_utf16().collect();
            let mut luid = LUID::default();
            if LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(name.as_ptr()), &mut luid) != 0 {
                let tp = TokenPrivileges {
                    privilege_count: 1,
                    privileges: [LuidAndAttributes {
                        luid,
                        attributes: SE_PRIVILEGE_ENABLED,
                    }],
                };
                let _ = AdjustTokenPrivileges(
                    token,
                    0,
                    &tp,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            }
            let _ = CloseHandle(token);
        }
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::*;
    pub fn list_displays() -> Vec<DisplayInfo> {
        vec![]
    }
    pub fn set_primary_display(_: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn list_audio_devices() -> Vec<AudioDeviceInfo> {
        vec![]
    }
    pub fn set_default_audio_device(_: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn get_master_volume() -> Result<f32, String> {
        Ok(0.5)
    }
    pub fn set_master_volume(_: f32) -> Result<(), String> {
        Ok(())
    }
    pub fn sleep_system() -> Result<(), String> {
        Ok(())
    }
    pub fn shutdown_system() -> Result<(), String> {
        Ok(())
    }
}

pub fn move_window_to_monitor(
    app: &AppHandle,
    label: &str,
    monitor_name: Option<&str>,
) -> Result<(), String> {
    let displays = win_impl::list_displays();
    let target = monitor_name
        .and_then(|name| displays.iter().find(|d| d.name == name))
        .or_else(|| displays.iter().find(|d| d.is_primary))
        .or_else(|| displays.first());

    let (Some(win), Some(mon)) = (app.get_webview_window(label), target) else {
        return Ok(());
    };
    win.set_fullscreen_on_monitor(PhysicalPosition::new(
        f64::from(mon.x) + f64::from(mon.width) / 2.0,
        f64::from(mon.y) + f64::from(mon.height) / 2.0,
    ))
    .map_err(|err| err.to_string())
}

fn capture_desktop_backup_if_empty(app: &AppHandle) {
    let backup = app.state::<SystemBackupState>();
    let needs_display = backup
        .original_primary_display
        .lock()
        .map(|g| g.is_none())
        .unwrap_or(false);
    let needs_audio = backup
        .original_audio_device_id
        .lock()
        .map(|g| g.is_none())
        .unwrap_or(false);
    if !needs_display && !needs_audio {
        return;
    }
    let orig_display = if needs_display {
        win_impl::list_displays()
            .into_iter()
            .find(|d| d.is_primary)
            .map(|d| d.name)
    } else {
        None
    };
    let orig_audio = if needs_audio {
        win_impl::list_audio_devices()
            .into_iter()
            .find(|a| a.is_default)
            .map(|a| a.id)
    } else {
        None
    };
    backup.capture_if_empty(orig_display, orig_audio);
}

pub fn apply_tv_environment_on_startup(app: &AppHandle) {
    if crate::acceptance::directory().is_some() {
        return;
    }
    let cfg_state = app.state::<crate::config::ConfigState>();
    let cfg = cfg_state.0.lock().map(|g| g.clone()).unwrap_or_default();

    capture_desktop_backup_if_empty(app);

    if cfg.display_settings.auto_switch_on_launch {
        if let Some(ref tv_mon) = cfg.display_settings.tv_monitor_name {
            let _ = win_impl::set_primary_display(tv_mon);
            let _ = move_window_to_monitor(app, "main", Some(tv_mon));
            let _ = move_window_to_monitor(app, "overlay", Some(tv_mon));
        }
        if let Some(ref tv_audio) = cfg.display_settings.tv_audio_device_id {
            let _ = win_impl::set_default_audio_device(tv_audio);
        }
    }
}

fn restore_environment_now(app: &AppHandle) -> Result<(), String> {
    if crate::acceptance::directory().is_some() {
        return Ok(());
    }
    let backup = app.state::<SystemBackupState>();
    let (orig_mon, orig_audio) = backup.take_backup();
    let mut errors = Vec::new();
    if let Some(orig_mon) = orig_mon {
        if let Err(err) = win_impl::set_primary_display(&orig_mon) {
            errors.push(err);
        }
    }
    if let Some(orig_audio) = orig_audio {
        if let Err(err) = win_impl::set_default_audio_device(&orig_audio) {
            errors.push(err);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

pub fn restore_environment_on_exit(app: &AppHandle) {
    if crate::acceptance::directory().is_some() {
        return;
    }
    let cfg_state = app.state::<crate::config::ConfigState>();
    let should_restore = cfg_state
        .0
        .lock()
        .map(|g| g.display_settings.restore_on_exit)
        .unwrap_or(true);

    if !should_restore {
        return;
    }
    let _ = restore_environment_now(app);
}

#[tauri::command]
pub fn get_displays() -> Vec<DisplayInfo> {
    win_impl::list_displays()
}

#[tauri::command]
pub fn get_audio_devices() -> Vec<AudioDeviceInfo> {
    win_impl::list_audio_devices()
}

#[tauri::command]
pub fn switch_to_tv_environment(
    app: AppHandle,
    monitor_name: Option<String>,
    audio_device_id: Option<String>,
) -> Result<(), String> {
    capture_desktop_backup_if_empty(&app);
    if let Some(ref mon) = monitor_name {
        win_impl::set_primary_display(mon)?;
        move_window_to_monitor(&app, "main", Some(mon))?;
        move_window_to_monitor(&app, "overlay", Some(mon))?;
    }
    if let Some(ref audio) = audio_device_id {
        win_impl::set_default_audio_device(audio)?;
    }
    Ok(())
}

#[tauri::command]
pub fn restore_desktop_environment(app: AppHandle) -> Result<(), String> {
    restore_environment_now(&app)
}

#[tauri::command]
pub fn get_master_volume() -> Result<f32, String> {
    win_impl::get_master_volume()
}

#[tauri::command]
pub fn set_master_volume(level: f32) -> Result<(), String> {
    win_impl::set_master_volume(level)
}

#[tauri::command]
pub fn adjust_master_volume(delta: f32) -> Result<(), String> {
    let current = win_impl::get_master_volume()?;
    win_impl::set_master_volume((current + delta).clamp(0.0, 1.0))
}

#[tauri::command]
pub fn exit_to_desktop(app: AppHandle) {
    crate::host_engine::stop_managed_blocking(&app);
    crate::media_player::remember_before_exit(&app);
    restore_environment_on_exit(&app);
    app.exit(0);
}

pub fn show_main_window(app: &AppHandle) {
    apply_tv_environment_on_startup(app);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
}

#[tauri::command]
pub fn hide_to_tray(app: AppHandle) {
    OVERLAY_VISIBLE.store(false, Ordering::Relaxed);
    let _ = app.emit_to("overlay", "overlay:visibility", false);
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
    crate::mobile_remote::stop_if_active(&app);
    crate::media_player::close_for_tray(&app);
    crate::web_viewer::close_if_open(&app);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
    }
    restore_environment_on_exit(&app);
}

#[tauri::command]
pub fn system_sleep(app: AppHandle) -> Result<(), String> {
    crate::media_player::remember_before_exit(&app);
    restore_environment_on_exit(&app);
    win_impl::sleep_system()
}

#[tauri::command]
pub fn system_shutdown(app: AppHandle) -> Result<(), String> {
    crate::host_engine::stop_managed_blocking(&app);
    crate::media_player::remember_before_exit(&app);
    restore_environment_on_exit(&app);
    win_impl::shutdown_system()
}

#[tauri::command]
pub fn toggle_overlay(app: AppHandle, show: Option<bool>) -> Result<bool, String> {
    let overlay = app
        .get_webview_window("overlay")
        .ok_or_else(|| "Overlay window not found".to_string())?;
    let currently_visible = overlay.is_visible().unwrap_or(false);
    let next_visible = show.unwrap_or(!currently_visible);

    if next_visible {
        let cfg = app
            .state::<crate::config::ConfigState>()
            .0
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        move_window_to_monitor(
            &app,
            "overlay",
            cfg.display_settings.tv_monitor_name.as_deref(),
        )?;
        let _ = overlay.show();
        let _ = overlay.set_always_on_top(true);
        let _ = overlay.set_focus();
    } else {
        let _ = overlay.hide();
        if let Some(wv) = app.get_webview("web-viewer") {
            let _ = wv.set_focus();
        } else if let Some(main) = app.get_webview_window("main") {
            let _ = main.set_focus();
        }
    }
    OVERLAY_VISIBLE.store(next_visible, Ordering::Relaxed);
    let _ = app.emit_to("overlay", "overlay:visibility", next_visible);
    Ok(next_visible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_state_captures_once_and_clears_after_restore() {
        let backup = SystemBackupState::default();
        backup.capture_if_empty(Some("DISPLAY1".into()), Some("audio-desktop".into()));
        // Repeated show_main_window while already on TV must not overwrite desktop backup
        backup.capture_if_empty(Some("DISPLAY2".into()), Some("audio-tv".into()));

        assert_eq!(
            backup.take_backup(),
            (Some("DISPLAY1".into()), Some("audio-desktop".into()))
        );
        // After restore, slots are empty and ready to capture fresh state
        assert_eq!(backup.take_backup(), (None, None));
        backup.capture_if_empty(Some("DISPLAY3".into()), Some("audio-new".into()));
        assert_eq!(
            backup.take_backup(),
            (Some("DISPLAY3".into()), Some("audio-new".into()))
        );
    }
}
