//! Tray "Update GlassGrid": the only code that touches the network, and only when clicked.
//!
//! Check: fetch the newest release's `latest.json` over HTTPS. If it is newer, ask; then download
//! `glassgrid.exe`, refuse it unless its SHA-256 matches, put it in place of the running exe
//! (Windows lets a running exe be renamed, not overwritten), start it and exit. The new process
//! waits for this one to be gone before it takes the single-instance lock.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use gg_core::update::{exe_url, manifest_url, parse_release, parse_version, Release};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the main window when a check or download finished; see `take_outcome`.
pub const WM_APP_UPDATE: u32 = WM_APP + 9;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const MANIFEST_LIMIT: usize = 64 * 1024;
const EXE_LIMIT: usize = 64 * 1024 * 1024;

pub enum Outcome {
    UpToDate,
    Available(Release),
    /// The verified exe, saved next to the running one.
    Downloaded(PathBuf),
    Failed(String),
}

static OUTCOME: Mutex<Option<Outcome>> = Mutex::new(None);
/// One check or download at a time (a second click while busy does nothing).
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn take_outcome() -> Option<Outcome> {
    let o = OUTCOME.lock().ok()?.take();
    BUSY.store(false, Ordering::SeqCst);
    o
}

fn finish(main: isize, o: Outcome) {
    if let Ok(mut slot) = OUTCOME.lock() {
        *slot = Some(o);
    }
    // SAFETY: posting to our own main window; a failed post only loses the message.
    let _ = unsafe { PostMessageW(Some(HWND(main as _)), WM_APP_UPDATE, WPARAM(0), LPARAM(0)) };
}

/// Run `job` on a worker thread unless one is already running; returns false when busy.
fn in_background(main: HWND, job: impl FnOnce() -> Outcome + Send + 'static) -> bool {
    if BUSY.swap(true, Ordering::SeqCst) {
        return false;
    }
    let main = main.0 as isize;
    let spawned = std::thread::Builder::new()
        .name("update".into())
        .spawn(move || finish(main, job()));
    if spawned.is_err() {
        BUSY.store(false, Ordering::SeqCst);
    }
    spawned.is_ok()
}

/// Ask GitHub for the newest release.
pub fn check(main: HWND) -> bool {
    in_background(main, || {
        let current = parse_version(VERSION).unwrap_or_default();
        let json = match http_get(&manifest_url(), MANIFEST_LIMIT) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => return Outcome::Failed(e),
        };
        match parse_release(&json) {
            Ok(r) if r.version > current => Outcome::Available(r),
            Ok(_) => Outcome::UpToDate,
            Err(e) => Outcome::Failed(e),
        }
    })
}

/// Download and verify a release's exe next to the running one.
pub fn download(main: HWND, r: Release) -> bool {
    in_background(main, move || match fetch_verified(&r) {
        Ok(p) => Outcome::Downloaded(p),
        Err(e) => Outcome::Failed(e),
    })
}

fn fetch_verified(r: &Release) -> Result<PathBuf, String> {
    let bytes = http_get(&exe_url(r), EXE_LIMIT)?;
    let got = sha256_hex(&bytes)?;
    if got != r.sha256 {
        return Err(format!(
            "the download is damaged (SHA-256 {got}, expected {})",
            r.sha256
        ));
    }
    let (_, new, _) = paths()?;
    std::fs::write(&new, &bytes).map_err(|e| format!("cannot save {}: {e}", new.display()))?;
    Ok(new)
}

/// (running exe, downloaded exe, previous exe), all in the running exe's folder.
pub fn paths() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let cur = std::env::current_exe().map_err(|e| format!("cannot find GlassGrid's exe: {e}"))?;
    let dir = cur
        .parent()
        .ok_or("GlassGrid's exe has no folder")?
        .to_path_buf();
    Ok((
        cur,
        dir.join("glassgrid.new.exe"),
        dir.join("glassgrid.prev.exe"),
    ))
}

