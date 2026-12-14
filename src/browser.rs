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
    Win32::{Foundation::*, Graphics::Gdi::*, System::Threading::*, UI::WindowsAndMessaging::*},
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
    pub fn launch(profile: &Profile, slot: usize) -> Result<Self, String> {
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
    original_region: Option<HRGN>,
    shape: Option<(i32, i32, i32)>,
}

impl Docked {
    fn child_style(style: i32) -> i32 {
        let strip =
            WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
        (style & !strip.0 as i32) | WS_CHILD.0 as i32
    }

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
            SetWindowLongW(hwnd, GWL_STYLE, Self::child_style(style));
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
            let previous = CreateRectRgn(0, 0, 0, 0);
            let original_region = if GetWindowRgn(hwnd, previous) == RGN_ERROR {
                let _ = DeleteObject(previous.into());
                None
            } else {
                Some(previous)
            };
            Ok(Self {
                hwnd,
                style,
                ex_style,
                placement,
                original_region,
                shape: None,
            })
        }
    }

    pub fn ensure_parent(&self, host: HWND) -> windows::core::Result<bool> {
        unsafe {
            let style = GetWindowLongW(self.hwnd, GWL_STYLE);
            let child_style = Self::child_style(style);
            let reparent = GetAncestor(self.hwnd, GA_PARENT) != host;
            let restore = IsIconic(self.hwnd).as_bool() || IsZoomed(self.hwnd).as_bool();
            if style == child_style && !reparent && !restore {
                return Ok(false);
            }
            SetWindowLongW(self.hwnd, GWL_STYLE, child_style);
            if reparent {
                let result = SetParent(self.hwnd, Some(host));
                if GetAncestor(self.hwnd, GA_PARENT) != host {
                    return Err(result
                        .err()
                        .unwrap_or_else(windows::core::Error::from_thread));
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
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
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
            if !IsWindow(Some(self.hwnd)).as_bool() {
                if let Some(region) = self.original_region.take() {
                    let _ = DeleteObject(region.into());
                }
                return;
            }
            let _ = SetParent(self.hwnd, None);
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docked_style_removes_top_level_chrome_without_changing_visibility() {
        let chrome =
            WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
        let preserved = WS_VISIBLE | WS_CLIPCHILDREN;
        assert_eq!(
            Docked::child_style((chrome | preserved).0 as i32),
            (WS_CHILD | preserved).0 as i32
        );
    }
}
