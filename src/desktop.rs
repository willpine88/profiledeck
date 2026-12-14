use crate::{
    browser::{self, Docked, Pending},
    profiles::{self, Browser, Profile},
    toolbar, update,
};
use nsh_core::element::{Appearance, Root};
use nsh_platform_windows::{AppOptions, AppView, set_ui_sets};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            Ole::{OleInitialize, OleUninitialize},
            Threading::*,
        },
        UI::{HiDpi::*, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

const APP_MESSAGE: u32 = WM_APP + 1;
const TIMER: usize = 1;

#[derive(Clone, Default, PartialEq)]
pub struct Snapshot {
    pub active: usize,
    pub layout: usize,
    pub profile: String,
    pub status: String,
    pub search: bool,
}

pub enum Action {
    Activate(usize),
    Focus(usize),
    Layout(usize),
    Pick,
    Add,
    Settings,
    ToggleSearch,
    SubmitSearch(String),
}

struct Slot {
    profile: Profile,
    window: Window,
}

enum Window {
    Pending(Pending),
    Docked(Docked),
}

enum UpdateEvent {
    Checked(Result<Option<update::Update>, String>),
    Downloaded(Result<PathBuf, String>),
}

#[derive(Clone, Default)]
pub struct ToolbarLink {
    queue: Arc<Mutex<Vec<Action>>>,
}

impl PartialEq for ToolbarLink {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.queue, &other.queue)
    }
}

pub fn send(host: isize, link: &ToolbarLink, action: Action) {
    link.queue.lock().unwrap().push(action);
    let _ = unsafe {
        PostMessageW(
            Some(HWND(host as *mut _)),
            APP_MESSAGE,
            WPARAM(0),
            LPARAM(0),
        )
    };
}

struct Desktop {
    toolbar: Option<Rc<AppView>>,
    snapshot: Snapshot,
    shared: Arc<Mutex<Snapshot>>,
    link: ToolbarLink,
    slots: [Option<Slot>; 6],
    profiles: Vec<Profile>,
    update_tx: mpsc::Sender<UpdateEvent>,
    update_rx: mpsc::Receiver<UpdateEvent>,
    available: Option<update::Update>,
    updating: bool,
    manual_check: bool,
    next_check: Instant,
    clean_backup_at: Option<Instant>,
    panes: Vec<(usize, RECT)>,
}

thread_local! {
    static DESKTOP: RefCell<Option<Desktop>> = const { RefCell::new(None) };
}

impl Desktop {
    fn new() -> Self {
        let snapshot = Snapshot {
            active: 0,
            layout: 1,
            profile: String::new(),
            status: String::new(),
            search: false,
        };
        let (update_tx, update_rx) = mpsc::channel();
        let mut app = Self {
            toolbar: None,
            shared: Arc::new(Mutex::new(snapshot.clone())),
            snapshot,
            link: ToolbarLink::default(),
            slots: Default::default(),
            profiles: Vec::new(),
            update_tx,
            update_rx,
            available: None,
            updating: false,
            manual_check: false,
            next_check: Instant::now(),
            clean_backup_at: Some(Instant::now() + Duration::from_secs(1)),
            panes: Vec::new(),
        };
        app.refresh_profiles();
        app
    }

    fn refresh_profiles(&mut self) {
        let (profiles, errors) = profiles::discover();
        self.profiles = profiles;
        self.snapshot.status = if !errors.is_empty() {
            errors.join(" · ")
        } else if self.profiles.is_empty() {
            "No profiles found. Open Edge or Chrome and set up a profile first.".into()
        } else {
            format!(
                "{} local profiles · Existing browser sessions",
                self.profiles.len()
            )
        };
    }

    fn publish(&mut self) {
        self.snapshot.profile = self.slots[self.snapshot.active].as_ref().map_or_else(
            || "No profile selected".into(),
            |slot| format!("{} · {}", slot.profile.browser.name(), slot.profile.name),
        );
        *self.shared.lock().unwrap() = self.snapshot.clone();
    }

