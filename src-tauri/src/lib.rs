mod acceptance;
mod config;
mod gamepad;
mod games;
mod host_engine;
mod libvlc_engine;
mod media_artwork;
mod media_details;
mod media_player;
mod media_scrape;
mod media_server;
mod mobile_remote;
mod nas_media;
mod peer;
mod peer_tls;
mod smb_library;
mod smb_connection;
mod streaming;
mod tailscale;
mod tools_manager;
mod web_viewer;
mod windows_sys;

use config::{load_config_from_disk, ConfigState};
use gamepad::{start_gamepad_loop, GamepadState};
use games::ProcessTracker;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::Manager;
use windows_sys::{restore_environment_on_exit, SystemBackupState};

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

    let start_in_tray = std::env::args().any(|arg| arg == "--tray" || arg == "--minimized")
        || initial_config.launch_mode == "tray";
    let start_host_engine = initial_config.host_enabled;

    builder
        .manage(ConfigState(Mutex::new(initial_config)))
        .manage(SystemBackupState::default())
        .manage(GamepadState::default())
        .manage(ProcessTracker::default())
        .manage(streaming::StreamSession::default())
        .manage(host_engine::HostEngineState::default())
        .manage(web_viewer::WebViewerState::default())
        .manage(mobile_remote::MobileRemote::default())
        .manage(peer::PeerState::new())
        .manage(media_player::MediaPlayerState::new(&config::app_data_dir()))
        .manage(media_scrape::MediaScraper::new(&config::app_data_dir()))
        .setup(move |app| {
            let handle = app.handle().clone();

            let show_item = MenuItem::with_id(app, "tray_show", "打开 BigScreen TV", true, None::<&str>)?;
            let hide_item = MenuItem::with_id(app, "tray_hide", "隐藏到托盘", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(app, "tray_quit", "退出 BigScreen TV", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &hide_item, &separator, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id("main-tray")
                .menu(&menu)
                .tooltip("BigScreen TV")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "tray_show" => windows_sys::show_main_window(app),
                    "tray_hide" => windows_sys::hide_to_tray(app.clone()),
                    "tray_quit" => windows_sys::exit_to_desktop(app.clone()),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        windows_sys::show_main_window(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            let _ = tray_builder.build(app)?;

            if !start_in_tray {
                windows_sys::show_main_window(&handle);
            }

            if acceptance::directory().is_some() {
                if acceptance::streaming_enabled() {
                    peer::start(handle.clone());
                    acceptance::start_streaming_control_server(handle.clone());
                }
                return Ok(());
            }
            let gamepad_state = app.state::<GamepadState>();
            start_gamepad_loop(handle.clone(), &gamepad_state);
            media_scrape::start(handle.clone());
            games::start_process_watcher(handle.clone());
            peer::start(handle.clone());
            if start_host_engine {
                let engine_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let engine = engine_handle.state::<host_engine::HostEngineState>();
                    let _ = engine.ensure_running(&engine_handle).await;
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    if acceptance::directory().is_some() {
                        host_engine::stop_managed_blocking(window.app_handle());
                        windows_sys::exit_to_desktop(window.app_handle().clone());
                        return;
                    }
                    let close_to_tray = window
                        .app_handle()
                        .state::<ConfigState>()
                        .0
                        .lock()
                        .map(|c| c.launch_mode == "tray")
                        .unwrap_or(false);
                    if close_to_tray {
                        api.prevent_close();
                        windows_sys::hide_to_tray(window.app_handle().clone());
                    } else {
                        host_engine::stop_managed_blocking(window.app_handle());
                        media_player::remember_before_exit(window.app_handle());
                        restore_environment_on_exit(window.app_handle());
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            acceptance::main_ui_ready,
            update_channel_configured,
            config::get_config,
            config::save_config,
            mobile_remote::start_mobile_remote,
            mobile_remote::stop_mobile_remote,
            windows_sys::get_displays,
            windows_sys::get_audio_devices,
            windows_sys::switch_to_tv_environment,
            windows_sys::restore_desktop_environment,
            windows_sys::get_master_volume,
            windows_sys::set_master_volume,
            windows_sys::adjust_master_volume,
            windows_sys::exit_to_desktop,
            windows_sys::hide_to_tray,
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
            web_viewer::bili_search,
            web_viewer::open_bilibili_login,
            web_viewer::close_web_viewer,
            games::scan_steam_games,
            games::add_custom_game,
            games::update_custom_game,
            games::remove_custom_game,
            games::toggle_favorite_game,
            games::launch_game,
            games::get_active_app,
            games::terminate_active_app,
            streaming::wake_on_lan,
            streaming::check_host_online,
            streaming::discover_streaming_hosts,
            streaming::fetch_moonlight_apps,
            streaming::pair_moonlight_host,
            streaming::open_moonlight_pairing,
            streaming::launch_moonlight_stream,
            streaming::cancel_stream_attempt,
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
            media_player::media_player_set_rate,
            media_player::media_player_close,
            media_server::fetch_media_segments,
            tools_manager::detect_tools,
            tools_manager::download_tool,
            peer::get_local_peer_info,
            peer::get_tailscale_status,
            peer::update_local_device_name,
            peer::list_peers,
            peer::get_pending_trust_requests,
            peer::request_peer_trust,
            peer::respond_peer_trust,
            peer::remove_trusted_peer,
            peer::sync_peer_config,
            peer::fetch_peer_stream_apps,
            peer::connect_peer_stream,
            host_engine::get_host_engine_status,
            host_engine::submit_manual_streaming_pin,
            host_engine::start_host_engine,
            host_engine::stop_host_engine,
            host_engine::get_host_environment,
            host_engine::set_windows_auto_start,
            host_engine::setup_local_streaming_environment,
            host_engine::install_vigembus_driver,
            host_engine::install_apollo_service_and_vdd,
        ])
        .run(context)
        .expect("error while running BigScreen TV");
}

#[tauri::command]
fn update_channel_configured(app: tauri::AppHandle) -> bool {
    acceptance::directory().is_none() && app.config().plugins.0.contains_key("updater")
}
