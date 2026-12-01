use gilrs::{Axis, Button, EventType, Gilrs};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    UiNav,
    VirtualMouse,
    BiliPlayer,
    MpvPlayer,
}

pub struct GamepadState {
    pub mode: Arc<Mutex<InputMode>>,
    pub connected_count: Arc<Mutex<usize>>,
}

impl Default for GamepadState {
    fn default() -> Self {
        Self {
            mode: Arc::new(Mutex::new(InputMode::UiNav)),
            connected_count: Arc::new(Mutex::new(0)),
        }
    }
}

#[cfg(windows)]
mod input_sim {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_ESCAPE, VK_F, VK_LEFT,
        VK_MENU, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
    };

    pub fn mouse_move(dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        unsafe {
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx,
                        dy,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    pub fn mouse_left_click() {
        unsafe {
            let down = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_LEFTDOWN,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let up = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_LEFTUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32);
        }
    }

    pub fn mouse_wheel(delta: i32) {
        if delta == 0 {
            return;
        }
        unsafe {
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: delta as u32,
                        dwFlags: MOUSEEVENTF_WHEEL,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    pub fn send_vk(vk: VIRTUAL_KEY) {
        unsafe {
            let down = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: Default::default(),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let up = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32);
        }
    }

    pub fn send_alt_left() {
        unsafe {
            let alt_down = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        wScan: 0,
                        dwFlags: Default::default(),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let left_down = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_LEFT,
                        wScan: 0,
                        dwFlags: Default::default(),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let left_up = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_LEFT,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let alt_up = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(
                &[alt_down, left_down, left_up, alt_up],
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }

    pub fn send_unicode_str(text: &str) {
        unsafe {
            let mut inputs = Vec::new();
            for unit in text.encode_utf16() {
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
            if !inputs.is_empty() {
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
            }
        }
    }

    pub fn send_named_key(key: &str) {
        match key {
            "up" => send_vk(VK_UP),
            "down" => send_vk(VK_DOWN),
            "left" => send_vk(VK_LEFT),
            "right" => send_vk(VK_RIGHT),
            "enter" => send_vk(VK_RETURN),
            "escape" => send_vk(VK_ESCAPE),
            "backspace" => send_vk(VK_BACK),
            "space" => send_vk(VK_SPACE),
            "tab" => send_vk(VK_TAB),
            "f" => send_vk(VK_F),
            "alt_left" => send_alt_left(),
            _ => {}
        }
    }
}

#[cfg(not(windows))]
mod input_sim {
    pub fn mouse_move(_: i32, _: i32) {}
    pub fn mouse_left_click() {}
    pub fn mouse_wheel(_: i32) {}
    pub fn send_unicode_str(_: &str) {}
    pub fn send_named_key(_: &str) {}
}

#[cfg(windows)]
mod xinput {
    use gilrs::Button;
    use windows::Win32::UI::Input::XboxController::*;

    const BUTTONS: [(XINPUT_GAMEPAD_BUTTON_FLAGS, Button); 11] = [
        (XINPUT_GAMEPAD_DPAD_UP, Button::DPadUp),
        (XINPUT_GAMEPAD_DPAD_DOWN, Button::DPadDown),
        (XINPUT_GAMEPAD_DPAD_LEFT, Button::DPadLeft),
        (XINPUT_GAMEPAD_DPAD_RIGHT, Button::DPadRight),
        (XINPUT_GAMEPAD_A, Button::South),
        (XINPUT_GAMEPAD_B, Button::East),
        (XINPUT_GAMEPAD_X, Button::West),
        (XINPUT_GAMEPAD_Y, Button::North),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, Button::LeftTrigger),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, Button::RightTrigger),
        (XINPUT_GAMEPAD_START, Button::Start),
    ];

    #[derive(Default)]
    pub struct Fallback {
        previous_buttons: [u16; 4],
        triggers_down: [[bool; 2]; 4],
    }

    impl Fallback {
        pub fn poll(&mut self) -> (Vec<(Button, bool)>, Vec<(f32, f32, f32)>) {
            let mut presses = Vec::new();
            let mut sticks = Vec::new();

            for (slot, previous) in self.previous_buttons.iter_mut().enumerate() {
                let mut state = XINPUT_STATE::default();
                if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
                    *previous = 0;
                    self.triggers_down[slot] = [false; 2];
                    continue;
                }

                let pad = state.Gamepad;
                let buttons = pad.wButtons.0;
                let newly_pressed = buttons & !*previous;
                *previous = buttons;
                let overlay_buttons = XINPUT_GAMEPAD_LEFT_SHOULDER.0
                    | XINPUT_GAMEPAD_RIGHT_SHOULDER.0
                    | XINPUT_GAMEPAD_START.0;
                let combo = buttons & overlay_buttons == overlay_buttons;
                presses.extend(BUTTONS.iter().filter_map(|(flag, button)| {
                    (newly_pressed & flag.0 != 0).then_some((*button, combo))
                }));
                for ((value, button), down) in [
                    (pad.bLeftTrigger, Button::LeftTrigger2),
                    (pad.bRightTrigger, Button::RightTrigger2),
                ]
                .into_iter()
                .zip(&mut self.triggers_down[slot])
                {
                    if !*down && value >= 128 {
                        *down = true;
                        presses.push((button, false));
                    } else if value <= 64 {
                        *down = false;
                    }
                }
                sticks.push((
                    pad.sThumbLX as f32 / 32768.0,
                    pad.sThumbLY as f32 / 32768.0,
                    pad.sThumbRY as f32 / 32768.0,
                ));
            }
            (presses, sticks)
        }
    }
}

pub fn start_gamepad_loop(app: AppHandle, state: &GamepadState) {
    let mode_ref = Arc::clone(&state.mode);
    let count_ref = Arc::clone(&state.connected_count);

    std::thread::spawn(move || {
        let mut gilrs = Gilrs::new()
            .map_err(|error| {
                eprintln!("Could not initialize GilRs: {error}");
            })
            .ok();
        #[cfg(windows)]
        let mut fallback = xinput::Fallback::default();

        let mut last_axis_emit: HashMap<&'static str, Instant> = HashMap::new();
        let mut last_overlay_toggle = Instant::now() - Duration::from_secs(2);
        let deadzone = 0.45_f32;
        let repeat_interval = Duration::from_millis(165);

        loop {
            let mut presses = Vec::new();
            let mut sticks = Vec::new();
            if let Some(gilrs) = &mut gilrs {
                while let Some(ev) = gilrs.next_event() {
                    if let EventType::ButtonPressed(button, _) = ev.event {
                        let pad = gilrs.gamepad(ev.id);
                        let combo = pad.is_pressed(Button::LeftTrigger)
                            && pad.is_pressed(Button::RightTrigger)
                            && pad.is_pressed(Button::Start);
                        presses.push((button, combo));
                    }
                }
                sticks.extend(gilrs.gamepads().filter(|(_, pad)| pad.is_connected()).map(
                    |(_, pad)| {
                        (
                            pad.value(Axis::LeftStickX),
                            pad.value(Axis::LeftStickY),
                            pad.value(Axis::RightStickY),
                        )
                    },
                ));
            }
            #[cfg(windows)]
            {
                let (xinput_presses, xinput_sticks) = fallback.poll();
                if !xinput_sticks.is_empty() {
                    // Windows may expose the same controller through both APIs.
                    // Retain Guide from GilRs since XInputGetState does not report it.
                    presses.retain(|(button, _)| *button == Button::Mode);
                    presses.extend(xinput_presses);
                    sticks = xinput_sticks;
                }
            }

            for (btn, combo) in presses {
                let overlay_visible = app
                    .get_webview_window("overlay")
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(false);

                let current_mode = if overlay_visible {
                    InputMode::UiNav
                } else {
                    *mode_ref.lock().unwrap_or_else(|e| e.into_inner())
                };

                if (btn == Button::Mode || combo)
                    && last_overlay_toggle.elapsed() > Duration::from_millis(350)
                {
                    last_overlay_toggle = Instant::now();
                    let _ = crate::windows_sys::toggle_overlay(app.clone(), None);
                    continue;
                }

                match current_mode {
                    InputMode::UiNav => {
                        let action = match btn {
                            Button::DPadUp => Some("up"),
                            Button::DPadDown => Some("down"),
                            Button::DPadLeft => Some("left"),
                            Button::DPadRight => Some("right"),
                            Button::South => Some("confirm"),
                            Button::East => Some("back"),
                            Button::West => Some("search"),
                            Button::North => Some("menu"),
                            Button::LeftTrigger => Some("tab_prev"),
                            Button::RightTrigger => Some("tab_next"),
                            Button::LeftTrigger2 => Some("section_prev"),
                            Button::RightTrigger2 => Some("section_next"),
                            _ => None,
                        };
                        if let Some(act) = action {
                            emit_ui_action(&app, act, overlay_visible);
                        }
                    }
                    InputMode::BiliPlayer => match btn {
                        Button::DPadUp => input_sim::send_named_key("up"),
                        Button::DPadDown => input_sim::send_named_key("down"),
                        Button::DPadLeft => input_sim::send_named_key("left"),
                        Button::DPadRight => input_sim::send_named_key("right"),
                        Button::South => input_sim::send_named_key("enter"),
                        Button::East => {
                            let _ = crate::web_viewer::close_web_viewer(app.clone());
                        }
                        Button::West => input_sim::send_named_key("space"),
                        Button::North => {
                            let _ = crate::windows_sys::toggle_overlay(app.clone(), Some(true));
                            let _ = app.emit_to("overlay", "overlay:open-keyboard", ());
                        }
                        _ => {}
                    },
                    InputMode::VirtualMouse => match btn {
                        Button::South => input_sim::mouse_left_click(),
                        Button::East => input_sim::send_named_key("alt_left"),
                        Button::West => input_sim::send_named_key("f"),
                        Button::North => {
                            let _ = crate::windows_sys::toggle_overlay(app.clone(), Some(true));
                            let _ = app.emit_to("overlay", "overlay:open-keyboard", ());
                        }
                        Button::DPadUp => input_sim::send_named_key("up"),
                        Button::DPadDown => input_sim::send_named_key("down"),
                        Button::DPadLeft => input_sim::send_named_key("left"),
                        Button::DPadRight => input_sim::send_named_key("right"),
                        _ => {}
                    },
                    InputMode::MpvPlayer => match btn {
                        Button::South => {
                            let _ = crate::nas_media::send_mpv_ipc(serde_json::json!([
                                "cycle", "pause"
                            ]));
                        }
                        Button::DPadLeft => {
                            let _ =
                                crate::nas_media::send_mpv_ipc(serde_json::json!(["seek", -15]));
                        }
                        Button::DPadRight => {
                            let _ = crate::nas_media::send_mpv_ipc(serde_json::json!(["seek", 15]));
                        }
                        Button::LeftTrigger => {
                            let _ =
                                crate::nas_media::send_mpv_ipc(serde_json::json!(["seek", -60]));
                        }
                        Button::RightTrigger => {
                            let _ = crate::nas_media::send_mpv_ipc(serde_json::json!(["seek", 60]));
                        }
                        Button::DPadUp => crate::windows_sys::adjust_master_volume(0.05),
                        Button::DPadDown => crate::windows_sys::adjust_master_volume(-0.05),
                        Button::West => {
                            let _ =
                                crate::nas_media::send_mpv_ipc(serde_json::json!(["cycle", "sub"]));
                        }
                        Button::North => {
                            let _ = crate::nas_media::send_mpv_ipc(serde_json::json!([
                                "cycle", "audio"
                            ]));
                        }
                        Button::East => {
                            let _ = crate::nas_media::send_mpv_ipc(serde_json::json!(["quit"]));
                            if let Ok(mut g) = mode_ref.lock() {
                                *g = InputMode::UiNav;
                            }
                            if let Ok(mut tracker) =
                                app.state::<crate::games::ProcessTracker>().active.lock()
                            {
                                *tracker = None;
                            }
                            if let Some(main) = app.get_webview_window("main") {
                                let _ = main.show();
                                let _ = main.set_focus();
                            }
                        }
                        _ => {}
                    },
                }
            }

            if let Ok(mut c) = count_ref.lock() {
                *c = sticks.len();
            }

            let overlay_visible = app
                .get_webview_window("overlay")
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false);
            let current_mode = if overlay_visible {
                InputMode::UiNav
            } else {
                *mode_ref.lock().unwrap_or_else(|e| e.into_inner())
            };

            for (lx, ly, ry) in sticks {
                match current_mode {
                    InputMode::VirtualMouse => {
                        let dead = 0.18;
                        let dx = if lx.abs() > dead {
                            (lx * 18.0) as i32
                        } else {
                            0
                        };
                        let dy = if ly.abs() > dead {
                            (-ly * 18.0) as i32
                        } else {
                            0
                        };
                        input_sim::mouse_move(dx, dy);

                        if ry.abs() > dead {
                            input_sim::mouse_wheel((ry * 45.0) as i32);
                        }
                    }
                    InputMode::MpvPlayer => {
                        for (name, active, sec) in [
                            ("mpv_left", lx < -deadzone, -15),
                            ("mpv_right", lx > deadzone, 15),
                        ] {
                            if active {
                                let ready = last_axis_emit
                                    .get(name)
                                    .map(|t| t.elapsed() >= Duration::from_millis(260))
                                    .unwrap_or(true);
                                if ready {
                                    last_axis_emit.insert(name, Instant::now());
                                    let _ = crate::nas_media::send_mpv_ipc(serde_json::json!([
                                        "seek", sec
                                    ]));
                                }
                            }
                        }
                    }
                    InputMode::UiNav | InputMode::BiliPlayer => {
                        let dirs = [
                            ("up", ly > deadzone),
                            ("down", ly < -deadzone),
                            ("left", lx < -deadzone),
                            ("right", lx > deadzone),
                        ];
                        for (name, active) in dirs {
                            if active {
                                let ready = last_axis_emit
                                    .get(name)
                                    .map(|t| t.elapsed() >= repeat_interval)
                                    .unwrap_or(true);
                                if ready {
                                    last_axis_emit.insert(name, Instant::now());
                                    if current_mode == InputMode::UiNav {
                                        emit_ui_action(&app, name, overlay_visible);
                                    } else {
                                        input_sim::send_named_key(name);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            std::thread::sleep(Duration::from_millis(16));
        }
    });
}

fn emit_ui_action(app: &AppHandle, action: &str, overlay_visible: bool) {
    let target = if overlay_visible { "overlay" } else { "main" };
    let _ = app.emit_to(target, "gamepad:action", action);
}

#[tauri::command]
pub fn set_input_mode(mode: InputMode, state: State<'_, GamepadState>) -> Result<(), String> {
    let mut g = state.mode.lock().map_err(|e| e.to_string())?;
    *g = mode;
    Ok(())
}

#[tauri::command]
pub fn get_gamepad_count(state: State<'_, GamepadState>) -> usize {
    *state
        .connected_count
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[tauri::command]
pub fn send_unicode_text(text: String) {
    input_sim::send_unicode_str(&text);
}

#[tauri::command]
pub fn send_special_key(key: String) {
    input_sim::send_named_key(&key);
}

#[tauri::command]
pub fn commit_virtual_keyboard_text(app: AppHandle, text: String, press_enter: bool) {
    let _ = crate::windows_sys::toggle_overlay(app.clone(), Some(false));
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(90));
        if !text.is_empty() {
            input_sim::send_unicode_str(&text);
        }
        if press_enter {
            std::thread::sleep(Duration::from_millis(30));
            input_sim::send_named_key("enter");
        }
    });
}
