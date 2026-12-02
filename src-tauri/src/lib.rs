mod config;
mod gamepad;
mod games;
mod libvlc_engine;
mod media_artwork;
mod media_details;
mod media_player;
mod media_scrape;
mod media_server;
mod mobile_settings;
mod nas_media;
mod smb_library;
mod streaming;
mod tools_manager;
mod web_viewer;
mod windows_sys;

use config::{load_config_from_disk, ConfigState};
use gamepad::{start_gamepad_loop, GamepadState};
use games::ProcessTracker;
use std::sync::Mutex;
use tauri::Manager;
use windows_sys::{apply_tv_environment_on_startup, restore_environment_on_exit, SystemBackupState};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let initial_config = match load_config_from_disk() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}");
            #[cfg(windows)]
            unsafe {
                use windows::core::{w, HSTRING};
                use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
                let _ = MessageBoxW(None, &HSTRING::from(error), w!("BigScreen TV"), MB_ICONERROR | MB_OK);
            }
            return;
        }
    };
    let context = tauri::generate_context!();
    let mut builder = tauri::Builder::default();
    if context.config().plugins.0.contains_key("updater") {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }

    builder
        .manage(ConfigState(Mutex::new(initial_config)))
        .manage(SystemBackupState::default())
        .manage(GamepadState::default())
        .manage(ProcessTracker::default())
        .manage(streaming::StreamSession::default())
        .manage(web_viewer::WebViewerState::default())
        .manage(mobile_settings::MobileSettings::default())
        .manage(media_player::MediaPlayerState::new(&config::app_data_dir()))
        .manage(media_scrape::MediaScraper::new(&config::app_data_dir()))
        .setup(|app| {
            let handle = app.handle().clone();
            apply_tv_environment_on_startup(&handle);
            let gamepad_state = app.state::<GamepadState>();
            start_gamepad_loop(handle.clone(), &gamepad_state);
            media_scrape::start(handle.clone());
            games::start_process_watcher(handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { .. } = event {
                    media_player::remember_before_exit(window.app_handle());
                    restore_environment_on_exit(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            update_channel_configured,
            config::get_config,
            config::save_config,
            mobile_settings::start_mobile_settings,
            mobile_settings::stop_mobile_settings,
            windows_sys::get_displays,
            windows_sys::get_audio_devices,
            windows_sys::switch_to_tv_environment,
            windows_sys::restore_desktop_environment,
            windows_sys::get_master_volume,
            windows_sys::set_master_volume,
            windows_sys::adjust_master_volume,
            windows_sys::exit_to_desktop,
            windows_sys::system_sleep,
            windows_sys::system_shutdown,
            windows_sys::toggle_overlay,
            gamepad::set_input_mode,
            gamepad::get_gamepad_count,
            gamepad::send_unicode_text,
            gamepad::send_special_key,
            gamepad::commit_virtual_keyboard_text,
            web_viewer::open_bilibili,
            web_viewer::bilibili_feed,
            web_viewer::open_bilibili_login,
            web_viewer::close_web_viewer,
            games::scan_steam_games,
            games::add_custom_game,
            games::remove_custom_game,
            games::launch_game,
            games::get_active_app,
            games::terminate_active_app,
            streaming::wake_on_lan,
            streaming::check_host_online,
            streaming::discover_streaming_hosts,
            streaming::fetch_moonlight_apps,
            streaming::pair_moonlight_host,
            streaming::launch_moonlight_stream,
            media_server::fetch_media_items,
            media_server::fetch_media_details,
            media_details::fetch_file_details,
            media_details::search_manual_media,
            media_details::apply_manual_media_match,
            media_details::fetch_file_episodes,
            media_scrape::media_scrape_progress,
            smb_library::fetch_smb_media,
            media_artwork::lookup_media_poster,
            smb_library::media_frame,
            smb_library::probe_file_video,
            nas_media::browse_network_share,
            media_player::media_watch_progress,
            media_player::media_player_open,
            media_player::media_player_resize,
            media_player::media_player_status,
            media_player::media_player_options,
            media_player::media_player_select_track,
            media_player::media_player_control,
            media_player::media_player_close,
            media_server::fetch_media_segments,
            tools_manager::detect_tools,
            tools_manager::download_tool,
        ])
        .run(context)
        .expect("error while running BigScreen TV");
}

#[tauri::command]
fn update_channel_configured(app: tauri::AppHandle) -> bool {
    app.config().plugins.0.contains_key("updater")
}