    fn actions(&mut self, hwnd: HWND) {
        let actions = std::mem::take(&mut *self.link.queue.lock().unwrap());
        for action in actions {
            match action {
                Action::Activate(index) => self.snapshot.active = index,
                Action::Focus(index) => {
                    self.snapshot.active = index;
                    if let Some(Slot {
                        window: Window::Docked(window),
                        ..
                    }) = &self.slots[index]
                    {
                        let _ = unsafe { SetFocus(Some(window.hwnd)) };
                    }
                }
                Action::Layout(count) => self.snapshot.layout = count,
                Action::Pick => {
                    self.pick(hwnd);
                }
                Action::Add => {
                    if let Some(index) = self.slots.iter().position(Option::is_none) {
                        let previous = self.snapshot.active;
                        self.snapshot.active = index;
                        if !self.pick(hwnd) {
                            self.snapshot.active = previous;
                        }
                    } else {
                        self.snapshot.status =
                            "All six panes are in use. Choose a pane to replace or undock.".into();
                    }
                }
                Action::Settings => self.settings(hwnd),
                Action::ToggleSearch => self.snapshot.search = !self.snapshot.search,
                Action::SubmitSearch(query) => {
                    let slot = self.slots[self.snapshot.active].as_ref();
                    if let Some(Slot {
                        window: Window::Docked(_),
                        profile,
                    }) = slot
                    {
                        match browser::search(profile, query.trim()) {
                            Ok(()) => self.snapshot.search = false,
                            Err(error) => self.snapshot.status = error,
                        }
                    } else {
                        self.snapshot.status = "Choose a browser profile before searching.".into();
                    }
                }
            }
        }
        self.publish();
        self.reflow(hwnd);
    }

