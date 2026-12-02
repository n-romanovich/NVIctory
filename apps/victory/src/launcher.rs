//! Classic native Windows launcher for NVIctory (`victory.exe` launcher or double-click in Explorer).

use std::path::Path;

use anyhow::Result;

#[cfg(not(windows))]
pub fn run() -> Result<()> {
    anyhow::bail!("The GUI launcher is only available on Windows; use `victory play`.")
}

#[cfg(not(windows))]
pub(crate) fn launched_from_explorer() -> bool {
    false
}

#[cfg(not(windows))]
pub(crate) fn hide_explorer_console() {}

#[cfg(windows)]
pub fn run() -> Result<()> {
    win::run_window()
}

#[cfg(windows)]
pub(crate) fn run_warm_dialog(exe: &Path) -> Result<bool> {
    win::run_warm_dialog(exe)
}

/// Returns `true` when started directly from Windows Explorer with its own transient console.
#[cfg(windows)]
pub(crate) fn launched_from_explorer() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    let mut pids = [0u32; 4];
    // SAFETY: `pids` is a valid writable buffer of length 4.
    let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    count == 1
}

/// Hides the blank Explorer-created console window while the GUI launcher runs.
#[cfg(windows)]
pub(crate) fn hide_explorer_console() {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    // SAFETY: read-only query of our own console window, hidden only if non-null.
    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Chooses fast in-process library warm-up (`warm --library-only`) once early
/// world pipelines have been recorded, falling back to `preload` on first run.
pub(crate) fn choose_warm_args(cache_dir: Option<&Path>, game_folder: &Path) -> Vec<String> {
    if let Some(cache) = cache_dir {
        let pipes = cache.join("pipelines");
        if pipes.join("early-pipelines.txt").is_file() && pipes.join("known-pipelines.bin").is_file() {
            return vec!["warm".to_owned(), "--library-only".to_owned()];
        }
    }
    let mut args = vec!["preload".to_owned()];
    if !game_folder.as_os_str().is_empty() {
        args.push(game_folder.to_string_lossy().into_owned());
    }
    args
}

/// Builds exact CLI arguments for `victory play` without injecting extra flags or env overrides.
pub(crate) fn build_play_args(exe: &str, console_idx: i32, res_idx: i32) -> Vec<String> {
    let mut args = vec!["play".to_owned(), exe.to_owned()];
    if console_idx == 1 {
        args.push("--series-s".to_owned());
    } else {
        args.push("--res".to_owned());
        match res_idx {
            1 => {
                args.push("4k".to_owned());
                args.push("--dlss".to_owned());
                args.push("off".to_owned());
            }
            2 => {
                args.push("4k".to_owned());
                args.push("--dlss".to_owned());
                args.push("quality".to_owned());
            }
            _ => args.push("1440".to_owned()),
        }
    }
    args
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WarmProgressEvent {
    pub phase: u8,
    pub done: usize,
    pub total: usize,
    pub detail: String,
}

/// Parses stdout lines emitted by `victory preload` (`shaders` -> `warm` -> `into_library`).
pub(crate) fn parse_preload_line(line: &str) -> Option<WarmProgressEvent> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    // Phase 1 (`translate::precompile`): `"<N> shaders in the cache, <T> s"`
    if let Some((num_part, _)) = line.split_once(" shaders in the cache")
        && let Ok(n) = num_part.trim().parse::<usize>()
    {
        return Some(WarmProgressEvent {
            phase: 1,
            done: (n / 20).min(450),
            total: 1000,
            detail: line.to_owned(),
        });
    }
    // Phase 2 start (`warm::run`): `"<K> pipelines known, <D> made before (...), <B> bad; <M> to make, ..."`
    if line.contains("pipelines known") {
        let to_make = line
            .split(';')
            .nth(1)
            .and_then(|s| s.split("to make").next())
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        return Some(WarmProgressEvent {
            phase: 2,
            done: 0,
            total: to_make,
            detail: line.to_owned(),
        });
    }
    // Phase 2 library step (`warm::into_library` header): `"into the pipeline library: <N> pipelines..."`
    if let Some(rest) = line.strip_prefix("into the pipeline library:") {
        let total = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        return Some(WarmProgressEvent {
            phase: 2,
            done: 0,
            total,
            detail: line.to_owned(),
        });
    }
    // Phase 2 progress (`warm::run` or `warm::into_library`): `"<done> of <total>..."`
    if let Some((left, right)) = line.split_once(" of ")
        && let Ok(done) = left.trim().parse::<usize>()
    {
        let digits: String = right.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(total) = digits.parse::<usize>()
            && total > 0
        {
            return Some(WarmProgressEvent {
                phase: 2,
                done: done.min(total),
                total,
                detail: line.to_owned(),
            });
        }
    }
    None
}

#[cfg(windows)]
mod win {
    use std::io::{BufRead, BufReader};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::sync::{Arc, Mutex};

    use anyhow::Result;
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{COLOR_BTNFACE, CreateFontIndirectW, DeleteObject, HFONT};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::Controls::{
        ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
        PBM_SETPOS, PBM_SETRANGE32, PBS_SMOOTH,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BM_GETCHECK, BM_SETCHECK, BS_DEFPUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
        CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
        DispatchMessageW, GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
        GetWindowTextLengthW, GetWindowTextW, IDC_ARROW, IsDialogMessageW, KillTimer, LoadCursorW,
        MB_ICONERROR, MB_ICONWARNING, MSG, MessageBoxW, NONCLIENTMETRICSW, PostMessageW,
        PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETNONCLIENTMETRICS,
        SW_HIDE, SW_SHOW, SendMessageW, SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
        SystemParametersInfoW, TranslateMessage, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY,
        WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_MINIMIZEBOX,
        WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
    };

    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CBN_SELCHANGE: i32 = 1;

    const ID_EXE_EDIT: i32 = 101;
    const ID_BROWSE_BTN: i32 = 102;
    const ID_CONSOLE_COMBO: i32 = 103;
    const ID_RES_COMBO: i32 = 104;
    const ID_BTN_LAUNCH: i32 = 201;
    const ID_BTN_SELFTEST: i32 = 202;
    const ID_BTN_BUGREPORT: i32 = 203;
    const ID_BTN_SAVE: i32 = 204;
    const ID_BTN_CLOSE: i32 = 205;
    const ID_STATUS_LBL: i32 = 301;

    const ID_WARM_PHASE_LBL: i32 = 401;
    const ID_WARM_PROGRESS: i32 = 402;
    const ID_WARM_DETAIL_LBL: i32 = 403;
    const ID_WARM_SKIP_BTN: i32 = 404;
    const ID_WARM_CANCEL_BTN: i32 = 405;
    const ID_WARM_SKIP_TIMER: usize = 1;
    const SKIP_UNLOCK_SECS: u8 = 5;

    const WM_WARM_PROGRESS: u32 = WM_APP + 1;
    const WM_WARM_DONE: u32 = WM_APP + 2;

    const WARM_DONE_COMPLETE: usize = 0;
    const WARM_DONE_CANCELLED: usize = 2;

    struct WarmUpdate {
        phase: u8,
        done: usize,
        total: usize,
        detail: String,
    }

    struct WarmState {
        phase_lbl: HWND,
        progress: HWND,
        detail_lbl: HWND,
        btn_skip: HWND,
        child: Arc<Mutex<Option<Child>>>,
        outcome: Arc<Mutex<Option<bool>>>,
        elapsed_secs: u32,
        phase: u8,
        skip_unlock_left: u8,
        skip_unlocked: bool,
    }

    struct State {
        font: HFONT,
        exe_edit: HWND,
        console_combo: HWND,
        res_combo: HWND,
        status_lbl: HWND,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn settings_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("victory").join("launcher.ini")
    }

    fn default_exe_path() -> String {
        if let Ok(cfg) = victory_core::Config::load()
            && let Some(dir) = cfg.game_dir
        {
            let cand = dir.join("game_scarlett_master.exe");
            if cand.exists() {
                return cand.display().to_string();
            }
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
                        return p.display().to_string();
                    }
                }
            }
        }
        if let Ok(cur) = std::env::current_exe()
            && let Some(dir) = cur.parent()
        {
            let cand = dir.join("game_scarlett_master.exe");
            if cand.exists() {
                return cand.display().to_string();
            }
        }
        String::new()
    }

    #[derive(Clone)]
    struct Settings {
        exe: String,
        console_idx: i32,
        res_idx: i32,
    }

    impl Default for Settings {
        fn default() -> Self {
            Self {
                exe: default_exe_path(),
                console_idx: 0,
                res_idx: 0,
            }
        }
    }

    fn load_settings() -> Settings {
        let mut s = Settings::default();
        let Ok(txt) = std::fs::read_to_string(settings_path()) else {
            return s;
        };
        for line in txt.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                match k.trim() {
                    "exe" if !v.is_empty() => s.exe = v.to_owned(),
                    "console" => s.console_idx = v.parse().unwrap_or(0),
                    "res" => s.res_idx = v.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        s
    }

    fn save_settings(s: &Settings) {
        let p = settings_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let body = format!(
            "exe={}\nconsole={}\nres={}\n",
            s.exe, s.console_idx, s.res_idx,
        );
        let _ = std::fs::write(p, body);
    }

    unsafe fn get_text(hwnd: HWND) -> String {
        // SAFETY: `hwnd` is a valid edit control handle in this window.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        // SAFETY: `buf` has capacity `len + 1`.
        let got = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }

    unsafe fn set_text(hwnd: HWND, text: &str) {
        let w = wide(text);
        // SAFETY: `w` is NUL-terminated UTF-16.
        unsafe { SetWindowTextW(hwnd, w.as_ptr()) };
    }

    unsafe fn read_ui(st: &State) -> Settings {
        // SAFETY: controls belong to the live launcher window.
        unsafe {
            let _ = (BM_GETCHECK, BM_SETCHECK);
            Settings {
                exe: get_text(st.exe_edit).trim().to_owned(),
                console_idx: SendMessageW(st.console_combo, CB_GETCURSEL, 0, 0) as i32,
                res_idx: SendMessageW(st.res_combo, CB_GETCURSEL, 0, 0) as i32,
            }
        }
    }

    unsafe fn browse_exe(owner: HWND, edit: HWND) {
        let mut buf = vec![0u16; 1024];
        let filter = wide("Executables (*.exe)\0*.exe\0All Files (*.*)\0*.*\0");
        let title = wide("Select Title Executable");
        // SAFETY: zeroed `OPENFILENAMEW` with exact `lStructSize` and valid UTF-16 buffers.
        unsafe {
            let mut ofn: OPENFILENAMEW = std::mem::zeroed();
            ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
            ofn.hwndOwner = owner;
            ofn.lpstrFilter = filter.as_ptr();
            ofn.lpstrFile = buf.as_mut_ptr();
            ofn.nMaxFile = buf.len() as u32;
            ofn.lpstrTitle = title.as_ptr();
            ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
            if GetOpenFileNameW(&mut ofn) != 0 {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let path = String::from_utf16_lossy(&buf[..end]);
                set_text(edit, &path);
            }
        }
    }

    fn msg_box(owner: HWND, title: &str, text: &str, icon: u32) {
        let t = wide(title);
        let m = wide(text);
        // SAFETY: both strings are NUL-terminated UTF-16.
        unsafe { MessageBoxW(owner, m.as_ptr(), t.as_ptr(), icon) };
    }

    fn export_bug_report(s: &Settings) -> Result<PathBuf> {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let out = std::env::temp_dir().join(format!("nvictory-bugreport-{ts}.txt"));
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let avx2 = std::arch::is_x86_feature_detected!("avx2");
        let console = if s.console_idx == 1 { "series-s" } else { "series-x" };
        let res = if s.console_idx == 1 {
            "series-s (1080p)"
        } else {
            match s.res_idx {
                1 => "4k native (dlss off)",
                2 => "4k + dlss quality",
                _ => "1440 (default)",
            }
        };
        let mut report = format!(
            "NVIctory Bug Report\n===================\nCPU logical threads: {cores}\nAVX2: {avx2}\nConsole: {console}\nOutput: {res}\n",
        );
        if let Ok(cfg) = victory_core::Config::load() {
            let crashes = cfg.data_dir.join("7952987A").join("crashes.log");
            if let Ok(text) = std::fs::read_to_string(&crashes) {
                report.push_str("\n--- crashes.log (tail, redacted) ---\n");
                let user = std::env::var("USERNAME").unwrap_or_default();
                for line in text.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
                    let clean = if user.is_empty() {
                        line.to_owned()
                    } else {
                        line.replace(&user, "<USER>")
                    };
                    report.push_str(&clean);
                    report.push('\n');
                }
            }
        }
        std::fs::write(&out, report)?;
        Ok(out)
    }

    fn stop_child(child: &Arc<Mutex<Option<Child>>>) {
        if let Ok(mut guard) = child.lock()
            && let Some(mut c) = guard.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Uses `nvictory.exe` beside `current_exe()` so NVIDIA's `victory.exe` driver profile stall is bypassed.
    fn launch_exe_path(cur: &Path) -> PathBuf {
        let Some(dir) = cur.parent() else {
            return cur.to_path_buf();
        };
        if cur.file_name().is_some_and(|n| n.eq_ignore_ascii_case("nvictory.exe")) {
            return cur.to_path_buf();
        }
        let alias = dir.join("nvictory.exe");
        let stale = match (std::fs::metadata(cur), std::fs::metadata(&alias)) {
            (Ok(src), Ok(dst)) => {
                let src_t = src.modified().ok();
                let dst_t = dst.modified().ok();
                dst.len() != src.len() || dst_t < src_t
            }
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if stale && std::fs::copy(cur, &alias).is_err() {
            return cur.to_path_buf();
        }
        if alias.is_file() { alias } else { cur.to_path_buf() }
    }

    fn apply_config_env(cmd: &mut Command) {
        if let Ok(cfg) = victory_core::Config::load() {
            if let Some(src) = cfg.source
                && std::env::var_os("VICTORY_CONFIG").is_none()
            {
                cmd.env("VICTORY_CONFIG", src);
            }
            if std::env::var_os("VICTORY_CACHE_DIR").is_none() {
                cmd.env("VICTORY_CACHE_DIR", &cfg.cache_dir);
            }
            if std::env::var_os("VICTORY_DATA_DIR").is_none() {
                cmd.env("VICTORY_DATA_DIR", &cfg.data_dir);
            }
        }
    }

    fn spawn_game(owner: HWND, s: &Settings) {
        let Ok(cur) = std::env::current_exe() else {
            msg_box(owner, "NVIctory", "Failed to locate current executable.", MB_ICONERROR);
            return;
        };
        let exe = launch_exe_path(&cur);
        let args = super::build_play_args(&s.exe, s.console_idx, s.res_idx);
        let mut cmd = Command::new(exe);
        cmd.args(&args)
            .env("VICTORY_SKIP_WARM_DIALOG", "1")
            .creation_flags(CREATE_NEW_CONSOLE);
        apply_config_env(&mut cmd);
        match cmd.spawn() {
            Ok(_) => {
                // SAFETY: launcher window is closed once game process starts.
                unsafe { DestroyWindow(owner) };
            }
            Err(e) => {
                msg_box(owner, "NVIctory", &format!("Failed to launch game: {e}"), MB_ICONERROR);
            }
        }
    }

    #[derive(Clone, Copy)]
    struct UiCtx {
        parent: HWND,
        hinst: HINSTANCE,
        font: HFONT,
    }

    unsafe fn make_child(
        ctx: UiCtx,
        class: &str,
        text: &str,
        style: u32,
        rect: [i32; 4],
        id: i32,
    ) -> HWND {
        let [x, y, w, h] = rect;
        let c = wide(class);
        let t = wide(text);
        // SAFETY: parent window handle and UTF-16 strings are valid for creation.
        let child = unsafe {
            CreateWindowExW(
                0,
                c.as_ptr(),
                t.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                w,
                h,
                ctx.parent,
                id as isize as _,
                ctx.hinst,
                null(),
            )
        };
        if !ctx.font.is_null() && !child.is_null() {
            // SAFETY: setting message font on valid child HWND.
            unsafe { SendMessageW(child, WM_SETFONT, ctx.font as WPARAM, 1) };
        }
        child
    }

    fn init_warm_ui() -> (HINSTANCE, HFONT) {
        static INIT: std::sync::Once = std::sync::Once::new();
        // SAFETY: querying current module instance.
        let hinst: HINSTANCE = unsafe { GetModuleHandleW(null()) };
        INIT.call_once(|| {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS,
            };
            // SAFETY: valid struct passed to common controls initialization.
            unsafe { InitCommonControlsEx(&icc) };
            let warm_cls = wide("NVIctoryWarmDialog");
            let warm_wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(warm_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                // SAFETY: loading standard IDC_ARROW cursor.
                hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                lpszMenuName: null(),
                lpszClassName: warm_cls.as_ptr(),
                hIconSm: null_mut(),
            };
            // SAFETY: valid WNDCLASSEXW class registration.
            unsafe { RegisterClassExW(&warm_wc) };
        });
        // SAFETY: querying system message font metrics.
        let font = unsafe {
            let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
            ncm.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
            if SystemParametersInfoW(
                SPI_GETNONCLIENTMETRICS,
                ncm.cbSize,
                (&raw mut ncm).cast(),
                0,
            ) != 0
            {
                CreateFontIndirectW(&ncm.lfMessageFont)
            } else {
                null_mut()
            }
        };
        (hinst, font)
    }

    unsafe fn unlock_skip(ws: &mut WarmState) {
        if ws.skip_unlocked {
            return;
        }
        ws.skip_unlocked = true;
        // SAFETY: valid button handle.
        unsafe {
            set_text(ws.btn_skip, "Skip");
            EnableWindow(ws.btn_skip, 1);
        }
    }

    unsafe extern "system" fn warm_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TIMER => {
                if wparam == ID_WARM_SKIP_TIMER {
                    // SAFETY: reading stored pointer from dialog user data.
                    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WarmState;
                    if !ptr.is_null() {
                        // SAFETY: `ptr` lives until WM_DESTROY frees it.
                        let ws = unsafe { &mut *ptr };
                        ws.elapsed_secs += 1;
                        let title = format!(
                            "NVIctory — Precompiling Shaders & Pipelines ({}s)",
                            ws.elapsed_secs
                        );
                        // SAFETY: valid dialog handle.
                        unsafe { set_text(hwnd, &title) };
                        if !ws.skip_unlocked {
                            if ws.skip_unlock_left > 1 {
                                ws.skip_unlock_left -= 1;
                                let label = format!("Skip ({}s)", ws.skip_unlock_left);
                                // SAFETY: valid button handle.
                                unsafe { set_text(ws.btn_skip, &label) };
                            } else {
                                // SAFETY: valid button handle.
                                unsafe { unlock_skip(ws) };
                            }
                        }
                    }
                }
                0
            }
            WM_COMMAND => {
                let id = (wparam & 0xffff) as i32;
                // SAFETY: reading stored pointer from dialog user data.
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WarmState;
                if !ptr.is_null() {
                    // SAFETY: `ptr` lives until WM_DESTROY.
                    let ws = unsafe { &mut *ptr };
                    match id {
                        ID_WARM_SKIP_BTN => {
                            if ws.skip_unlocked {
                                if let Ok(mut g) = ws.outcome.lock() {
                                    *g = Some(true);
                                }
                                stop_child(&ws.child);
                                // SAFETY: closing modal precompile dialog on Skip.
                                unsafe { DestroyWindow(hwnd) };
                            }
                        }
                        ID_WARM_CANCEL_BTN => {
                            if let Ok(mut g) = ws.outcome.lock() {
                                *g = Some(false);
                            }
                            stop_child(&ws.child);
                            // SAFETY: closing dialog on Cancel.
                            unsafe { DestroyWindow(hwnd) };
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_CLOSE => {
                // SAFETY: reading stored pointer from dialog user data.
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WarmState;
                if !ptr.is_null() {
                    // SAFETY: `ptr` lives until WM_DESTROY.
                    let ws = unsafe { &*ptr };
                    if let Ok(mut g) = ws.outcome.lock() {
                        *g = Some(false);
                    }
                    stop_child(&ws.child);
                }
                // SAFETY: closing dialog on WM_CLOSE.
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_WARM_PROGRESS => {
                let raw = lparam as *mut WarmUpdate;
                if !raw.is_null() {
                    // SAFETY: allocated with Box::into_raw by reader thread.
                    let upd = unsafe { Box::from_raw(raw) };
                    // SAFETY: reading dialog pointer.
                    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WarmState;
                    if !ptr.is_null() {
                        // SAFETY: `ptr` lives until WM_DESTROY.
                        let ws = unsafe { &mut *ptr };
                        let pct = if upd.phase >= 2 {
                            (500 + ((upd.done as u64) * 500 / (upd.total.max(1) as u64))).min(1000)
                        } else {
                            ((upd.done as u64) * 500 / (upd.total.max(1) as u64)).min(500)
                        } as usize;
                        // SAFETY: valid progress bar and label handles.
                        unsafe {
                            SendMessageW(ws.progress, PBM_SETPOS, pct, 0);
                            set_text(ws.detail_lbl, &upd.detail);
                        }
                        if upd.phase >= 2 && ws.phase < 2 {
                            ws.phase = 2;
                            // SAFETY: valid phase label handle.
                            unsafe {
                                set_text(
                                    ws.phase_lbl,
                                    "Phase 2/2 (Skippable): Precompiling pipelines...",
                                );
                            }
                        }
                    }
                }
                0
            }
            WM_WARM_DONE => {
                // SAFETY: reading dialog pointer.
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WarmState;
                if !ptr.is_null() {
                    // SAFETY: `ptr` lives until WM_DESTROY.
                    let ws = unsafe { &mut *ptr };
                    let proceed = wparam != WARM_DONE_CANCELLED;
                    if let Ok(mut g) = ws.outcome.lock()
                        && g.is_none()
                    {
                        *g = Some(proceed);
                    }
                    if proceed {
                        // SAFETY: valid progress bar handle.
                        unsafe { SendMessageW(ws.progress, PBM_SETPOS, 1000, 0) };
                    }
                    // SAFETY: closing finished dialog.
                    unsafe { DestroyWindow(hwnd) };
                }
                0
            }
            WM_DESTROY => {
                // SAFETY: stopping timer and taking back ownership of WarmState.
                unsafe { KillTimer(hwnd, ID_WARM_SKIP_TIMER) };
                let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut WarmState;
                if !ptr.is_null() {
                    // SAFETY: boxed during dialog setup.
                    let ws = unsafe { Box::from_raw(ptr) };
                    if ws.outcome.lock().ok().is_none_or(|g| g.is_none()) {
                        if let Ok(mut g) = ws.outcome.lock() {
                            *g = Some(false);
                        }
                        stop_child(&ws.child);
                    }
                }
                0
            }
            // SAFETY: default window handling.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// Shows the shader & pipeline compilation progress dialog; Skip unlocks after 5 seconds.
    pub(crate) fn run_warm_dialog(exe: &Path) -> Result<bool> {
        let Ok(cur) = std::env::current_exe() else {
            return Ok(true);
        };
        let folder = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        let cache_dir = victory_core::Config::load().ok().map(|c| c.cache_dir);
        let warm_args = super::choose_warm_args(cache_dir.as_deref(), &folder);
        let mut cmd = Command::new(cur);
        cmd.args(&warm_args);
        apply_config_env(&mut cmd);
        cmd.env_remove("VICTORY_LOG_FILE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);

        let mut spawned = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => return Ok(true),
        };
        let Some(child_stdout) = spawned.stdout.take() else {
            let _ = spawned.kill();
            let _ = spawned.wait();
            return Ok(true);
        };
        let child_arc = Arc::new(Mutex::new(Some(spawned)));

        let (hinst, font) = init_warm_ui();
        let win_w = 480;
        let win_h = 172;
        // SAFETY: reading primary monitor dimensions.
        let (x, y) = unsafe {
            let scr_w = GetSystemMetrics(SM_CXSCREEN);
            let scr_h = GetSystemMetrics(SM_CYSCREEN);
            ((scr_w - win_w) / 2, (scr_h - win_h) / 2)
        };

        let cls = wide("NVIctoryWarmDialog");
        let title = wide("NVIctory — Precompiling Shaders & Pipelines (0s)");
        // SAFETY: creating centered modal progress dialog.
        let dlg = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                x,
                y,
                win_w,
                win_h,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            )
        };
        if dlg.is_null() {
            stop_child(&child_arc);
            if !font.is_null() {
                // SAFETY: freeing font resource.
                unsafe { DeleteObject(font) };
            }
            return Ok(true);
        }

        let ctx = UiCtx { parent: dlg, hinst, font };
        // SAFETY: creating child controls inside valid `dlg`.
        let (phase_lbl, progress, detail_lbl, btn_skip) = unsafe {
            let phase_lbl = make_child(
                ctx,
                "STATIC",
                "Phase 1/2: Precompiling shaders into cache...",
                0,
                [16, 14, 432, 20],
                ID_WARM_PHASE_LBL,
            );
            let progress = make_child(
                ctx,
                "msctls_progress32",
                "",
                PBS_SMOOTH,
                [16, 40, 432, 22],
                ID_WARM_PROGRESS,
            );
            SendMessageW(progress, PBM_SETRANGE32, 0, 1000);
            let detail_lbl = make_child(
                ctx,
                "STATIC",
                "Scanning shader containers...",
                0,
                [16, 68, 432, 18],
                ID_WARM_DETAIL_LBL,
            );
            let btn_skip = make_child(
                ctx,
                "BUTTON",
                &format!("Skip ({SKIP_UNLOCK_SECS}s)"),
                BS_DEFPUSHBUTTON as u32 | WS_TABSTOP,
                [226, 96, 128, 28],
                ID_WARM_SKIP_BTN,
            );
            EnableWindow(btn_skip, 0);
            make_child(
                ctx,
                "BUTTON",
                "Cancel",
                WS_TABSTOP,
                [362, 96, 86, 28],
                ID_WARM_CANCEL_BTN,
            );
            (phase_lbl, progress, detail_lbl, btn_skip)
        };

        let outcome = Arc::new(Mutex::new(None));
        let ws = Box::new(WarmState {
            phase_lbl,
            progress,
            detail_lbl,
            btn_skip,
            child: child_arc.clone(),
            outcome: outcome.clone(),
            elapsed_secs: 0,
            phase: 1,
            skip_unlock_left: SKIP_UNLOCK_SECS,
            skip_unlocked: false,
        });
        // SAFETY: storing state pointer, starting 1s countdown timer, showing dialog.
        unsafe {
            SetWindowLongPtrW(dlg, GWLP_USERDATA, Box::into_raw(ws) as isize);
            SetTimer(dlg, ID_WARM_SKIP_TIMER, 1000, None);
            ShowWindow(dlg, SW_SHOW);
        }

        let dlg_raw = dlg as usize;
        std::thread::spawn(move || {
            let reader = BufReader::new(child_stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(ev) = super::parse_preload_line(&line) {
                    let boxed = Box::into_raw(Box::new(WarmUpdate {
                        phase: ev.phase,
                        done: ev.done,
                        total: ev.total,
                        detail: ev.detail,
                    }));
                    // SAFETY: posting update to dialog window handle; frees on failure.
                    let ok = unsafe {
                        PostMessageW(dlg_raw as HWND, WM_WARM_PROGRESS, 0, boxed as LPARAM)
                    };
                    if ok == 0 {
                        // SAFETY: receiver rejected pointer, free here.
                        let _ = unsafe { Box::from_raw(boxed) };
                        break;
                    }
                }
            }
            if let Ok(mut g) = child_arc.lock()
                && let Some(mut c) = g.take()
            {
                let _ = c.wait();
            }
            // SAFETY: signaling completion to dialog if still open.
            unsafe { PostMessageW(dlg_raw as HWND, WM_WARM_DONE, WARM_DONE_COMPLETE, 0) };
        });

        // SAFETY: standard Win32 dialog message loop until `outcome` resolves.
        unsafe {
            let mut msg_st: MSG = std::mem::zeroed();
            while outcome.lock().ok().is_none_or(|g| g.is_none())
                && GetMessageW(&mut msg_st, null_mut(), 0, 0) > 0
            {
                if IsDialogMessageW(dlg, &msg_st) == 0 {
                    TranslateMessage(&msg_st);
                    DispatchMessageW(&msg_st);
                }
            }
            if !font.is_null() {
                DeleteObject(font);
            }
        }

        let proceed = outcome.lock().ok().and_then(|g| *g).unwrap_or(true);
        Ok(proceed)
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_COMMAND => {
                let id = (wparam & 0xffff) as i32;
                let code = ((wparam >> 16) & 0xffff) as i32;
                // SAFETY: reading launcher state pointer.
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const State;
                if !ptr.is_null() {
                    // SAFETY: `ptr` lives until WM_DESTROY.
                    let st = unsafe { &*ptr };
                    match id {
                        ID_CONSOLE_COMBO if code == CBN_SELCHANGE => {
                            // SAFETY: updating Resolution dropdown enabled state for Series X vs Series S.
                            unsafe {
                                let idx = SendMessageW(st.console_combo, CB_GETCURSEL, 0, 0) as i32;
                                EnableWindow(st.res_combo, i32::from(idx != 1));
                            }
                        }
                        // SAFETY: valid handles inside launcher window.
                        ID_BROWSE_BTN => unsafe { browse_exe(hwnd, st.exe_edit) },
                        ID_BTN_LAUNCH => {
                            // SAFETY: reading child controls.
                            let s = unsafe { read_ui(st) };
                            if s.exe.is_empty() || !Path::new(&s.exe).exists() {
                                msg_box(
                                    hwnd,
                                    "NVIctory",
                                    "Please select a valid title executable (e.g. game_scarlett_master.exe).",
                                    MB_ICONWARNING,
                                );
                            } else {
                                save_settings(&s);
                                // SAFETY: hiding launcher during precompilation dialog.
                                unsafe { ShowWindow(hwnd, SW_HIDE) };
                                let proceed = run_warm_dialog(Path::new(&s.exe)).unwrap_or(true);
                                if proceed {
                                    spawn_game(hwnd, &s);
                                } else {
                                    // SAFETY: restoring launcher if user cancelled precompilation.
                                    unsafe { ShowWindow(hwnd, SW_SHOW) };
                                }
                            }
                        }
                        ID_BTN_SELFTEST => {
                            if let Ok(cur) = std::env::current_exe() {
                                let arg = format!("/k \"{}\" selftest", cur.display());
                                let _ = Command::new("cmd.exe").raw_arg(&arg).spawn();
                            }
                        }
                        ID_BTN_BUGREPORT => {
                            // SAFETY: reading child controls.
                            let s = unsafe { read_ui(st) };
                            match export_bug_report(&s) {
                                Ok(path) => {
                                    // SAFETY: valid label handle.
                                    unsafe {
                                        set_text(
                                            st.status_lbl,
                                            &format!("Saved report: {}", path.display()),
                                        );
                                    }
                                    let _ = Command::new("explorer.exe")
                                        .arg(format!("/select,{}", path.display()))
                                        .spawn();
                                }
                                Err(e) => {
                                    msg_box(
                                        hwnd,
                                        "NVIctory",
                                        &format!("Export failed: {e}"),
                                        MB_ICONERROR,
                                    );
                                }
                            }
                        }
                        ID_BTN_SAVE => {
                            // SAFETY: reading child controls.
                            let s = unsafe { read_ui(st) };
                            save_settings(&s);
                            // SAFETY: valid label handle.
                            unsafe { set_text(st.status_lbl, "Settings saved.") };
                        }
                        // SAFETY: closing launcher window.
                        ID_BTN_CLOSE => unsafe {
                            DestroyWindow(hwnd);
                        },
                        _ => {}
                    }
                }
                0
            }
            WM_DESTROY => {
                // SAFETY: taking back launcher State box and quitting message loop.
                unsafe {
                    let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut State;
                    if !ptr.is_null() {
                        let st = Box::from_raw(ptr);
                        if !st.font.is_null() {
                            DeleteObject(st.font);
                        }
                    }
                    PostQuitMessage(0);
                }
                0
            }
            // SAFETY: default window handling.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn run_window() -> Result<()> {
        // SAFETY: standard Win32 window creation and message pump.
        unsafe {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS,
            };
            InitCommonControlsEx(&icc);

            let hinst: HINSTANCE = GetModuleHandleW(null());
            let class_name = wide("NVIctoryLauncher");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&wc);

            let win_w = 560;
            let win_h = 276;
            let scr_w = GetSystemMetrics(SM_CXSCREEN);
            let scr_h = GetSystemMetrics(SM_CYSCREEN);
            let x = (scr_w - win_w) / 2;
            let y = (scr_h - win_h) / 2;

            let title = wide("NVIctory Launcher");
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                x,
                y,
                win_w,
                win_h,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            anyhow::ensure!(!hwnd.is_null(), "CreateWindowExW failed for NVIctoryLauncher");

            let font = {
                let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
                ncm.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
                if SystemParametersInfoW(
                    SPI_GETNONCLIENTMETRICS,
                    ncm.cbSize,
                    (&raw mut ncm).cast(),
                    0,
                ) != 0
                {
                    CreateFontIndirectW(&ncm.lfMessageFont)
                } else {
                    null_mut()
                }
            };

            let ctx = UiCtx { parent: hwnd, hinst, font };
            let cfg = load_settings();

            make_child(ctx, "STATIC", "Title Executable:", 0, [14, 18, 120, 20], 0);
            let exe_edit = make_child(
                ctx,
                "EDIT",
                &cfg.exe,
                0x0080 | WS_TABSTOP | 0x0080_0000,
                [14, 40, 424, 24],
                ID_EXE_EDIT,
            );
            make_child(
                ctx,
                "BUTTON",
                "Browse...",
                WS_TABSTOP,
                [446, 39, 86, 26],
                ID_BROWSE_BTN,
            );

            make_child(ctx, "STATIC", "Console Profile:", 0, [14, 80, 110, 20], 0);
            let console_combo = make_child(
                ctx,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32 | WS_VSCROLL | WS_TABSTOP,
                [128, 77, 136, 120],
                ID_CONSOLE_COMBO,
            );
            for opt in ["Xbox Series X", "Xbox Series S"] {
                let w = wide(opt);
                SendMessageW(console_combo, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
            SendMessageW(
                console_combo,
                CB_SETCURSEL,
                cfg.console_idx.clamp(0, 1) as WPARAM,
                0,
            );

            make_child(ctx, "STATIC", "Resolution:", 0, [280, 80, 74, 20], 0);
            let res_combo = make_child(
                ctx,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32 | WS_VSCROLL | WS_TABSTOP,
                [358, 77, 174, 120],
                ID_RES_COMBO,
            );
            for opt in ["1440p (Default)", "4K Native (No DLSS)", "4K + DLSS Quality"] {
                let w = wide(opt);
                SendMessageW(res_combo, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
            SendMessageW(
                res_combo,
                CB_SETCURSEL,
                cfg.res_idx.clamp(0, 2) as WPARAM,
                0,
            );
            EnableWindow(res_combo, i32::from(cfg.console_idx.clamp(0, 1) != 1));

            make_child(
                ctx,
                "STATIC",
                "Configure console, resolution, upscaler, and Frame Generation above before launching.",
                0,
                [14, 118, 518, 20],
                0,
            );

            make_child(
                ctx,
                "BUTTON",
                "Launch Game",
                BS_DEFPUSHBUTTON as u32 | WS_TABSTOP,
                [14, 158, 114, 28],
                ID_BTN_LAUNCH,
            );
            make_child(
                ctx,
                "BUTTON",
                "RTX Self-Test",
                WS_TABSTOP,
                [136, 158, 102, 28],
                ID_BTN_SELFTEST,
            );
            make_child(
                ctx,
                "BUTTON",
                "Export Bug Report",
                WS_TABSTOP,
                [246, 158, 126, 28],
                ID_BTN_BUGREPORT,
            );
            make_child(
                ctx,
                "BUTTON",
                "Save",
                WS_TABSTOP,
                [380, 158, 72, 28],
                ID_BTN_SAVE,
            );
            make_child(
                ctx,
                "BUTTON",
                "Close",
                WS_TABSTOP,
                [460, 158, 72, 28],
                ID_BTN_CLOSE,
            );

            let status_lbl = make_child(
                ctx,
                "STATIC",
                "Ready. Clicking Launch opens shader precompilation (skippable after 5s).",
                0,
                [14, 198, 518, 20],
                ID_STATUS_LBL,
            );

            let st = Box::new(State {
                font,
                exe_edit,
                console_combo,
                res_combo,
                status_lbl,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);

            ShowWindow(hwnd, SW_SHOW);

            let mut msg_st: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg_st, null_mut(), 0, 0) > 0 {
                if IsDialogMessageW(hwnd, &msg_st) == 0 {
                    TranslateMessage(&msg_st);
                    DispatchMessageW(&msg_st);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_args_use_only_safe_console_and_resolution_flags() {
        assert_eq!(
            build_play_args("C:\\Game\\title.exe", 0, 0),
            vec!["play", "C:\\Game\\title.exe", "--res", "1440"]
        );
        assert_eq!(
            build_play_args("C:\\Game\\title.exe", 0, 1),
            vec!["play", "C:\\Game\\title.exe", "--res", "4k", "--dlss", "off"]
        );
        assert_eq!(
            build_play_args("C:\\Game\\title.exe", 0, 2),
            vec!["play", "C:\\Game\\title.exe", "--res", "4k", "--dlss", "quality"]
        );
        assert_eq!(
            build_play_args("C:\\Game\\title.exe", 1, 1),
            vec!["play", "C:\\Game\\title.exe", "--series-s"]
        );
    }

    #[test]
    fn preload_stdout_parser_tracks_both_phases() {
        assert_eq!(
            parse_preload_line("1000 shaders in the cache, 3 s"),
            Some(WarmProgressEvent {
                phase: 1,
                done: 50,
                total: 1000,
                detail: "1000 shaders in the cache, 3 s".to_owned(),
            })
        );
        assert_eq!(
            parse_preload_line("1200 pipelines known, 200 made before (abc, on RTX); 1000 to make, 8 processes"),
            Some(WarmProgressEvent {
                phase: 2,
                done: 0,
                total: 1000,
                detail: "1200 pipelines known, 200 made before (abc, on RTX); 1000 to make, 8 processes".to_owned(),
            })
        );
        assert_eq!(
            parse_preload_line("500 of 1000 in the library, 4 s"),
            Some(WarmProgressEvent {
                phase: 2,
                done: 500,
                total: 1000,
                detail: "500 of 1000 in the library, 4 s".to_owned(),
            })
        );
    }

    #[test]
    fn choose_warm_args_prefers_fast_used_when_cache_seeded() {
        let tmp = std::env::temp_dir().join(format!("victory-launcher-warm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let game = tmp.join("game");
        let cache = tmp.join("cache");
        assert_eq!(
            choose_warm_args(Some(&cache), &game),
            vec!["preload".to_owned(), game.to_string_lossy().into_owned()]
        );
        std::fs::create_dir_all(cache.join("pipelines")).unwrap();
        std::fs::write(cache.join("pipelines").join("early-pipelines.txt"), "abc\n").unwrap();
        std::fs::write(cache.join("pipelines").join("known-pipelines.bin"), b"x").unwrap();
        assert_eq!(
            choose_warm_args(Some(&cache), &game),
            vec!["warm".to_owned(), "--library-only".to_owned()]
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
