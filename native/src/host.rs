use crate::toolbar::{self, Command as DeckCommand, Snapshot, Toolbar};
use nsh_platform_windows::{AppOptions, AppView, Root, set_ui_sets, windows};
use profiledeck::{
    grid::{Layout, SLOT_COUNT, open_slot},
    profiles::{self, Browser, Profile},
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Registry::*, Threading::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use windows_sys::core::BOOL;

const TOOLBAR_HEIGHT: i32 = 114;
const BORDER: i32 = 4;
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);
const CAPTURE_SETTLE: Duration = Duration::from_millis(750);

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

pub(crate) fn report_startup_error(error: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(error).as_ptr(),
            wide("ProfileDeck").as_ptr(),
            MB_ICONERROR,
        );
    }
}

pub(crate) fn run() -> Result<(), Box<dyn std::error::Error>> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    struct Ole;
    impl Drop for Ole {
        fn drop(&mut self) {
            unsafe { OleUninitialize() }
        }
    }
    let _ole = Ole;
    let class = wide("ProfileDeckHost");
    let instance = unsafe { GetModuleHandleW(null()) };
    let class_info = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class_info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            wide("ProfileDeck").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1320,
            880,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error().into());
    }

    let mut host = Host::new(hwnd);
    host.refresh();
    host.publish();
    set_ui_sets(vec![nsh_base::registry()]);
    let toolbar = AppView::new(
        Some(windows::Win32::Foundation::HWND(hwnd)),
        AppOptions {
            app_id: "com.willpine88.profiledeck".into(),
            title: "ProfileDeck".into(),
            ..AppOptions::default()
        },
    )?;
    toolbar.load(Root::of::<Toolbar>().into());
    host.toolbar = Some(toolbar);
    host.arrange();
    HOST.with(|cell| cell.replace(Some(host)));
    unsafe {
        if SetTimer(hwnd, 1, 100, None) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ShowWindow(hwnd, SW_SHOW);
    }
    let mut message = MSG::default();
    let result = loop {
        match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
            0 => break Ok(()),
            -1 => break Err(io::Error::last_os_error().into()),
            _ => unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            },
        }
    };
    HOST.with(|cell| drop(cell.take()));
    result
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_CLOSE => {
            let ready = HOST.with(|cell| {
                let Ok(mut entry) = cell.try_borrow_mut() else {
                    return false;
                };
                let ready = entry.as_mut().is_none_or(Host::restore_all);
                if ready {
                    entry.take();
                }
                ready
            });
            if ready {
                unsafe { DestroyWindow(hwnd) };
            } else {
                report_startup_error(
                    "Could not restore every browser window. Try detaching from Settings before closing.",
                );
            }
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_GETMINMAXINFO => {
            let sizes = unsafe { &mut *(lp as *mut MINMAXINFO) };
            sizes.ptMinTrackSize.x = scale(hwnd, 710);
            sizes.ptMinTrackSize.y = scale(hwnd, 420);
            0
        }
        WM_DPICHANGED => {
            let bounds = unsafe { &*(lp as *const RECT) };
            unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            0
        }
        WM_SIZE | WM_TIMER | WM_LBUTTONDOWN | WM_PAINT => HOST.with(|cell| {
            if let Ok(mut host) = cell.try_borrow_mut() {
                if let Some(host) = host.as_mut() {
                    match message {
                        WM_SIZE => host.arrange(),
                        WM_TIMER => host.tick(),
                        WM_LBUTTONDOWN => {
                            host.click((lp as i16) as i32, ((lp >> 16) as i16) as i32)
                        }
                        WM_PAINT => host.paint(),
                        _ => {}
                    }
                    return 0;
                }
            }
            unsafe { DefWindowProcW(hwnd, message, wp, lp) }
        }),
        _ => unsafe { DefWindowProcW(hwnd, message, wp, lp) },
    }
}

fn scale(hwnd: HWND, units: i32) -> i32 {
    (unsafe { GetDpiForWindow(hwnd) }.max(96) as i32 * units + 48) / 96
}

struct Host {
    hwnd: HWND,
    toolbar: Option<Rc<AppView>>,
    state: Snapshot,
    docked: [Option<Docked>; SLOT_COUNT],
    pending: Option<Pending>,
}