    fn pick(&mut self, hwnd: HWND) -> bool {
        self.refresh_profiles();
        let selected = menu(hwnd, |menu| {
            for browser in Browser::ALL {
                menu.append(0, browser.name());
                for (index, profile) in self
                    .profiles
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.browser == browser)
                {
                    menu.append(
                        index + 1,
                        &format!("  {}  ({})", profile.name, profile.directory),
                    );
                }
            }
        });
        let Some(profile) = selected
            .checked_sub(1)
            .and_then(|i| self.profiles.get(i))
            .cloned()
        else {
            return false;
        };
        match Pending::launch(&profile) {
            Ok(pending) => {
                self.snapshot.status =
                    format!("Opening {} · {}…", profile.browser.name(), profile.name);
                let replaced = self.slots[self.snapshot.active].replace(Slot {
                    profile,
                    window: Window::Pending(pending),
                });
                if replaced.is_none() {
                    self.snapshot.layout = expanded_layout(self.snapshot.layout, &self.slots);
                }
                true
            }
            Err(error) => {
                self.snapshot.status = error;
                false
            }
        }
    }

    fn settings(&mut self, hwnd: HWND) {
        match menu(hwnd, |menu| {
            menu.append(0, &format!("ProfileDeck v{}", update::VERSION));
            menu.append(1, "Refresh local profiles");
            if self.slots[self.snapshot.active].is_some() {
                menu.append(2, "Undock active pane");
            }
            if let Some(update) = &self.available {
                menu.append(4, &format!("Download and install v{}", update.version));
            } else if !self.updating {
                menu.append(3, "Check for updates");
            }
        }) {
            1 => self.refresh_profiles(),
            2 => {
                self.slots[self.snapshot.active] = None;
                self.snapshot.status = "Pane undocked. Its browser window remains open.".into();
            }
            3 => self.check_updates(true),
            4 => self.download(),
            _ => (),
        }
    }

    fn check_updates(&mut self, manual: bool) {
        if self.updating {
            return;
        }
        self.next_check = Instant::now() + Duration::from_secs(4 * 60 * 60);
        self.updating = true;
        self.manual_check = manual;
        if manual {
            self.snapshot.status = "Checking GitHub for updates…".into();
        }
        let tx = self.update_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UpdateEvent::Checked(update::check()));
        });
    }

    fn download(&mut self) {
        let Some(available) = self.available.take() else {
            return;
        };
        self.updating = true;
        self.snapshot.status = format!("Downloading ProfileDeck v{}…", available.version);
        let tx = self.update_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UpdateEvent::Downloaded(update::download(available)));
        });
    }

    fn tick(&mut self, hwnd: HWND) {
        if self
            .clean_backup_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.clean_backup_at = None;
            update::remove_backup();
        }
        let mut reflow = false;
        for slot in &mut self.slots {
            let Some(entry) = slot else {
                continue;
            };
            match &entry.window {
                Window::Pending(pending) => {
                    if let Some(browser) = pending.find() {
                        match Docked::attach(browser, hwnd) {
                            Ok(window) => {
                                self.snapshot.status = format!(
                                    "Docked {} · {}",
                                    entry.profile.browser.name(),
                                    entry.profile.name
                                );
                                entry.window = Window::Docked(window);
                            }
                            Err(err) => {
                                self.snapshot.status =
                                    format!("Browser opened, but Windows could not dock it: {err}");
                                *slot = None;
                            }
                        }
                        reflow = true;
                    } else if pending.expired() {
                        self.snapshot.status = format!(
                            "{} did not open a dockable window. Finish any browser prompts and try again.",
                            entry.profile.browser.name()
                        );
                        *slot = None;
                        reflow = true;
                    }
                }
                Window::Docked(window) if !unsafe { IsWindow(Some(window.hwnd)).as_bool() } => {
                    *slot = None;
                    reflow = true;
                }
                Window::Docked(_) => (),
            }
        }
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetForegroundWindow() == hwnd && GetGUIThreadInfo(0, &mut gui).is_ok() } {
            for (index, slot) in self.slots.iter().enumerate() {
                if let Some(Slot {
                    window: Window::Docked(window),
                    ..
                }) = slot
                    && self.panes.iter().any(|(visible, _)| *visible == index)
                    && unsafe {
                        window.hwnd == gui.hwndFocus
                            || IsChild(window.hwnd, gui.hwndFocus).as_bool()
                    }
                    && self.snapshot.active != index
                {
                    self.snapshot.active = index;
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    break;
                }
            }
        }
        if Instant::now() >= self.next_check {
            self.check_updates(false);
        }
        while let Ok(event) = self.update_rx.try_recv() {
            self.updating = false;
            match event {
                UpdateEvent::Checked(Ok(Some(update))) => {
                    self.snapshot.status = format!(
                        "ProfileDeck v{} is available · Settings to install",
                        update.version
                    );
                    self.available = Some(update);
                }
                UpdateEvent::Checked(Ok(None)) if self.manual_check => {
                    self.snapshot.status = "ProfileDeck is up to date.".into()
                }
                UpdateEvent::Checked(Err(err)) if self.manual_check => {
                    self.snapshot.status = format!("Update check failed: {err}")
                }
                UpdateEvent::Downloaded(Ok(file)) => match update::launch_replacement(file) {
                    Ok(()) => {
                        let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                        return;
                    }
                    Err(err) => self.snapshot.status = err,
                },
                UpdateEvent::Downloaded(Err(err)) => {
                    self.snapshot.status = format!("Download failed: {err}")
                }
                _ => (),
            }
        }
        self.publish();
        if reflow {
            self.reflow(hwnd);
        }
    }

    fn reflow(&mut self, hwnd: HWND) {
        let mut client = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
            return;
        }
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let dp = |pixels: i32| pixels * scale as i32 / 96;
        let top = dp(if self.snapshot.search {
            toolbar::SEARCH_HEIGHT
        } else {
            toolbar::HEIGHT
        });
        if let Some(toolbar) = &self.toolbar {
            let _ = unsafe { MoveWindow(toolbar.hwnd(), 0, 0, client.right, top, true) };
        }
        self.panes = layout(
            self.snapshot.layout,
            self.snapshot.active,
            client.right,
            client.bottom,
            top,
            dp(8),
        );
        for (slot, entry) in self.slots.iter().enumerate() {
            if let Some(Slot {
                window: Window::Docked(window),
                ..
            }) = entry
            {
                unsafe {
                    if let Some((_, rect)) = self.panes.iter().find(|(visible, _)| *visible == slot)
                    {
                        let border = dp(2);
                        let _ = MoveWindow(
                            window.hwnd,
                            rect.left + border,
                            rect.top + border,
                            (rect.right - rect.left - 2 * border).max(1),
                            (rect.bottom - rect.top - 2 * border).max(1),
                            true,
                        );
                        if !IsWindowVisible(window.hwnd).as_bool() {
                            let _ = ShowWindow(window.hwnd, SW_SHOWNA);
                        }
                    } else {
                        let _ = ShowWindow(window.hwnd, SW_HIDE);
                    }
                }
            }
        }
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

fn expanded_layout<T>(current: usize, slots: &[Option<T>; 6]) -> usize {
    let required = slots.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
    [1, 2, 4, 6]
        .into_iter()
        .find(|&count| count >= current.max(required))
        .unwrap()
}

