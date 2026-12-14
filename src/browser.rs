use crate::profiles::{Browser, Profile};
use std::{
    ffi::OsStr,
    io::Write,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::*, System::Threading::*, UI::WindowsAndMessaging::*},
    core::BOOL,
};

fn executable(browser: Browser) -> Option<PathBuf> {
    let relative = match browser {
        Browser::Edge => r"Microsoft\Edge\Application\msedge.exe",
        Browser::Chrome => r"Google\Chrome\Application\chrome.exe",
    };
    ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|root| PathBuf::from(root).join(relative))
        .find(|path| path.is_file())
}

pub fn search(profile: &Profile, query: &str) -> Result<(), String> {
    let exe = executable(profile.browser)
        .ok_or_else(|| format!("{} is not installed.", profile.browser.name()))?;
    let url = url::Url::parse_with_params("https://www.bing.com/search", &[("q", query)])
        .expect("fixed search URL");
    Command::new(exe)
        .arg(format!("--profile-directory={}", profile.directory))
        .arg(url.as_str())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open the search: {error}"))
}

pub struct Pending {
    title: String,
    file: PathBuf,
    deadline: Instant,
    browser: Browser,
}

impl Pending {
    pub fn launch(profile: &Profile) -> Result<Self, String> {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let Some(exe) = executable(profile.browser) else {
            return Err(format!("{} is not installed.", profile.browser.name()));
        };
        let title = format!(
            "ProfileDeck {}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let file = std::env::temp_dir().join(format!("{title}.html"));
        let pending = Self {
            title,
            file,
            deadline: Instant::now() + Duration::from_secs(35),
            browser: profile.browser,
        };
        let url = url::Url::from_file_path(&pending.file)
            .map_err(|()| "Could not create the browser startup URL.")?;
        let mut page = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending.file)
            .map_err(|e| e.to_string())?;
        write!(page, r#"<!doctype html><html lang="en"><meta charset="utf-8"><title>{}</title><style>
          :root {{color-scheme:dark}} body {{background:#151a23;color:#e1e6ef;font:16px system-ui;
          margin:10vh auto;padding:20px;max-width:36rem}} h1 {{color:#f5a764}}
          </style><h1>ProfileDeck</h1><p>Your existing {} profile is ready. Use the browser address bar to start browsing.</p>"#,
          pending.title, profile.browser.name()).map_err(|e| e.to_string())?;
        drop(page);
        Command::new(exe)
            .arg(format!("--profile-directory={}", profile.directory))
            .args(["--new-window", url.as_str()])
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(pending)
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub fn find(&self) -> Option<HWND> {
        struct Match<'a> {
            pending: &'a Pending,
            hwnd: Option<HWND>,
        }
        unsafe extern "system" fn inspect(hwnd: HWND, data: LPARAM) -> BOOL {
            let find = unsafe { &mut *(data.0 as *mut Match<'_>) };
            let mut class = [0; 64];
            let mut title = [0; 256];
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() {
                    return true.into();
                }
                let n = GetClassNameW(hwnd, &mut class);
                if String::from_utf16_lossy(&class[..n as usize]) != "Chrome_WidgetWin_1" {
                    return true.into();
                }
                let n = GetWindowTextW(hwnd, &mut title);
                if !String::from_utf16_lossy(&title[..n as usize])
                    .starts_with(&format!("{} - ", find.pending.title))
                    || !process_matches(hwnd, find.pending.browser)
                {
                    return true.into();
                }
            }
            find.hwnd = Some(hwnd);
            false.into()
        }
        let mut find = Match {
            pending: self,
            hwnd: None,
        };
        let _ = unsafe { EnumWindows(Some(inspect), LPARAM(&mut find as *mut _ as isize)) };
        find.hwnd
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

unsafe fn process_matches(hwnd: HWND, browser: Browser) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let mut buffer = [0; 1024];
    let mut len = buffer.len() as u32;
    let result = unsafe {
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result
    };
    let expected = match browser {
        Browser::Chrome => "chrome.exe",
        Browser::Edge => "msedge.exe",
    };
    result.is_ok()
        && std::path::Path::new(&String::from_utf16_lossy(&buffer[..len as usize]))
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

pub struct Docked {
    pub hwnd: HWND,
    style: i32,
    ex_style: i32,
    placement: WINDOWPLACEMENT,
}

impl Docked {
    pub fn attach(hwnd: HWND, host: HWND) -> windows::core::Result<Self> {
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE);
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            GetWindowPlacement(hwnd, &mut placement)?;
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let strip =
                (WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0 as i32;
            SetWindowLongW(hwnd, GWL_STYLE, (style & !strip) | WS_CHILD.0 as i32);
            SetWindowLongW(
                hwnd,
                GWL_EXSTYLE,
                ex_style & !(WS_EX_APPWINDOW | WS_EX_NOPARENTNOTIFY).0 as i32,
            );
            let result = SetParent(hwnd, Some(host));
            if GetParent(hwnd).ok() != Some(host) {
                SetWindowLongW(hwnd, GWL_STYLE, style);
                SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style);
                let _ = SetWindowPlacement(hwnd, &placement);
                return Err(result
                    .err()
                    .unwrap_or_else(windows::core::Error::from_thread));
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            Ok(Self {
                hwnd,
                style,
                ex_style,
                placement,
            })
        }
    }
}

impl Drop for Docked {
    fn drop(&mut self) {
        unsafe {
            if !IsWindow(Some(self.hwnd)).as_bool() {
                return;
            }
            let _ = SetParent(self.hwnd, None);
            SetWindowLongW(self.hwnd, GWL_STYLE, self.style);
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, self.ex_style);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = SetWindowPlacement(self.hwnd, &self.placement);
        }
    }
}
