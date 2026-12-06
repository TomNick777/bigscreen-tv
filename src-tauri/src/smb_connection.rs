use crate::config::NetworkShare;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, Prefix};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SESSION_CREDENTIAL_CONFLICT, NO_ERROR, WIN32_ERROR};
use windows::Win32::NetworkManagement::WNet::{
    WNetAddConnection2W, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK,
};

const CONNECTION_CACHE_TTL: Duration = Duration::from_secs(180);

struct CachedConnection {
    username: Option<String>,
    password: Option<String>,
    verified_at: Instant,
}

static CONNECTIONS: LazyLock<Mutex<HashMap<String, CachedConnection>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn unc_root(path: &Path) -> Option<Vec<u16>> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share)) = prefix.kind() else {
        return None;
    };
    Some(
        [b'\\' as u16; 2]
            .into_iter()
            .chain(server.encode_wide())
            .chain([b'\\' as u16])
            .chain(share.encode_wide())
            .chain([0])
            .collect(),
    )
}

fn cache_key(remote: &[u16]) -> String {
    let slice = remote.strip_suffix(&[0]).unwrap_or(remote);
    String::from_utf16_lossy(slice).to_ascii_lowercase()
}

pub(crate) fn invalidate(share_path: &str) {
    if let Some(remote) = unc_root(Path::new(share_path)) {
        let key = cache_key(&remote);
        if let Ok(mut guard) = CONNECTIONS.lock() {
            guard.remove(&key);
        }
    }
}

pub(crate) fn connect(share: &NetworkShare) -> Result<(), String> {
    if share.username.is_none() && share.password.is_none() {
        return Ok(());
    }
    let path = Path::new(&share.path);
    let Some(mut remote) = unc_root(path) else {
        return Ok(());
    };
    let key = cache_key(&remote);
    if let Ok(guard) = CONNECTIONS.lock() {
        if let Some(cached) = guard.get(&key) {
            if cached.username == share.username
                && cached.password == share.password
                && cached.verified_at.elapsed() < CONNECTION_CACHE_TTL
            {
                return Ok(());
            }
        }
    }
    let wide = |value: Option<&str>| {
        value.map(|value| {
            OsStr::new(value)
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        })
    };
    let username = wide(share.username.as_deref());
    let password = wide(share.password.as_deref());
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpRemoteName: PWSTR(remote.as_mut_ptr()),
        ..Default::default()
    };
    let result = unsafe {
        WNetAddConnection2W(
            &resource,
            password
                .as_ref()
                .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
            username
                .as_ref()
                .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
            CONNECT_TEMPORARY,
        )
    };
    resolve_connection(result, path)?;
    if let Ok(mut guard) = CONNECTIONS.lock() {
        guard.insert(
            key,
            CachedConnection {
                username: share.username.clone(),
                password: share.password.clone(),
                verified_at: Instant::now(),
            },
        );
    }
    Ok(())
}

fn resolve_connection(result: WIN32_ERROR, path: &Path) -> Result<(), String> {
    match result {
        NO_ERROR => Ok(()),
        ERROR_SESSION_CREDENTIAL_CONFLICT => std::fs::read_dir(path)
            .map(|_| ())
            .map_err(|_| "无法登录 SMB 共享：Windows 已用其他账户连接到同一服务器（1219）".into()),
        error => Err(format!(
            "无法登录 SMB 共享：{}",
            std::io::Error::from_raw_os_error(error.0 as i32)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_share_root_for_nested_unc_paths() {
        for path in [
            r"\\nas\影视\电影",
            "//nas/影视/电影",
            r"\\?\UNC\nas\影视\电影",
        ] {
            assert_eq!(
                unc_root(Path::new(path)),
                Some(r"\\nas\影视".encode_utf16().chain([0]).collect())
            );
        }
        assert!(unc_root(Path::new(r"Z:\电影")).is_none());
    }

    #[test]
    fn reuses_a_conflicting_session_only_when_the_target_directory_is_readable() {
        let directory = tempfile::tempdir().unwrap();
        assert!(resolve_connection(ERROR_SESSION_CREDENTIAL_CONFLICT, directory.path()).is_ok());
        assert!(resolve_connection(
            ERROR_SESSION_CREDENTIAL_CONFLICT,
            &directory.path().join("missing"),
        )
        .unwrap_err()
        .contains("1219"));
        assert!(resolve_connection(
            windows::Win32::Foundation::ERROR_ACCESS_DENIED,
            directory.path()
        )
        .is_err());
    }
}