fn layout(
    count: usize,
    active: usize,
    width: i32,
    height: i32,
    top: i32,
    gap: i32,
) -> Vec<(usize, RECT)> {
    let columns = match count {
        1 => 1,
        6 => 3,
        _ => 2,
    };
    let rows = count as i32 / columns;
    let inner_width = (width - gap * (columns + 1)).max(0);
    let inner_height = (height - top - gap * (rows + 1)).max(0);
    (0..count)
        .map(|index| {
            let x = index as i32 % columns;
            let y = index as i32 / columns;
            let x0 = gap + x * (inner_width / columns + gap);
            let y0 = top + gap + y * (inner_height / rows + gap);
            let right = if x + 1 == columns {
                (width - gap).max(x0)
            } else {
                x0 + inner_width / columns
            };
            let bottom = if y + 1 == rows {
                (height - gap).max(y0)
            } else {
                y0 + inner_height / rows
            };
            let slot = if index == count - 1 && active >= count {
                active
            } else {
                index
            };
            (
                slot,
                RECT {
                    left: x0,
                    top: y0,
                    right,
                    bottom,
                },
            )
        })
        .collect()
}

struct Menu(HMENU);

impl Menu {
    fn append(&self, id: usize, text: &str) {
        let text = HSTRING::from(text.replace('&', "&&").replace(['\t', '\n', '\r'], " "));
        let flags = if id == 0 {
            MF_STRING | MF_DISABLED
        } else {
            MF_STRING
        };
        let _ = unsafe { AppendMenuW(self.0, flags, id, &text) };
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

fn menu(hwnd: HWND, fill: impl FnOnce(&Menu)) -> usize {
    let Ok(handle) = (unsafe { CreatePopupMenu() }) else {
        return 0;
    };
    let menu = Menu(handle);
    fill(&menu);
    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
        TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_NONOTIFY,
            cursor.x,
            cursor.y,
            Some(0),
            hwnd,
            None,
        )
        .0 as usize
    }
}

