//! Classic native Windows launcher for NVIctory (`victory.exe` with no arguments).

use anyhow::Result;

#[cfg(not(windows))]
pub fn run() -> Result<()> {
    anyhow::bail!("The GUI launcher is only available on Windows; use `victory run <exe> --execute`.")
}

#[cfg(windows)]
pub fn run() -> Result<()> {
    win::run_window()
}

#[cfg(windows)]
mod win {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::{null, null_mut};

    use anyhow::Result;
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        COLOR_BTNFACE, CreateFontIndirectW, DeleteObject, HFONT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Controls::{
        ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const ID_EXE_EDIT: i32 = 101;
    const ID_BROWSE_BTN: i32 = 102;
    const ID_CONSOLE_COMBO: i32 = 103;
    const ID_RES_COMBO: i32 = 104;
    const ID_CHK_TICKET: i32 = 105;
    const ID_CHK_LIGHT: i32 = 106;
    const ID_CHK_SYNC: i32 = 107;
    const ID_CHK_AUTOTUNE: i32 = 108;
    const ID_BTN_LAUNCH: i32 = 201;
    const ID_BTN_SELFTEST: i32 = 202;
    const ID_BTN_BUGREPORT: i32 = 203;
    const ID_BTN_SAVE: i32 = 204;
    const ID_BTN_CLOSE: i32 = 205;
    const ID_STATUS_LBL: i32 = 301;
    const BST_UNCHECKED: usize = 0;
    const BST_CHECKED: usize = 1;

    struct State {
        font: HFONT,
        exe_edit: HWND,
        console_combo: HWND,
        res_combo: HWND,
        chk_ticket: HWND,
        chk_light: HWND,
        chk_sync: HWND,
        chk_autotune: HWND,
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
        String::new()
    }

    struct Settings {
        exe: String,
        console_idx: i32,
        res_idx: i32,
        ticket: bool,
        light: bool,
        sync: bool,
        autotune: bool,
    }

    impl Default for Settings {
        fn default() -> Self {
            Self {
                exe: default_exe_path(),
                console_idx: 0,
                res_idx: 0,
                ticket: true,
                light: true,
                sync: true,
                autotune: true,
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
                    "ticket" => s.ticket = v != "0",
                    "light" => s.light = v != "0",
                    "sync" => s.sync = v != "0",
                    "autotune" => s.autotune = v != "0",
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
            "exe={}\nconsole={}\nres={}\nticket={}\nlight={}\nsync={}\nautotune={}\n",
            s.exe,
            s.console_idx,
            s.res_idx,
            i32::from(s.ticket),
            i32::from(s.light),
            i32::from(s.sync),
            i32::from(s.autotune),
        );
        let _ = std::fs::write(p, body);
    }

    unsafe fn get_text(hwnd: HWND) -> String {
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let got = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }

    unsafe fn set_text(hwnd: HWND, text: &str) {
        let w = wide(text);
        unsafe { SetWindowTextW(hwnd, w.as_ptr()) };
    }

    unsafe fn read_ui(st: &State) -> Settings {
        unsafe {
            Settings {
                exe: get_text(st.exe_edit).trim().to_owned(),
                console_idx: SendMessageW(st.console_combo, CB_GETCURSEL, 0, 0) as i32,
                res_idx: SendMessageW(st.res_combo, CB_GETCURSEL, 0, 0) as i32,
                ticket: SendMessageW(st.chk_ticket, BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
                light: SendMessageW(st.chk_light, BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
                sync: SendMessageW(st.chk_sync, BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
                autotune: SendMessageW(st.chk_autotune, BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
            }
        }
    }

    unsafe fn browse_exe(owner: HWND, edit: HWND) {
        let mut buf = vec![0u16; 1024];
        let filter = wide("Executables (*.exe)\0*.exe\0All Files (*.*)\0*.*\0");
        let title = wide("Select Title Executable");
        let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
        if unsafe { GetOpenFileNameW(&mut ofn) } != 0 {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let path = String::from_utf16_lossy(&buf[..end]);
            unsafe { set_text(edit, &path) };
        }
    }

    fn msg_box(owner: HWND, title: &str, text: &str, icon: u32) {
        let t = wide(title);
        let m = wide(text);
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
        let res = match s.res_idx {
            1 => "1920x1080",
            2 => "2560x1440",
            3 => "1280x720",
            _ => "Native",
        };
        let mut report = format!(
            "NVIctory Bug Report\n===================\nCPU logical threads: {cores}\nAVX2: {avx2}\nConsole: {console}\nOutput: {res}\nTICKET={}, LIGHT_REFRESH={}, SYNC_BESIDE={}, AUTOTUNE={}\n",
            s.ticket, s.light, s.sync, s.autotune
        );
        if let Ok(cfg) = victory_core::Config::load() {
            let crashes = cfg.data_dir.join("7952987A").join("crashes.log");
            if let Ok(text) = std::fs::read_to_string(&crashes) {
                report.push_str("\n--- crashes.log (tail, redacted) ---\n");
                for line in text.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
                    let clean = line.replace(&std::env::var("USERNAME").unwrap_or_default(), "<USER>");
                    report.push_str(&clean);
                    report.push('\n');
                }
            }
        }
        std::fs::write(&out, report)?;
        Ok(out)
    }

    fn launch_game(owner: HWND, s: &Settings) {
        if s.exe.is_empty() || !Path::new(&s.exe).exists() {
            msg_box(
                owner,
                "NVIctory",
                "Please select a valid title executable (e.g. game_scarlett_master.exe).",
                MB_ICONWARNING,
            );
            return;
        }
        save_settings(s);
        let Ok(cur) = std::env::current_exe() else {
            msg_box(owner, "NVIctory", "Failed to locate current executable.", MB_ICONERROR);
            return;
        };
        let console = if s.console_idx == 1 { "series-s" } else { "series-x" };
        let mut cmd = Command::new(cur);
        cmd.args(["run", &s.exe, "--console", console, "--execute"]);
        cmd.env("VICTORY_THREAD_TICKET", if s.ticket { "1" } else { "0" });
        cmd.env("VICTORY_LIGHT_REFRESH", if s.light { "1" } else { "0" });
        cmd.env("VICTORY_SYNC_BESIDE", if s.sync { "1" } else { "0" });
        match s.res_idx {
            1 => { cmd.env("VICTORY_OUTPUT", "1920x1080"); }
            2 => { cmd.env("VICTORY_OUTPUT", "2560x1440"); }
            3 => { cmd.env("VICTORY_OUTPUT", "1280x720"); }
            _ => {}
        }
        if s.autotune {
            let cores = std::thread::available_parallelism().map_or(8, |n| n.get());
            if cores <= 12 {
                cmd.env("VICTORY_WIDE_CORES", "4");
            }
        }
        match cmd.spawn() {
            Ok(_) => unsafe { DestroyWindow(owner); },
            Err(e) => msg_box(owner, "NVIctory", &format!("Failed to launch:\n{e}"), MB_ICONERROR),
        }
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
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const State;
                if !ptr.is_null() {
                    let st = unsafe { &*ptr };
                    match id {
                        ID_BROWSE_BTN => unsafe { browse_exe(hwnd, st.exe_edit) },
                        ID_BTN_LAUNCH => {
                            let s = unsafe { read_ui(st) };
                            launch_game(hwnd, &s);
                        }
                        ID_BTN_SELFTEST => {
                            if let Ok(cur) = std::env::current_exe() {
                                let arg = format!("/k \"{}\" selftest", cur.display());
                                let _ = Command::new("cmd.exe").raw_arg(&arg).spawn();
                            }
                        }
                        ID_BTN_BUGREPORT => {
                            let s = unsafe { read_ui(st) };
                            match export_bug_report(&s) {
                                Ok(path) => {
                                    unsafe { set_text(st.status_lbl, &format!("Saved report: {}", path.display())) };
                                    let _ = Command::new("explorer.exe")
                                        .arg(format!("/select,{}", path.display()))
                                        .spawn();
                                }
                                Err(e) => msg_box(hwnd, "NVIctory", &format!("Export failed: {e}"), MB_ICONERROR),
                            }
                        }
                        ID_BTN_SAVE => {
                            let s = unsafe { read_ui(st) };
                            save_settings(&s);
                            unsafe { set_text(st.status_lbl, "Settings saved.") };
                        }
                        ID_BTN_CLOSE => {
                            unsafe { DestroyWindow(hwnd) };
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_DESTROY => {
                let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut State;
                if !ptr.is_null() {
                    let st = unsafe { Box::from_raw(ptr) };
                    if !st.font.is_null() {
                        unsafe { DeleteObject(st.font) };
                    }
                }
                unsafe { PostQuitMessage(0) };
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    #[cfg(windows)]
    trait RawArgExt {
        fn raw_arg(&mut self, s: &str) -> &mut Self;
    }
    impl RawArgExt for Command {
        fn raw_arg(&mut self, s: &str) -> &mut Self {
            std::os::windows::process::CommandExt::raw_arg(self, s)
        }
    }

    pub fn run_window() -> Result<()> {
        unsafe {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES,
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

            let title = wide("NVIctory Launcher");
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                560,
                390,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            anyhow::ensure!(!hwnd.is_null(), "failed to create launcher window");

            let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
            ncm.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
            let font = if SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, ncm.cbSize, (&raw mut ncm).cast(), 0) != 0 {
                CreateFontIndirectW(&ncm.lfMessageFont)
            } else {
                null_mut()
            };

            let make = |cls: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: i32| -> HWND {
                let c = wide(cls);
                let t = wide(text);
                let child = CreateWindowExW(
                    0,
                    c.as_ptr(),
                    t.as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    x,
                    y,
                    w,
                    h,
                    hwnd,
                    id as isize as _,
                    hinst,
                    null(),
                );
                if !font.is_null() && !child.is_null() {
                    SendMessageW(child, WM_SETFONT, font as WPARAM, 1);
                }
                child
            };

            let cfg = load_settings();
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
            let avx2 = if std::arch::is_x86_feature_detected!("avx2") { "AVX2" } else { "No AVX2" };

            make("BUTTON", "Game Executable & System", BS_GROUPBOX as u32, 12, 10, 520, 88, 0);
            make("STATIC", "Title Exe:", 0, 24, 34, 65, 20, 0);
            let exe_edit = make("EDIT", &cfg.exe, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32, 92, 31, 342, 22, ID_EXE_EDIT);
            make("BUTTON", "Browse...", WS_TABSTOP, 442, 30, 78, 24, ID_BROWSE_BTN);
            make("STATIC", &format!("Detected CPU: {cores} threads ({avx2})"), 0, 24, 64, 490, 20, 0);

            make("BUTTON", "Launch Settings", BS_GROUPBOX as u32, 12, 106, 520, 178, 0);
            make("STATIC", "Console:", 0, 24, 132, 80, 20, 0);
            let console_combo = make("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_VSCROLL | WS_TABSTOP, 108, 129, 150, 120, ID_CONSOLE_COMBO);
            for opt in ["Xbox Series X", "Xbox Series S"] {
                let w = wide(opt);
                SendMessageW(console_combo, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
            SendMessageW(console_combo, CB_SETCURSEL, cfg.console_idx.clamp(0, 1) as WPARAM, 0);

            make("STATIC", "Resolution:", 0, 276, 132, 72, 20, 0);
            let res_combo = make("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_VSCROLL | WS_TABSTOP, 352, 129, 168, 140, ID_RES_COMBO);
            for opt in ["Native (Stock)", "1920x1080", "2560x1440", "1280x720"] {
                let w = wide(opt);
                SendMessageW(res_combo, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
            SendMessageW(res_combo, CB_SETCURSEL, cfg.res_idx.clamp(0, 3) as WPARAM, 0);

            let chk_ticket = make("BUTTON", "NVIDIA 2D Warp Fix (VICTORY_THREAD_TICKET — removes shadow bars)", BS_AUTOCHECKBOX as u32 | WS_TABSTOP, 24, 166, 490, 22, ID_CHK_TICKET);
            SendMessageW(chk_ticket, BM_SETCHECK, if cfg.ticket { BST_CHECKED } else { BST_UNCHECKED } as WPARAM, 0);

            let chk_light = make("BUTTON", "Light Refresh (VICTORY_LIGHT_REFRESH)", BS_AUTOCHECKBOX as u32 | WS_TABSTOP, 24, 194, 490, 22, ID_CHK_LIGHT);
            SendMessageW(chk_light, BM_SETCHECK, if cfg.light { BST_CHECKED } else { BST_UNCHECKED } as WPARAM, 0);

            let chk_sync = make("BUTTON", "Parallel Heap Sync (VICTORY_SYNC_BESIDE)", BS_AUTOCHECKBOX as u32 | WS_TABSTOP, 24, 222, 490, 22, ID_CHK_SYNC);
            SendMessageW(chk_sync, BM_SETCHECK, if cfg.sync { BST_CHECKED } else { BST_UNCHECKED } as WPARAM, 0);

            let chk_autotune = make("BUTTON", "Auto-tune worker pools for this CPU", BS_AUTOCHECKBOX as u32 | WS_TABSTOP, 24, 250, 490, 22, ID_CHK_AUTOTUNE);
            SendMessageW(chk_autotune, BM_SETCHECK, if cfg.autotune { BST_CHECKED } else { BST_UNCHECKED } as WPARAM, 0);

            make("BUTTON", "Launch Game", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP, 12, 296, 114, 28, ID_BTN_LAUNCH);
            make("BUTTON", "RTX Self-Test", WS_TABSTOP, 134, 296, 102, 28, ID_BTN_SELFTEST);
            make("BUTTON", "Export Bug Report", WS_TABSTOP, 244, 296, 126, 28, ID_BTN_BUGREPORT);
            make("BUTTON", "Save", WS_TABSTOP, 378, 296, 72, 28, ID_BTN_SAVE);
            make("BUTTON", "Close", WS_TABSTOP, 458, 296, 74, 28, ID_BTN_CLOSE);

            let status_lbl = make("STATIC", "Ready. Primary CLI: scripts\\run.ps1 or victory.exe run <exe> --execute", 0, 14, 330, 518, 20, ID_STATUS_LBL);

            let st = Box::new(State {
                font,
                exe_edit,
                console_combo,
                res_combo,
                chk_ticket,
                chk_light,
                chk_sync,
                chk_autotune,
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
