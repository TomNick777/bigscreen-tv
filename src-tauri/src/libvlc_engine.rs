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

#[repr(C)]
struct MediaTrack {
    codec: u32,
    original_codec: u32,
    id: c_int,
    kind: c_int,
    profile: c_int,
    level: c_int,
    details: Handle,
    bitrate: c_uint,
    language: *const c_char,
    description: *const c_char,
}

#[repr(C)]
struct ChapterDescription {
    offset: i64,
    duration: i64,
    name: *const c_char,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Audio,
    Subtitles,
}

impl TrackKind {
    pub const ALL: [Self; 2] = [Self::Audio, Self::Subtitles];

    pub fn index(self) -> usize {
        match self {
            Self::Audio => 0,
            Self::Subtitles => 1,
        }
    }
}

#[derive(serde::Serialize)]
pub struct PlayerTrack {
    pub id: i32,
    pub name: String,
    pub language: Option<String>,
}

#[derive(serde::Serialize)]
pub struct PlayerTrackList {
    pub selected: i32,
    pub items: Vec<PlayerTrack>,
}

#[derive(serde::Serialize)]
pub struct PlayerChapter {
    pub start: f64,
    pub end: Option<f64>,
    pub title: Option<String>,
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
    fn media_tracks_get(Handle, *mut *mut *mut MediaTrack) -> c_uint;
    fn media_tracks_release(*mut *mut MediaTrack, c_uint);
    fn media_player_new_from_media(Handle) -> Handle;
    fn media_player_release(Handle);
    fn media_player_set_hwnd(Handle, Handle);
    fn video_set_key_input(Handle, c_uint);
    fn video_set_mouse_input(Handle, c_uint);
    fn media_player_play(Handle) -> c_int;
    fn media_player_stop(Handle);
    fn media_player_pause(Handle);
    fn media_player_set_pause(Handle, c_int);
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
    fn media_player_get_full_chapter_descriptions(Handle, c_int, *mut *mut *mut ChapterDescription) -> c_int;
    fn chapter_descriptions_release(*mut *mut ChapterDescription, c_uint);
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
    media: usize,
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
            if handle.is_null() {
                (lib.media_release)(media);
                (lib.release)(instance);
                return Err("无法创建播放会话".into());
            }
            let player = Self {
                lib,
                instance: instance as usize,
                media: media as usize,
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
                6 => PlayerPhase::Ended,
                5 | 7 => PlayerPhase::Error,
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

    pub fn set_paused(&self, paused: bool) {
        unsafe { (self.lib.media_player_set_pause)(self.handle as Handle, c_int::from(paused)) };
    }

    pub fn seek(&self, seconds: f64) {
        let player = self.handle as Handle;
        unsafe {
            if (self.lib.media_player_is_seekable)(player) != 0 {
                (self.lib.media_player_set_time)(player, (seconds * 1000.0) as i64);
            }
        }
    }

    pub fn tracks(&self, kind: TrackKind) -> PlayerTrackList {
        let api = self.lib;
        let player = self.handle as Handle;
        let (list, current, track_type) = match kind {
            TrackKind::Audio => (api.audio_get_track_description, api.audio_get_track, 0),
            TrackKind::Subtitles => (api.video_get_spu_description, api.video_get_spu, 2),
        };
        unsafe {
            let mut result = PlayerTrackList {
                selected: current(player),
                items: Vec::new(),
            };
            let head = list(player);
            if head.is_null() {
                return result;
            }
            let mut metadata = std::ptr::null_mut();
            let count = (api.media_tracks_get)(self.media as Handle, &mut metadata);
            let metadata_rows = if metadata.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(metadata, count as usize)
            };
            let mut next = head as *const TrackDescription;
            while let Some(track) = next.as_ref() {
                if track.id >= 0 || matches!(kind, TrackKind::Subtitles) {
                    let info = metadata_rows
                        .iter()
                        .filter_map(|row| row.as_ref())
                        .find(|row| row.kind == track_type && row.id == track.id);
                    let name = if track.id == -1 {
                        "关闭字幕".to_owned()
                    } else {
                        info.and_then(|row| vlc_string(row.description))
                            .or_else(|| vlc_string(track.name))
                            .unwrap_or_else(|| format!("轨道 {}", result.items.len() + 1))
                    };
                    result.items.push(PlayerTrack {
                        id: track.id,
                        name,
                        language: info
                            .and_then(|row| vlc_string(row.language))
                            .filter(|language| language != "und"),
                    });
                }
                next = track.next;
            }
            if !metadata.is_null() {
                (api.media_tracks_release)(metadata, count);
            }
            (api.track_description_list_release)(head);
            result
        }
    }

    pub fn select_track(&self, kind: TrackKind, id: i32) -> bool {
        let select = match kind {
            TrackKind::Audio => self.lib.audio_set_track,
            TrackKind::Subtitles => self.lib.video_set_spu,
        };
        unsafe { select(self.handle as Handle, id) == 0 }
    }

    pub fn chapters(&self) -> Vec<PlayerChapter> {
        let mut descriptions = std::ptr::null_mut();
        unsafe {
            let count = (self.lib.media_player_get_full_chapter_descriptions)(
                self.handle as Handle,
                -1,
                &mut descriptions,
            );
            if count <= 0 || descriptions.is_null() {
                return Vec::new();
            }
            let chapters = std::slice::from_raw_parts(descriptions, count as usize)
                .iter()
                .filter_map(|row| row.as_ref())
                .filter(|row| row.offset >= 0)
                .map(|row| {
                    let start = row.offset as f64 / 1000.0;
                    PlayerChapter {
                        start,
                        end: (row.duration > 0).then(|| start + row.duration as f64 / 1000.0),
                        title: vlc_string(row.name),
                    }
                })
                .collect();
            (self.lib.chapter_descriptions_release)(descriptions, count as c_uint);
            chapters
        }
    }
}

unsafe fn vlc_string(value: *const c_char) -> Option<String> {
    (!value.is_null())
        .then(|| CStr::from_ptr(value).to_string_lossy().trim().to_owned())
        .filter(|value| !value.is_empty())
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            (self.lib.media_player_stop)(self.handle as Handle);
            (self.lib.media_player_release)(self.handle as Handle);
            (self.lib.media_release)(self.media as Handle);
            (self.lib.release)(self.instance as Handle);
        }
    }
}