fn paint(hwnd: HWND, app: Option<&Desktop>) {
    fn brush(color: u32) -> HBRUSH {
        unsafe {
            CreateSolidBrush(COLORREF(
                ((color & 0xff) << 16) | (color & 0xff00) | (color >> 16),
            ))
        }
    }
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let background = brush(0x101319);
        FillRect(dc, &ps.rcPaint, background);
        let _ = DeleteObject(background.into());
        if let Some(app) = app {
            let inactive = brush(0x303746);
            let active = brush(0xf0a15c);
            let empty = brush(0x202632);
            let font = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0xc6b4aa));
            for &(slot, rect) in &app.panes {
                let filled = matches!(
                    &app.slots[slot],
                    Some(Slot {
                        window: Window::Docked(_),
                        ..
                    })
                );
                let border = if slot == app.snapshot.active {
                    active
                } else {
                    inactive
                };
                let mut inset = RECT {
                    left: rect.left + 2,
                    top: rect.top + 2,
                    right: rect.right - 2,
                    bottom: rect.bottom - 2,
                };
                FillRect(dc, &rect, border);
                if !filled {
                    FillRect(dc, &inset, empty);
                    let prompt = if app.slots[slot].is_some() {
                        "Opening browser…"
                    } else {
                        "Choose a profile from Edge / Chrome"
                    };
                    let mut text: Vec<u16> = format!("Pane {}   ·   {prompt}", slot + 1)
                        .encode_utf16()
                        .collect();
                    DrawTextW(
                        dc,
                        &mut text,
                        &mut inset,
                        DT_SINGLELINE | DT_CENTER | DT_VCENTER,
                    );
                }
            }
            SelectObject(dc, font);
            let _ = DeleteObject(inactive.into());
            let _ = DeleteObject(active.into());
            let _ = DeleteObject(empty.into());
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        APP_MESSAGE | WM_SIZE | WM_TIMER => {
            DESKTOP.with(|desktop| {
                if let Ok(mut desktop) = desktop.try_borrow_mut()
                    && let Some(app) = desktop.as_mut()
                {
                    match message {
                        APP_MESSAGE => app.actions(hwnd),
                        WM_SIZE => app.reflow(hwnd),
                        WM_TIMER if wparam.0 == TIMER => app.tick(hwnd),
                        _ => (),
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_PARENTNOTIFY => {
            if message == WM_LBUTTONDOWN || wparam.0 as u16 as u32 == WM_LBUTTONDOWN {
                let x = lparam.0 as i16 as i32;
                let y = (lparam.0 >> 16) as i16 as i32;
                DESKTOP.with(|desktop| {
                    if let Ok(desktop) = desktop.try_borrow()
                        && let Some(app) = desktop.as_ref()
                        && let Some((index, _)) = app.panes.iter().find(|(_, rect)| {
                            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
                        })
                    {
                        send(hwnd.0 as isize, &app.link, Action::Focus(*index));
                    }
                });
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_PAINT => {
            DESKTOP.with(|desktop| {
                paint(
                    hwnd,
                    desktop
                        .try_borrow()
                        .ok()
                        .as_deref()
                        .and_then(Option::as_ref),
                )
            });
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
            info.ptMinTrackSize.x = 815 * dpi / 96;
            info.ptMinTrackSize.y = 460 * dpi / 96;
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let rect = unsafe { &*(lparam.0 as *const RECT) };
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            LRESULT(0)
        }
        WM_CLOSE => {
            let can_close = DESKTOP.with(|desktop| {
                if let Ok(mut desktop) = desktop.try_borrow_mut() {
                    desktop.take();
                    true
                } else {
                    false
                }
            });
            if can_close {
                let _ = unsafe { DestroyWindow(hwnd) };
            } else {
                let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn open() -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?.into();
        let class = w!("ProfileDeck.Window");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("ProfileDeck"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1320,
            880,
            None,
            None,
            Some(instance),
            None,
        )?;
        set_ui_sets(vec![nsh_base::registry()]);
        let mut app = Desktop::new();
        app.publish();
        let toolbar = AppView::new(
            Some(hwnd),
            AppOptions {
                app_id: "dev.profiledeck.desktop".into(),
                appearance: Appearance::Dark,
                ..Default::default()
            },
        )?;
        let shared = app.shared.clone();
        let link = app.link.clone();
        let host = hwnd.0 as isize;
        toolbar.load(
            Root::new::<toolbar::Toolbar>(move || toolbar::ToolbarProps {
                host,
                shared: shared.clone(),
                link: link.clone(),
            })
            .into(),
        );
        app.toolbar = Some(toolbar);
        app.reflow(hwnd);
        DESKTOP.with(|desktop| desktop.replace(Some(app)));
        SetTimer(Some(hwnd), TIMER, 100, None);
        let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread()),
                0 => break,
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
    Ok(())
}

pub fn run() {
    let result = (|| unsafe {
        let lock = CreateMutexW(None, false, w!("Local\\ProfileDeck.Desktop"))?;
        let timeout = if std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--updated")
        {
            15_000
        } else {
            0
        };
        let acquired = WaitForSingleObject(lock, timeout);
        if acquired != WAIT_OBJECT_0 && acquired != WAIT_ABANDONED {
            let _ = CloseHandle(lock);
            return Ok(());
        }
        let result = OleInitialize(None).and_then(|()| {
            let result = open();
            DESKTOP.with(|desktop| {
                desktop.take();
            });
            OleUninitialize();
            result
        });
        let _ = ReleaseMutex(lock);
        let _ = CloseHandle(lock);
        result
    })();
    if let Err(error) = result {
        let message = HSTRING::from(error.to_string());
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                w!("ProfileDeck"),
                MB_OK | MB_ICONERROR,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_to_a_sparse_layout_keeps_occupied_slots_visible() {
        let slots = [Some(()), None, None, None, None, Some(())];
        let count = expanded_layout(1, &slots);
        assert_eq!(count, 6);
        assert!(
            layout(count, 0, 999, 701, 76, 8)
                .iter()
                .any(|&(slot, _)| slot == 5)
        );
        let slots = [Some(()), Some(()), None, None, None, None];
        assert_eq!(expanded_layout(1, &slots), 2);
        assert_eq!(expanded_layout(4, &slots), 4);
    }

    #[test]
    fn layouts_tile_without_overlapping_and_keep_active_visible() {
        for (count, columns) in [(1, 1), (2, 2), (4, 2), (6, 3)] {
            let panes = layout(count, 5, 999, 701, 76, 8);
            assert_eq!(panes.len(), count);
            assert_eq!(panes.last().unwrap().0, 5);
            for (index, (_, rect)) in panes.iter().enumerate() {
                assert!(rect.right > rect.left && rect.bottom > rect.top);
                if index % columns > 0 {
                    assert_eq!(rect.left - panes[index - 1].1.right, 8);
                }
                if index >= columns {
                    assert_eq!(rect.top - panes[index - columns].1.bottom, 8);
                }
            }
            assert_eq!(panes.last().unwrap().1.bottom, 693);
        }
    }
}
