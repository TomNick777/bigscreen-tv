use libloading::os::windows::{
    Library, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::Path;

type Handle = *mut c_void;

#[repr(C)]
struct TrackDescription {
    id: c_int,
    name: *const c_char,
    next: *const TrackDescription,
}

macro_rules! libvlc_api {
    ($(fn $name:ident($($argument:ty),*) $(-> $result:ty)?;)*) => {
        pub struct LibVlc {
            _library: Library,
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl LibVlc {
            pub fn load(path: &Path) -> Result<Self, String> {
                // Search beside the pinned library for libvlccore.dll and use Windows'
                // default DLL directories for its system dependencies.
                unsafe {
                    let library = Library::load_with_flags(
                        path,
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                    ).map_err(|error| format!("无法加载内置播放器：{error}"))?;
                    $(
                        let $name = *library.get(concat!("libvlc_", stringify!($name), "\0").as_bytes())
                            .map_err(|error| format!("内置播放器接口不可用：{error}"))?;
                    )*
                    Ok(Self { _library: library, $($name,)* })
                }
            }
        }
    };
}

libvlc_api! {
    fn new(c_int, *const *const c_char) -> Handle;
    fn release(Handle);
    fn media_new_path(Handle, *const c_char) -> Handle;
    fn media_new_location(Handle, *const c_char) -> Handle;
    fn media_add_option(Handle, *const c_char);
    fn media_release(Handle);
    fn media_player_new_from_media(Handle) -> Handle;
    fn media_player_release(Handle);
    fn media_player_set_hwnd(Handle, Handle);
    fn video_set_key_input(Handle, c_uint);
    fn video_set_mouse_input(Handle, c_uint);
    fn media_player_play(Handle) -> c_int;
    fn media_player_stop(Handle);
    fn media_player_pause(Handle);
    fn media_player_get_state(Handle) -> c_int;
    fn media_player_get_time(Handle) -> i64;
    fn media_player_get_length(Handle) -> i64;
    fn media_player_set_time(Handle, i64);
    fn media_player_is_seekable(Handle) -> c_int;
    fn audio_get_track(Handle) -> c_int;
    fn audio_get_track_description(Handle) -> *mut TrackDescription;
    fn audio_set_track(Handle, c_int) -> c_int;
    fn video_get_spu(Handle) -> c_int;
    fn video_get_spu_description(Handle) -> *mut TrackDescription;
    fn video_set_spu(Handle, c_int) -> c_int;
    fn track_description_list_release(*mut TrackDescription);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerPhase {
    Loading,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(serde::Serialize)]
pub struct PlayerStatus {
    pub phase: PlayerPhase,
    pub seconds: Option<f64>,
    pub duration: Option<f64>,
    pub seekable: bool,
}

// The engine and player are owned by the session. Access to these handles is
// serialized by the session mutex and the library lives for the entire app.
pub struct Player {
    lib: &'static LibVlc,
    instance: usize,
    handle: usize,
}

impl Player {
    pub fn start(
        lib: &'static LibVlc,
        target: &str,
        local: bool,
        hwnd: usize,
        resume: f64,
    ) -> Result<Self, String> {
        let target = CString::new(target).map_err(|_| "无效的视频地址")?;
        let options = [
            c"--ignore-config",
            c"--no-video-title-show",
            c"--no-interact",
        ];
        let options = options.map(CStr::as_ptr);
        let start =
            CString::new(format!(":start-time={resume:.3}")).map_err(|_| "无效的续播时间")?;
        unsafe {
            let instance = (lib.new)(options.len() as c_int, options.as_ptr());
            if instance.is_null() {
                return Err("无法初始化内置播放器".into());
            }
            let create_media = if local {
                lib.media_new_path
            } else {
                lib.media_new_location
            };
            let media = create_media(instance, target.as_ptr());
            if media.is_null() {
                (lib.release)(instance);
                return Err("无法打开影片".into());
            }
            if resume > 0.0 {
                (lib.media_add_option)(media, start.as_ptr());
            }
            let handle = (lib.media_player_new_from_media)(media);
            (lib.media_release)(media);
            if handle.is_null() {
                (lib.release)(instance);
                return Err("无法创建播放会话".into());
            }
            let player = Self {
                lib,
                instance: instance as usize,
                handle: handle as usize,
            };
            (lib.media_player_set_hwnd)(handle, hwnd as Handle);
            (lib.video_set_key_input)(handle, 0);
            (lib.video_set_mouse_input)(handle, 0);
            if (lib.media_player_play)(handle) != 0 {
                return Err("无法开始播放".into());
            }
            Ok(player)
        }
    }

    pub fn status(&self) -> PlayerStatus {
        let player = self.handle as Handle;
        unsafe {
            let phase = match (self.lib.media_player_get_state)(player) {
                3 => PlayerPhase::Playing,
                4 => PlayerPhase::Paused,
                5 | 6 => PlayerPhase::Ended,
                7 => PlayerPhase::Error,
                _ => PlayerPhase::Loading,
            };
            let time = (self.lib.media_player_get_time)(player);
            let duration = (self.lib.media_player_get_length)(player);
            PlayerStatus {
                phase,
                seconds: (time >= 0).then_some(time as f64 / 1000.0),
                duration: (duration > 0).then_some(duration as f64 / 1000.0),
                seekable: (self.lib.media_player_is_seekable)(player) != 0,
            }
        }
    }

    pub fn pause(&self) {
        unsafe { (self.lib.media_player_pause)(self.handle as Handle) };
    }

    pub fn seek(&self, seconds: f64) {
        let player = self.handle as Handle;
        unsafe {
            if (self.lib.media_player_is_seekable)(player) != 0 {
                (self.lib.media_player_set_time)(player, (seconds * 1000.0) as i64);
            }
        }
    }

    pub fn cycle_track(&self, subtitles: bool) -> Option<String> {
        let api = self.lib;
        let player = self.handle as Handle;
        let (list, current, select) = if subtitles {
            (
                api.video_get_spu_description,
                api.video_get_spu,
                api.video_set_spu,
            )
        } else {
            (
                api.audio_get_track_description,
                api.audio_get_track,
                api.audio_set_track,
            )
        };
        unsafe {
            let head = list(player);
            if head.is_null() {
                return None;
            }
            let mut tracks = Vec::new();
            let mut next = head as *const TrackDescription;
            while let Some(track) = next.as_ref() {
                if (subtitles || track.id >= 0) && !track.name.is_null() {
                    tracks.push((
                        track.id,
                        CStr::from_ptr(track.name).to_string_lossy().into_owned(),
                    ));
                }
                next = track.next;
            }
            (api.track_description_list_release)(head);
            if tracks.is_empty() {
                return None;
            }
            let current = current(player);
            let index = tracks
                .iter()
                .position(|track| track.0 == current)
                .map_or(0, |i| (i + 1) % tracks.len());
            let (id, name) = tracks.swap_remove(index);
            (select(player, id) == 0).then_some(name)
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            (self.lib.media_player_stop)(self.handle as Handle);
            (self.lib.media_player_release)(self.handle as Handle);
            (self.lib.release)(self.instance as Handle);
        }
    }
}