impl Host {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            toolbar: None,
            state: Snapshot::default(),
            docked: std::array::from_fn(|_| None),
            pending: None,
        }
    }

    fn refresh(&mut self) {
        self.state.profiles.clear();
        let Some(local) = env::var_os("LOCALAPPDATA") else {
            self.state.status = "LOCALAPPDATA is not available.".into();
            return;
        };
        let mut errors = Vec::new();
        for browser in Browser::ALL {
            match profiles::scan(browser, Path::new(&local)) {
                Ok(mut profiles) => self.state.profiles.append(&mut profiles),
                Err(_) => errors.push(browser.name()),
            }
        }
        self.state.status = if errors.is_empty() {
            String::new()
        } else {
            format!("Could not read {} profiles.", errors.join(" or "))
        };
    }

    fn publish(&self) {
        toolbar::publish(self.state.clone());
    }

    fn tick(&mut self) {
        let previous = self.state.clone();
        for i in 0..SLOT_COUNT {
            if self.docked[i].as_ref().is_some_and(|dock| !dock.exists()) {
                self.docked[i] = None;
                self.state.slots[i] = None;
            }
        }
        for command in toolbar::drain() {
            match command {
                DeckCommand::Activate(i) => self.activate(i),
                DeckCommand::Layout(layout) => {
                    self.state.layout = layout;
                    self.state.active = self.state.active.min(layout.count() - 1);
                    self.arrange();
                }
                DeckCommand::Launch(profile) => {
                    if self.pending.is_none() {
                        if let Err(error) = self.launch(profile) {
                            self.state.status = error;
                        }
                    }
                }
                DeckCommand::Detach => self.detach(),
                DeckCommand::Refresh => self.refresh(),
            }
        }
        self.capture();

        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(0, &mut info) } != 0 && !info.hwndFocus.is_null() {
            if let Some(i) = self.docked[..self.state.layout.count()]
                .iter()
                .position(|entry| {
                    entry.as_ref().is_some_and(|dock| unsafe {
                        info.hwndFocus == dock.hwnd || IsChild(dock.hwnd, info.hwndFocus) != 0
                    })
                })
            {
                self.state.active = i;
            }
        }
        if self.state != previous {
            self.publish();
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
        }
    }

    fn activate(&mut self, i: usize) {
        self.state.active = i;
        self.reveal(i);
        self.arrange();
        if let Some(dock) = &self.docked[i] {
            unsafe { SetFocus(dock.hwnd) };
        }
    }

    fn reveal(&mut self, i: usize) {
        if i >= self.state.layout.count() {
            self.state.layout = Layout::containing(i);
        }
    }

    fn launch(&mut self, profile: Profile) -> Result<(), String> {
        if !self.state.profiles.contains(&profile) {
            return Err("Refresh profiles and try again.".into());
        }
        let slot = open_slot(
            self.state.active,
            std::array::from_fn(|i| self.docked[i].is_some()),
        )
        .ok_or("All six panes are in use. Detach one first.")?;
        let executable = find_exe(profile.browser)
            .ok_or_else(|| format!("Could not find {}.", profile.browser.exe_name()))?;
        let baseline = chrome_windows()
            .into_iter()
            .map(|w| (w.hwnd, w.pid))
            .collect();
        let child = Command::new(&executable)
            .args(profile.launch_args())
            .spawn()
            .map_err(|error| format!("Could not open {}: {error}", profile.browser.name()))?;
        self.pending = Some(Pending {
            slot,
            profile,
            executable,
            baseline,
            launched_pid: child.id(),
            deadline: Instant::now() + CAPTURE_TIMEOUT,
            candidate: None,
        });
        self.state.pending = true;
        self.state.status = "Opening browser window…".into();
        Ok(())
    }

    fn capture(&mut self) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        let result = match pending.find() {
            Ok(None) => return,
            other => other,
        };
        let pending = self.pending.take().unwrap();
        self.state.pending = false;
        match result.and_then(|w| Docked::attach(w.unwrap(), self.hwnd)) {
            Ok(dock) => {
                self.docked[pending.slot] = Some(dock);
                self.state.slots[pending.slot] = Some(pending.profile);
                self.state.status.clear();
                self.activate(pending.slot);
            }
            Err(error) => self.state.status = error,
        }
    }

    fn detach(&mut self) {
        let i = self.state.active;
        if let Some(dock) = self.docked[i].take() {
            if dock.restore() {
                self.state.slots[i] = None;
                self.state.status = "Returned window to the desktop.".into();
            } else {
                self.docked[i] = Some(dock);
                self.state.status = "Could not return window to the desktop.".into();
            }
        }
    }

    fn restore_all(&mut self) -> bool {
        for (i, entry) in self.docked.iter_mut().enumerate() {
            if entry.as_ref().is_some_and(Docked::restore) {
                *entry = None;
                self.state.slots[i] = None;
            }
        }
        self.publish();
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
        self.docked.iter().all(Option::is_none)
    }

    fn client(&self) -> (RECT, i32) {
        let mut client = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut client) };
        let top = scale(self.hwnd, TOOLBAR_HEIGHT).min(client.bottom);
        (client, top)
    }

    fn arrange(&self) {
        let (client, top) = self.client();
        if let Some(toolbar) = &self.toolbar {
            unsafe { MoveWindow(toolbar.hwnd().0, 0, 0, client.right, top, 1) };
        }
        let border = scale(self.hwnd, BORDER);
        let mut tiles = self.state.layout.tiles(client.right, client.bottom - top);
        for dock in &self.docked {
            let tile = tiles.next();
            if let Some(dock) = dock {
                unsafe {
                    match tile.filter(|r| r.width > 2 * border && r.height > 2 * border) {
                        Some(r) => {
                            SetWindowPos(
                                dock.hwnd,
                                null_mut(),
                                r.x + border,
                                r.y + top + border,
                                r.width - 2 * border,
                                r.height - 2 * border,
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
                            );
                        }
                        None => {
                            ShowWindowAsync(dock.hwnd, SW_HIDE);
                        }
                    }
                }
            }
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn click(&mut self, x: i32, y: i32) {
        let (client, top) = self.client();
        if let Some(i) = self
            .state
            .layout
            .tiles(client.right, client.bottom - top)
            .position(|r| {
                (r.x..r.x + r.width).contains(&x) && (r.y + top..r.y + top + r.height).contains(&y)
            })
        {
            self.activate(i);
            self.publish();
        }
    }

    fn paint(&self) {
        let (client, top) = self.client();
        let mut ps = PAINTSTRUCT::default();
        let dc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        unsafe {
            let background = CreateSolidBrush(0x00241a15);
            FillRect(dc, &ps.rcPaint, background);
            DeleteObject(background);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00cbbaa9);
            SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        }
        for (i, r) in self
            .state
            .layout
            .tiles(client.right, client.bottom - top)
            .enumerate()
        {
            let mut rect = RECT {
                left: r.x + 1,
                top: r.y + top + 1,
                right: r.x + r.width - 1,
                bottom: r.y + top + r.height - 1,
            };
            unsafe {
                let background = CreateSolidBrush(0x00271f18);
                FillRect(dc, &rect, background);
                DeleteObject(background);
                if i == self.state.active {
                    let accent = CreateSolidBrush(0x00f68d47);
                    FrameRect(dc, &rect, accent);
                    InflateRect(&mut rect, -1, -1);
                    FrameRect(dc, &rect, accent);
                    DeleteObject(accent);
                }
                if self.docked[i].is_none() {
                    let mut label = wide(format!(
                        "Pane {}  ·  Choose a profile and select + Add",
                        i + 1
                    ));
                    DrawTextW(
                        dc,
                        label.as_mut_ptr(),
                        (label.len() - 1) as i32,
                        &mut rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
            }
        }
        unsafe { EndPaint(self.hwnd, &ps) };
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.restore_all();
    }
}

struct Pending {
    slot: usize,
    profile: Profile,
    executable: PathBuf,
    baseline: HashSet<(HWND, u32)>,
    launched_pid: u32,
    deadline: Instant,
    candidate: Option<(BrowserWindow, Instant)>,
}

impl Pending {
    fn find(&mut self) -> Result<Option<BrowserWindow>, String> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(format!(
                "{} did not open a detectable new window.",
                self.profile.browser.name()
            ));
        }
        let mut candidates: Vec<_> = chrome_windows()
            .into_iter()
            .filter(|w| !self.baseline.contains(&(w.hwnd, w.pid)))
            .filter(|w| unsafe {
                IsWindowVisible(w.hwnd) != 0 && GetWindow(w.hwnd, GW_OWNER).is_null()
            })
            .filter(|w| process_image(w.pid).is_some_and(|path| same_path(&path, &self.executable)))
            .collect();

        if candidates.iter().any(|w| w.pid == self.launched_pid) {
            candidates.retain(|w| w.pid == self.launched_pid);
        }
        match candidates.as_slice() {
            [] => self.candidate = None,
            [candidate] => match self.candidate {
                Some((previous, since)) if *candidate == previous => {
                    if now.duration_since(since) >= CAPTURE_SETTLE {
                        return Ok(Some(*candidate));
                    }
                }
                _ => self.candidate = Some((*candidate, now)),
            },
            _ => return Err("More than one browser window opened. None were docked.".into()),
        }
        Ok(None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BrowserWindow {
    hwnd: HWND,
    pid: u32,
}

fn chrome_windows() -> Vec<BrowserWindow> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        let mut class = [0u16; 32];
        let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        if len > 0
            && class[..len as usize]
                .iter()
                .copied()
                .eq("Chrome_WidgetWin_1".encode_utf16())
        {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            let windows = unsafe { &mut *(data as *mut Vec<BrowserWindow>) };
            windows.push(BrowserWindow { hwnd, pid });
        }
        1
    }
    let mut windows = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect),
            (&mut windows as *mut Vec<BrowserWindow>) as LPARAM,
        )
    };
    windows
}