/// Put `new` at `current`, keeping the running exe as `prev` (an older `prev` is replaced).
pub fn swap_in(current: &Path, new: &Path, prev: &Path) -> std::io::Result<()> {
    if !new.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no downloaded exe",
        ));
    }
    match std::fs::remove_file(prev) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::rename(current, prev)?;
    if let Err(e) = std::fs::rename(new, current) {
        // Put the running exe back under its own name.
        std::fs::rename(prev, current)?;
        return Err(e);
    }
    Ok(())
}

/// Undo `swap_in` (the new exe would not start): the previous exe takes its name back.
pub fn swap_back(current: &Path, prev: &Path) -> std::io::Result<()> {
    std::fs::remove_file(current)?;
    std::fs::rename(prev, current)
}

/// A check or download finished: tell the user, ask, or install. Returns true when the new
/// version has started and this process must exit.
pub fn on_outcome(hwnd: HWND) -> bool {
    let notify = |text: &str| crate::tray::notify(hwnd, "GlassGrid", text);
    match take_outcome() {
        None => false,
        Some(Outcome::UpToDate) => {
            notify(&format!("You have the latest version ({VERSION})."));
            false
        }
        Some(Outcome::Failed(e)) => {
            log::warn!("update failed: {e}");
            notify(&format!("Update failed: {e}"));
            false
        }
        Some(Outcome::Available(r)) => {
            let (a, b, c) = r.version;
            if ask(
                hwnd,
                &format!(
                    "GlassGrid {a}.{b}.{c} is available (you have {VERSION}).\n\n\
                 Download and install it now? GlassGrid restarts by itself; your boxes and \
                 shortcuts stay as they are."
                ),
            ) && download(hwnd, r)
            {
                notify("Downloading the new version…");
            }
            false
        }
        Some(Outcome::Downloaded(new)) => match install(&new) {
            Ok(()) => {
                log::info!("update installed; restarting");
                true
            }
            Err(e) => {
                log::error!("update install failed: {e}");
                let _ = std::fs::remove_file(&new);
                notify(&format!("Update failed: {e}"));
                false
            }
        },
    }
}

fn ask(hwnd: HWND, text: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO,
    };
    let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated strings valid for the modal call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            windows::core::PCWSTR(t.as_ptr()),
            windows::core::w!("Update GlassGrid"),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND,
        ) == IDYES
    }
}

/// Swap the verified exe in and start it; the caller exits on Ok.
pub fn install(new: &Path) -> Result<(), String> {
    let (cur, _, prev) = paths()?;
    swap_in(&cur, new, &prev).map_err(|e| format!("cannot replace GlassGrid's exe: {e}"))?;
    let started = std::process::Command::new(&cur)
        .arg(format!("--after-update={}", std::process::id()))
        .spawn();
    if let Err(e) = started {
        let _ = swap_back(&cur, &prev);
        return Err(format!("the new version would not start: {e}"));
    }
    Ok(())
}

