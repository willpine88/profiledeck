use crate::{
    profiles::{Browser, Profile},
    toolbar::PROFILE_COLORS,
};
use std::{
    ffi::OsStr,
    io::Write,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::StructuredStorage::*, Threading::*},
        UI::{Shell::PropertiesSystem::*, WindowsAndMessaging::*},
    },
    core::{BOOL, GUID},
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
    deadline: Instant,
    browser: Browser,
}

#[derive(Default)]
pub struct StartupPages(Vec<PathBuf>);

impl StartupPages {
    fn create(&mut self) -> std::io::Result<(String, PathBuf, std::fs::File)> {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let title = format!(
            "ProfileDeck {}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(format!("{title}.html"));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        self.0.push(path.clone());
        Ok((title, path, file))
    }
}

impl Drop for StartupPages {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Pending {
    pub fn launch(
        profile: &Profile,
        slot: usize,
        pages: &mut StartupPages,
    ) -> Result<Self, String> {
        let Some(exe) = executable(profile.browser) else {
            return Err(format!("{} is not installed.", profile.browser.name()));
        };
        let (title, path, mut page) = pages.create().map_err(|e| e.to_string())?;
        let pending = Self {
            title,
            deadline: Instant::now() + Duration::from_secs(35),
            browser: profile.browser,
        };
        let url = url::Url::from_file_path(&path)
            .map_err(|()| "Could not create the browser startup URL.")?;
        write!(page, r##"<!doctype html><html lang="en"><meta charset="utf-8"><title>{}</title><style>
          :root {{color-scheme:dark;--accent:#{:06x};font:14px/1.5 "Segoe UI Variable","Segoe UI",sans-serif;color:#eff4fd;background:#131a25}}
          * {{box-sizing:border-box}} body {{margin:0;min-height:100vh;padding:22px;display:grid;place-items:center;
          background:radial-gradient(ellipse at 95% 0%,color-mix(in srgb,var(--accent) 15%,#111925),transparent 72%),#131a25}}
          main {{width:min(100%,350px)}} small {{color:var(--accent);font-weight:700;letter-spacing:.13em}}
          h1 {{margin:5px 0 1px;font-size:clamp(26px,8vw,40px);line-height:1.1;letter-spacing:-.035em}}
          p {{margin:0;color:#b8c6d9}} form {{display:flex;gap:10px;margin-top:16px;padding:7px 10px;background:#202a39;border:1px solid #3d4a60;border-radius:7px}}
          form:focus-within {{border-color:var(--accent)}} input {{width:100%;background:transparent;border:0;outline:0;color:inherit;font:inherit}}
          </style><main><small>◆ &nbsp; BROWSER WORKSPACE · {:02}</small><h1>Profile {}</h1>
          <p>Browsing with your existing {} session.</p><form action="https://www.bing.com/search">
          <span aria-hidden="true">&#8981;</span><input type="search" name="q" aria-label="Search with Bing" placeholder="Search with Bing" required>
          </form></main>"##, pending.title, PROFILE_COLORS[slot], slot + 1, slot + 1, profile.browser.name()).map_err(|e| e.to_string())?;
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
            let mut title = [0; 256];
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() || !is_browser_window(hwnd) {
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

pub fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

pub fn process_exited(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(process) => {
                let mut code = 0;
                let result = GetExitCodeProcess(process, &mut code).is_ok();
                let _ = CloseHandle(process);
                result && code != STILL_ACTIVE.0 as u32
            }
            Err(error) => {
                error.code() == windows::core::HRESULT::from_win32(ERROR_INVALID_PARAMETER.0)
            }
        }
    }
}

pub fn is_browser_window(hwnd: HWND) -> bool {
    let mut class = [0; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut class) };
    String::from_utf16_lossy(&class[..n as usize]) == "Chrome_WidgetWin_1"
}

pub fn profile_app_id(hwnd: HWND) -> Option<String> {
    const APP_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid: 5,
    };
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let mut value = store.GetValue(&APP_ID).ok()?;
        let mut text = [0; 512];
        let result = PropVariantToString(&value, &mut text);
        let _ = PropVariantClear(&mut value);
        let len = text.iter().position(|&c| c == 0)?;
        (result.is_ok() && len != 0).then(|| String::from_utf16_lossy(&text[..len]))
    }
}

pub fn process_matches(hwnd: HWND, browser: Browser) -> bool {
    let pid = process_id(hwnd);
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
    pub pid: u32,
    owner: HWND,
    style: i32,
    ex_style: i32,
    placement: WINDOWPLACEMENT,
    original_region: Option<HRGN>,
    shape: Option<(i32, i32, i32)>,
}

impl Docked {
    fn popup_style(style: i32) -> i32 {
        let strip =
            WS_CHILD | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
        (style & !strip.0 as i32) | WS_POPUP.0 as i32
    }

    fn tool_style(style: i32) -> i32 {
        (style & !WS_EX_APPWINDOW.0 as i32) | WS_EX_TOOLWINDOW.0 as i32
    }

    pub fn attach(hwnd: HWND, host: HWND) -> windows::core::Result<Self> {
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE);
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
            let pid = process_id(hwnd);
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            GetWindowPlacement(hwnd, &mut placement)?;
            let previous = CreateRectRgn(0, 0, 0, 0);
            let original_region = if GetWindowRgn(hwnd, previous) == RGN_ERROR {
                let _ = DeleteObject(previous.into());
                None
            } else {
                Some(previous)
            };
            let window = Self {
                hwnd,
                pid,
                owner,
                style,
                ex_style,
                placement,
                original_region,
                shape: None,
            };
            if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let _ = ShowWindow(hwnd, SW_HIDE);
            window.ensure_owner(host)?;
            Ok(window)
        }
    }

    pub fn is_live(&self) -> bool {
        self.pid != 0 && process_id(self.hwnd) == self.pid
    }

    pub fn ensure_owner(&self, host: HWND) -> windows::core::Result<bool> {
        unsafe {
            let style = GetWindowLongW(self.hwnd, GWL_STYLE);
            let ex_style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
            let popup = Self::popup_style(style);
            let tool = Self::tool_style(ex_style);
            let reowner = GetWindow(self.hwnd, GW_OWNER).ok() != Some(host);
            let restore = !IsIconic(host).as_bool()
                && (IsIconic(self.hwnd).as_bool() || IsZoomed(self.hwnd).as_bool());
            if style == popup && ex_style == tool && !reowner && !restore {
                return Ok(false);
            }
            SetWindowLongW(self.hwnd, GWL_STYLE, popup);
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, tool);
            if reowner {
                SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, host.0 as isize);
                if GetWindow(self.hwnd, GW_OWNER).ok() != Some(host) {
                    return Err(windows::core::Error::from_thread());
                }
            }
            if restore {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED
                    | SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOOWNERZORDER
                    | SWP_NOACTIVATE,
            )?;
            Ok(true)
        }
    }

    pub fn round(&mut self, width: i32, height: i32, radius: i32) {
        if self.shape == Some((width, height, radius)) {
            return;
        }
        unsafe {
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2);
            if region.is_invalid() {
                return;
            }
            if SetWindowRgn(self.hwnd, Some(region), true) != 0 {
                self.shape = Some((width, height, radius));
            } else {
                let _ = DeleteObject(region.into());
            }
        }
    }
}

impl Drop for Docked {
    fn drop(&mut self) {
        unsafe {
            if !self.is_live() {
                if let Some(region) = self.original_region.take() {
                    let _ = DeleteObject(region.into());
                }
                return;
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, self.owner.0 as isize);
            SetWindowLongW(self.hwnd, GWL_STYLE, self.style);
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, self.ex_style);
            let region = self.original_region.take();
            if SetWindowRgn(self.hwnd, region, true) == 0
                && let Some(region) = region
            {
                let _ = DeleteObject(region.into());
            }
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
            if self.style & WS_VISIBLE.0 as i32 != 0 && !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_page_lives_for_the_session_not_just_the_pending_launch() {
        let mut pages = StartupPages::default();
        let (title, path, mut file) = pages.create().unwrap();
        file.write_all(b"workspace").unwrap();
        drop(file);
        {
            let pending = Pending {
                title,
                deadline: Instant::now(),
                browser: Browser::Chrome,
            };
            assert!(pending.expired());
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"workspace");
        drop(pages);
        assert!(!path.exists());
    }

    #[test]
    fn docked_style_preserves_top_level_input_without_adding_taskbar_buttons() {
        let chrome =
            WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
        let preserved = WS_VISIBLE | WS_CLIPCHILDREN;
        assert_eq!(
            Docked::popup_style((WS_CHILD | chrome | preserved).0 as i32),
            (WS_POPUP | preserved).0 as i32
        );
        assert_eq!(
            Docked::tool_style((WS_EX_APPWINDOW | WS_EX_LAYERED).0 as i32),
            (WS_EX_TOOLWINDOW | WS_EX_LAYERED).0 as i32
        );
    }
}