fn process_image(pid: u32) -> Option<PathBuf> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut text = vec![0u16; 32_768];
        let mut len = text.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, text.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        (ok != 0).then(|| PathBuf::from(OsString::from_wide(&text[..len as usize])))
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy()),
            _ => false,
        }
}

fn find_exe(browser: Browser) -> Option<PathBuf> {
    let key = wide(format!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{}",
        browser.exe_name()
    ));
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            let mut text = vec![0u16; 32_768];
            let mut size = (text.len() * size_of::<u16>()) as u32;
            let result = unsafe {
                RegGetValueW(
                    root,
                    key.as_ptr(),
                    null(),
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | view,
                    null_mut(),
                    text.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if result == ERROR_SUCCESS {
                let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
                let path = PathBuf::from(OsString::from_wide(&text[..end]));
                if path.is_absolute() && path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    [
        "LOCALAPPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
    ]
    .into_iter()
    .filter_map(env::var_os)
    .map(|root| browser.exe_path(Path::new(&root)))
    .find(|path| path.is_absolute() && path.is_file())
}

struct Docked {
    hwnd: HWND,
    pid: u32,
    style: u32,
    ex_style: u32,
    placement: WINDOWPLACEMENT,
}

impl Docked {
    fn attach(window: BrowserWindow, parent: HWND) -> Result<Self, String> {
        let hwnd = window.hwnd;
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe {
            if GetWindowPlacement(hwnd, &mut placement) == 0 {
                return Err("Browser window closed before docking.".into());
            }
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if style & WS_CHILD != 0 {
                return Err("Browser window is no longer a top-level window.".into());
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let dock = Self {
                hwnd,
                pid: window.pid,
                style,
                ex_style,
                placement,
            };
            if !dock.exists() {
                return Err("Browser window closed before docking.".into());
            }
            if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            let child_style = (style
                & !(WS_POPUP
                    | WS_CAPTION
                    | WS_THICKFRAME
                    | WS_SYSMENU
                    | WS_MINIMIZEBOX
                    | WS_MAXIMIZEBOX
                    | WS_MAXIMIZE
                    | WS_MINIMIZE))
                | WS_CHILD
                | WS_CLIPSIBLINGS;
            let child_ex_style = ex_style
                & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME);
            let result = set_style(hwnd, GWL_STYLE, child_style)
                && set_style(hwnd, GWL_EXSTYLE, child_ex_style)
                && set_parent(hwnd, parent)
                && refresh_frame(hwnd);
            if result {
                Ok(dock)
            } else {
                dock.restore();
                Err(
                    "Windows refused to dock this browser window. It remains on the desktop."
                        .into(),
                )
            }
        }
    }

    fn exists(&self) -> bool {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(self.hwnd, &mut pid);
        }
        pid == self.pid
    }

    fn restore(&self) -> bool {
        if !self.exists() {
            return true;
        }
        if unsafe { GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_CHILD } != 0
            && !set_parent(self.hwnd, null_mut())
        {
            return false;
        }
        let style = set_style(self.hwnd, GWL_STYLE, self.style);
        let ex_style = set_style(self.hwnd, GWL_EXSTYLE, self.ex_style);
        let frame = refresh_frame(self.hwnd);
        let placed = unsafe { SetWindowPlacement(self.hwnd, &self.placement) != 0 };
        style && ex_style && frame && placed
    }
}

fn set_style(hwnd: HWND, index: WINDOW_LONG_PTR_INDEX, style: u32) -> bool {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        SetWindowLongW(hwnd, index, style as i32) != 0 || GetLastError() == ERROR_SUCCESS
    }
}

fn set_parent(hwnd: HWND, parent: HWND) -> bool {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        !SetParent(hwnd, parent).is_null() || GetLastError() == ERROR_SUCCESS
    }
}

fn refresh_frame(hwnd: HWND) -> bool {
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        ) != 0
    }
}