/// Lowercase hex SHA-256, by Windows' own CNG.
pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut out = [0u8; 32];
    // SAFETY: the pseudo-handle needs no opening; slices are valid for the call.
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    if st.is_err() {
        return Err(format!("SHA-256 failed (0x{:08x})", st.0));
    }
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// A WinHTTP handle, closed on drop.
struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(h: *mut core::ffi::c_void, what: &str) -> Result<Self, String> {
        if h.is_null() {
            Err(format!(
                "{what} failed: {}",
                windows::core::Error::from_thread()
            ))
        } else {
            Ok(Self(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle WinHTTP gave us, closed once.
        let _ = unsafe { windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0) };
    }
}

/// HTTPS GET (redirects followed, as GitHub's download links need); fails on any status but
/// 200 or past `limit` bytes. HTTPS only: plain HTTP is refused.
fn http_get(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;
    let rest = url
        .strip_prefix("https://")
        .ok_or("only HTTPS is allowed")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (host_w, path_w) = (wide(host), wide(if path.is_empty() { "/" } else { path }));
    let ua = wide(&format!("GlassGrid/{VERSION}"));
    // SAFETY: NUL-terminated strings outlive each call; handles are closed by `Handle`.
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "connecting",
        )?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 15_000, 30_000)
            .map_err(|e| format!("setting timeouts failed: {e}"))?;
        let conn = Handle::new(
            WinHttpConnect(
                session.0,
                PCWSTR(host_w.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ),
            "connecting",
        )?;
        let req = Handle::new(
            WinHttpOpenRequest(
                conn.0,
                w!("GET"),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "opening the request",
        )?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0)
            .map_err(|e| format!("cannot reach GitHub: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("no answer from GitHub: {e}"))?;
        let (mut status, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("unreadable answer: {e}"))?;
        match status {
            200 => {}
            404 => return Err("no release has been published yet".into()),
            s => return Err(format!("GitHub answered HTTP {s}")),
        }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut got = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got)
                .map_err(|e| format!("download interrupted: {e}"))?;
            if got == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&buf[..got as usize]);
            if body.len() > limit {
                return Err("the download is larger than expected".into());
            }
        }
    }
}

/// How long a freshly updated GlassGrid waits for the old one to exit.
const OLD_EXIT_WAIT_MS: u32 = 15_000;

/// Started by `install`: wait (bounded) for the old process to exit before claiming the
/// single-instance lock, so the lock is free and the old window is gone.
pub fn wait_for_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    // SAFETY: a handle we open and close here; a process already gone simply fails to open.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, OLD_EXIT_WAIT_MS);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_updated_launch_names_the_process_to_wait_for() {
        let cli = crate::app::Cli::parse(["--after-update=4242".to_string()].into_iter());
        assert_eq!(cli.after_update, Some(4242));
    }

    /// Network: `cargo test -- --ignored published` after a release is out.
    #[test]
    #[ignore]
    fn the_published_release_downloads_and_matches_its_sha256() {
        let json = http_get(&manifest_url(), MANIFEST_LIMIT).unwrap();
        let r = parse_release(&String::from_utf8(json).unwrap()).unwrap();
        let exe = http_get(&exe_url(&r), EXE_LIMIT).unwrap();
        assert_eq!(sha256_hex(&exe).unwrap(), r.sha256);
        assert_eq!(&exe[..2], b"MZ");
    }

    #[test]
    fn plain_http_is_refused() {
        assert!(http_get("http://github.com/x", 10).is_err());
    }

    #[test]
    fn sha256_matches_the_standard_test_vector() {
        assert_eq!(
            sha256_hex(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gg-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn swapping_in_keeps_the_old_exe_as_prev_and_can_be_undone() {
        let d = scratch("swap");
        let (cur, new, prev) = (
            d.join("glassgrid.exe"),
            d.join("new.exe"),
            d.join("prev.exe"),
        );
        std::fs::write(&cur, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        std::fs::write(&prev, "older").unwrap();
        swap_in(&cur, &new, &prev).unwrap();
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        assert_eq!(
            (read(&cur), read(&prev), new.exists()),
            ("new".into(), "old".into(), false)
        );
        swap_back(&cur, &prev).unwrap();
        assert_eq!((read(&cur), prev.exists()), ("old".into(), false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_swap_leaves_the_running_exe_in_place() {
        let d = scratch("fail");
        let (cur, prev) = (d.join("glassgrid.exe"), d.join("prev.exe"));
        std::fs::write(&cur, "old").unwrap();
        assert!(swap_in(&cur, &d.join("missing.exe"), &prev).is_err());
        assert_eq!(std::fs::read_to_string(&cur).unwrap(), "old");
        let _ = std::fs::remove_dir_all(&d);
    }
}
