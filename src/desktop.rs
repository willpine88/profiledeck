use crate::{
    browser::{self, Docked, Pending, StartupPages},
    profiles::{self, Browser, Profile},
    toolbar, update, window_events,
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
        Graphics::{
            Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            Gdi::*,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Ole::{OleInitialize, OleUninitialize},
            Threading::*,
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

const APP_MESSAGE: u32 = WM_APP + 1;
const TIMER: usize = 1;
const FOOTER_HEIGHT: i32 = 24;
const COPYRIGHT: &str = concat!("© ", env!("CARGO_PKG_AUTHORS"));
const APP_ICON: PCWSTR = PCWSTR(1usize as *const u16);
const PANE_HEADER: i32 = 24;
const PANE_BORDER: i32 = 2;
const RECOVERY_MS: u32 = 10_000;

#[derive(Clone, Default, PartialEq)]
pub struct Snapshot {
    pub active: usize,
    pub layout: usize,
    pub occupied: usize,
    pub status: String,
    pub search: bool,
}

pub enum Action {
    Activate(usize),
    PaneHeader(usize),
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
    Docked(BrowserWindows),
}

struct BrowserWindows {
    windows: Vec<Docked>,
    app_id: Option<String>,
    last_pid: u32,
    last_window: HWND,
    closed: Option<u32>,
    restart_at: Option<Instant>,
    recovery: Option<Recovery>,
}

#[derive(Clone, Copy)]
struct Recovery {
    pid: u32,
    started: u32,
}

impl Recovery {
    fn accepts(self, pid: u32, created: u32) -> bool {
        self.pid == pid && created.wrapping_sub(self.started) <= RECOVERY_MS
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CaptureKind {
    Spawned,
    Restored(usize),
}

fn select_capture<T>(matches: impl Iterator<Item = (T, CaptureKind)>) -> Option<(T, CaptureKind)> {
    matches.min_by_key(|(_, kind)| *kind)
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
    panes: Vec<(usize, RECT)>,
    _hooks: Option<window_events::Hooks>,
    startup_pages: StartupPages,
}

thread_local! {
    static DESKTOP: RefCell<Option<Desktop>> = const { RefCell::new(None) };
}

impl Desktop {
    fn new() -> Self {
        let snapshot = Snapshot {
            active: 0,
            layout: 1,
            occupied: 0,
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
            panes: Vec::new(),
            _hooks: None,
            startup_pages: StartupPages::default(),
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

    fn publish(&mut self) -> bool {
        self.snapshot.occupied = self.slots.iter().flatten().count();
        let mut shared = self.shared.lock().unwrap();
        let changed = *shared != self.snapshot;
        if changed {
            *shared = self.snapshot.clone();
        }
        changed
    }

    fn actions(&mut self, hwnd: HWND) {
        let actions = std::mem::take(&mut *self.link.queue.lock().unwrap());
        let mut focus = None;
        for action in actions {
            match action {
                Action::Activate(index) | Action::PaneHeader(index) => {
                    self.snapshot.active = index;
                    focus = None;
                    if let Some(Slot {
                        window: Window::Docked(windows),
                        ..
                    }) = &mut self.slots[index]
                    {
                        if matches!(action, Action::PaneHeader(_)) {
                            windows.windows.rotate_right(1);
                        }
                        focus = windows.windows.last().map(|window| window.hwnd);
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
        if let Some(window) = focus {
            let _ = unsafe { SetForegroundWindow(window) };
        }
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
        match Pending::launch(&profile, self.snapshot.active, &mut self.startup_pages) {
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
            menu.append(5, "About ProfileDeck");
            menu.append(1, "Refresh local profiles");
            if self.slots[self.snapshot.active].is_some() {
                menu.append(2, "Undock active pane");
            }
            if let Some(update) = &self.available {
                menu.append(4, &format!("Download v{}", update.version));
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
            5 => unsafe {
                let details =
                    HSTRING::from(format!("ProfileDeck v{}\n\n{COPYRIGHT}", update::VERSION));
                let _ = MessageBoxW(
                    Some(hwnd),
                    &details,
                    w!("About ProfileDeck"),
                    MB_OK | MB_ICONINFORMATION,
                );
            },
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
                                entry.window = Window::Docked(BrowserWindows {
                                    app_id: browser::profile_app_id(browser),
                                    last_pid: window.pid,
                                    last_window: window.hwnd,
                                    windows: vec![window],
                                    closed: None,
                                    restart_at: None,
                                    recovery: None,
                                });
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
                Window::Docked(_) => (),
            }
        }
        reflow |= self.capture_windows(hwnd);
        for (index, entry) in self.slots.iter_mut().enumerate() {
            if let Some(Slot { profile, window }) = entry
                && let Window::Docked(windows) = window
            {
                let original = windows.windows.len();
                windows.windows.retain(|window| {
                    if !window.is_live() {
                        return false;
                    }
                    match window.ensure_owner(hwnd) {
                        Ok(repaired) => reflow |= repaired,
                        Err(error) => {
                            self.snapshot.status =
                                format!("Could not restore the docked browser: {error}");
                            return false;
                        }
                    }
                    true
                });
                reflow |= original != windows.windows.len();
                if windows.windows.is_empty() {
                    let closed = *windows.closed.get_or_insert_with(window_events::now);
                    if windows.restart_at.is_some_and(|at| Instant::now() >= at) {
                        match Pending::launch(profile, index, &mut self.startup_pages) {
                            Ok(pending) => *window = Window::Pending(pending),
                            Err(error) => {
                                self.snapshot.status =
                                    format!("Could not reopen the browser profile: {error}");
                                *entry = None;
                            }
                        }
                        reflow = true;
                    } else if window_events::now().wrapping_sub(closed) > RECOVERY_MS {
                        *entry = None;
                        reflow = true;
                    }
                } else if let Some(current) = windows.windows.last() {
                    windows.last_window = current.hwnd;
                }
            }
        }
        let foreground = unsafe { GetForegroundWindow() };
        if foreground != hwnd {
            for (index, slot) in self.slots.iter().enumerate() {
                if let Some(Slot {
                    window: Window::Docked(windows),
                    ..
                }) = slot
                    && self.panes.iter().any(|(visible, _)| *visible == index)
                    && windows
                        .windows
                        .last()
                        .is_some_and(|window| window.hwnd == foreground)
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
                        "ProfileDeck v{} is available · Download from Settings",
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
                UpdateEvent::Downloaded(Ok(file)) => {
                    self.snapshot.status =
                        "Update saved to Downloads · Close ProfileDeck, then run the downloaded file."
                            .into();
                    let mut details = format!(
                        "Update saved to:\n{}\n\nClose ProfileDeck, then run the downloaded file.",
                        file.display()
                    );
                    if let Err(err) = update::reveal_download(&file) {
                        details.push_str(&format!("\n\nCould not open File Explorer: {err}"));
                    }
                    unsafe {
                        let _ = MessageBoxW(
                            Some(hwnd),
                            &HSTRING::from(details),
                            w!("ProfileDeck update downloaded"),
                            MB_OK | MB_ICONINFORMATION,
                        );
                    }
                }
                UpdateEvent::Downloaded(Err(err)) => {
                    self.snapshot.status = format!("Download failed: {err}")
                }
                _ => (),
            }
        }
        let changed = self.publish();
        if reflow {
            self.reflow(hwnd);
        } else if changed {
            let mut footer = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut footer) }.is_ok() {
                footer.top = footer.bottom - scale_for(hwnd)(FOOTER_HEIGHT);
                let _ = unsafe { InvalidateRect(Some(hwnd), Some(&footer), false) };
            }
        }
    }

    fn capture_windows(&mut self, hwnd: HWND) -> bool {
        let mut changed = false;
        for event in window_events::take_shown() {
            let new = event.hwnd;
            if unsafe {
                !IsWindowVisible(new).as_bool()
                    || GetWindowLongW(new, GWL_STYLE) & WS_CHILD.0 as i32 != 0
                    || GetWindow(new, GW_OWNER).is_ok()
            } {
                continue;
            }
            let pid = browser::process_id(new);
            let app_id = browser::profile_app_id(new);
            let matches = self
                .slots
                .iter_mut()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let Some(Slot {
                        profile,
                        window: Window::Docked(windows),
                    }) = entry
                    else {
                        return None;
                    };
                    let spawned = windows.windows.last().is_some_and(|window| {
                        Some(window.hwnd) == event.source
                            && window.pid == pid
                            && (app_id.is_none()
                                || windows.app_id.is_none()
                                || app_id == windows.app_id)
                    });
                    let restarting = pid != windows.last_pid
                        && windows.closed.is_none_or(|closed| {
                            event.created.wrapping_sub(closed) <= RECOVERY_MS
                                || closed.wrapping_sub(event.created) <= 2_000
                        })
                        && windows.windows.iter().all(|window| !window.is_live())
                        && browser::process_exited(windows.last_pid);
                    let recovering = windows
                        .recovery
                        .is_some_and(|recovery| recovery.accepts(pid, event.created));
                    if !(spawned || restarting || recovering)
                        || !browser::process_matches(new, profile.browser)
                    {
                        return None;
                    }
                    let exact_profile = windows.app_id.is_some() && windows.app_id == app_id;
                    if restarting && !exact_profile && event.source == Some(windows.last_window) {
                        windows
                            .restart_at
                            .get_or_insert_with(|| Instant::now() + Duration::from_secs(2));
                    }
                    let kind = if spawned {
                        CaptureKind::Spawned
                    } else if exact_profile {
                        CaptureKind::Restored(
                            windows
                                .windows
                                .iter()
                                .filter(|window| window.is_live())
                                .count(),
                        )
                    } else {
                        return None;
                    };
                    Some(((index, windows), kind))
                });
            if let Some(((index, windows), kind)) = select_capture(matches) {
                let foreground = unsafe { GetForegroundWindow() } == new;
                if let Ok(window) = Docked::attach(new, hwnd) {
                    if matches!(kind, CaptureKind::Restored(_))
                        && !windows
                            .recovery
                            .is_some_and(|recovery| recovery.accepts(pid, event.created))
                    {
                        windows.recovery = Some(Recovery {
                            pid,
                            started: event.created,
                        });
                    }
                    windows.last_pid = window.pid;
                    windows.last_window = window.hwnd;
                    windows.windows.push(window);
                    windows.closed = None;
                    windows.restart_at = None;
                    if foreground {
                        self.snapshot.active = index;
                    }
                    self.reflow(hwnd);
                    if foreground {
                        let _ = unsafe { SetForegroundWindow(new) };
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    fn reflow(&mut self, hwnd: HWND) {
        let mut client = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
            return;
        }
        if client.right == 0 || client.bottom == 0 {
            return;
        }
        let dp = scale_for(hwnd);
        let top = dp(if self.snapshot.search {
            toolbar::SEARCH_HEIGHT
        } else {
            toolbar::HEIGHT
        });
        let mut toolbar_changes = Vec::with_capacity(1);
        if let Some(toolbar) = &self.toolbar {
            queue_position(
                Some(hwnd),
                toolbar.hwnd(),
                Some(RECT {
                    right: client.right,
                    bottom: top,
                    ..Default::default()
                }),
                &mut toolbar_changes,
            );
        }
        self.panes = layout(
            self.snapshot.layout,
            self.snapshot.active,
            client.right,
            client.bottom - dp(FOOTER_HEIGHT),
            top,
            dp(8),
        );
        let mut changes = Vec::with_capacity(6);
        let mut browser_bounds = [None; 6];
        let mut origin = POINT::default();
        let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
        let showing = unsafe { !IsIconic(hwnd).as_bool() };
        for (slot, entry) in self.slots.iter().enumerate() {
            if let Some(Slot {
                window: Window::Docked(windows),
                ..
            }) = entry
            {
                let bounds = showing
                    .then(|| {
                        self.panes
                            .iter()
                            .find(|(visible, _)| *visible == slot)
                            .map(|(_, rect)| {
                                let border = dp(PANE_BORDER);
                                RECT {
                                    left: origin.x + rect.left + border,
                                    top: origin.y + rect.top + dp(PANE_HEADER),
                                    right: origin.x
                                        + (rect.right - border).max(rect.left + border + 1),
                                    bottom: origin.y
                                        + (rect.bottom - border)
                                            .max(rect.top + dp(PANE_HEADER) + 1),
                                }
                            })
                    })
                    .flatten();
                if let Some((current, hidden)) = windows.windows.split_last() {
                    for window in hidden {
                        queue_position(None, window.hwnd, None, &mut changes);
                    }
                    queue_position(None, current.hwnd, bounds, &mut changes);
                }
                browser_bounds[slot] = bounds;
            }
        }
        position_children(&toolbar_changes);
        position_children(&changes);
        for (slot, bounds) in self.slots.iter_mut().zip(browser_bounds) {
            if let (
                Some(Slot {
                    window: Window::Docked(windows),
                    ..
                }),
                Some(bounds),
            ) = (slot, bounds)
                && let Some(window) = windows.windows.last_mut()
            {
                window.round(
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    dp(7),
                );
            }
        }
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

fn scale_for(hwnd: HWND) -> impl Fn(i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    move |pixels| (pixels * dpi + 48) / 96
}

struct ChildPosition(HWND, RECT, SET_WINDOW_POS_FLAGS);

fn queue_position(
    host: Option<HWND>,
    child: HWND,
    bounds: Option<RECT>,
    changes: &mut Vec<ChildPosition>,
) {
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    unsafe {
        let visible = GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0;
        if let Some(bounds) = bounds {
            let mut current = RECT::default();
            if visible && GetWindowRect(child, &mut current).is_ok() {
                let mut corners = [
                    POINT {
                        x: current.left,
                        y: current.top,
                    },
                    POINT {
                        x: current.right,
                        y: current.bottom,
                    },
                ];
                if host.is_some() {
                    MapWindowPoints(None, host, &mut corners);
                }
                if (corners[0].x, corners[0].y, corners[1].x, corners[1].y)
                    == (bounds.left, bounds.top, bounds.right, bounds.bottom)
                {
                    return;
                }
            }
            changes.push(ChildPosition(child, bounds, flags | SWP_SHOWWINDOW));
        } else if visible {
            changes.push(ChildPosition(
                child,
                RECT::default(),
                flags | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE,
            ));
        }
    }
}

fn position_children(changes: &[ChildPosition]) {
    if changes.is_empty() {
        return;
    }
    unsafe {
        let deferred = (|| {
            let mut batch = BeginDeferWindowPos(changes.len() as i32)?;
            for &ChildPosition(child, rect, flags) in changes {
                batch = DeferWindowPos(
                    batch,
                    child,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    flags,
                )?;
            }
            EndDeferWindowPos(batch)
        })();
        if deferred.is_err() {
            for &ChildPosition(child, rect, flags) in changes {
                let _ = SetWindowPos(
                    child,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    flags,
                );
            }
        }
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

fn colorref(color: u32) -> COLORREF {
    COLORREF(((color & 0xff) << 16) | (color & 0xff00) | (color >> 16))
}

fn fill(dc: HDC, rect: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        FillRect(dc, rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn rounded(dc: HDC, rect: &RECT, diameter: i32, color: u32) {
    unsafe {
        let region = CreateRoundRectRgn(
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            diameter,
            diameter,
        );
        let brush = CreateSolidBrush(colorref(color));
        let _ = FillRgn(dc, region, brush);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(region.into());
    }
}

fn draw_text(dc: HDC, value: &str, mut rect: RECT, color: u32, align: DRAW_TEXT_FORMAT) {
    unsafe {
        SetTextColor(dc, colorref(color));
        DrawTextW(
            dc,
            &mut value.encode_utf16().collect::<Vec<_>>(),
            &mut rect,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align,
        );
    }
}

fn paint_deck(dc: HDC, dirty: &RECT, client: RECT, dp: impl Fn(i32) -> i32, app: Option<&Desktop>) {
    fill(dc, dirty, 0x101319);
    let Some(app) = app else { return };
    unsafe {
        let font = CreateFontW(
            -dp(12),
            0,
            0,
            0,
            FW_MEDIUM.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH.0 as u32,
            w!("Segoe UI Variable"),
        );
        let original_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        for &(slot, rect) in &app.panes {
            if rect.right <= dirty.left
                || rect.left >= dirty.right
                || rect.bottom <= dirty.top
                || rect.top >= dirty.bottom
            {
                continue;
            }
            let active = slot == app.snapshot.active;
            let accent = toolbar::PROFILE_COLORS[slot];
            let border = dp(PANE_BORDER);
            rounded(dc, &rect, dp(18), if active { 0xf0a15c } else { 0x303746 });
            let inset = RECT {
                left: rect.left + border,
                top: rect.top + border,
                right: rect.right - border,
                bottom: rect.bottom - border,
            };
            rounded(dc, &inset, dp(14), 0x1a202b);
            let center = rect.top + dp(PANE_HEADER / 2);
            rounded(
                dc,
                &RECT {
                    left: inset.left + dp(9),
                    right: inset.left + dp(15),
                    top: center - dp(3),
                    bottom: center + dp(3),
                },
                dp(6),
                accent,
            );
            let name = app.slots[slot].as_ref().map_or_else(
                || format!("Profile {:02}", slot + 1),
                |entry| {
                    format!(
                        "{}  ·  {}",
                        entry.profile.name,
                        entry.profile.browser.name()
                    )
                },
            );
            let count = match &app.slots[slot] {
                Some(Slot {
                    window: Window::Docked(windows),
                    ..
                }) => windows.windows.len(),
                _ => 0,
            };
            if count > 1 {
                draw_text(
                    dc,
                    &format!("{count} windows  ›"),
                    RECT {
                        left: inset.right - dp(80),
                        right: inset.right - dp(8),
                        top: inset.top,
                        bottom: rect.top + dp(PANE_HEADER),
                    },
                    accent,
                    DT_RIGHT,
                );
            }
            draw_text(
                dc,
                &name,
                RECT {
                    left: inset.left + dp(22),
                    right: inset.right - dp(if count > 1 { 82 } else { 8 }),
                    top: inset.top,
                    bottom: rect.top + dp(PANE_HEADER),
                },
                accent,
                DT_LEFT,
            );
            let prompt = match &app.slots[slot] {
                None => "Choose an Edge or Chrome profile",
                Some(Slot {
                    window: Window::Pending(_),
                    ..
                }) => "Opening browser…",
                Some(Slot {
                    window: Window::Docked(windows),
                    ..
                }) if windows.windows.is_empty() => "Waiting for browser to reopen…",
                _ => continue,
            };
            draw_text(
                dc,
                prompt,
                RECT {
                    top: rect.top + dp(PANE_HEADER),
                    ..inset
                },
                0xa5b2c7,
                DT_CENTER,
            );
        }
        let footer = RECT {
            top: client.bottom - dp(FOOTER_HEIGHT),
            ..client
        };
        fill(dc, &footer, 0x181c24);
        let center = footer.top + dp(FOOTER_HEIGHT / 2);
        rounded(
            dc,
            &RECT {
                left: dp(13),
                right: dp(19),
                top: center - dp(3),
                bottom: center + dp(3),
            },
            dp(6),
            0x6ed8b3,
        );
        draw_text(
            dc,
            "Independent sessions",
            RECT {
                left: dp(26),
                right: dp(160),
                ..footer
            },
            0xa5b2c7,
            DT_LEFT,
        );
        draw_text(
            dc,
            COPYRIGHT,
            RECT {
                left: dp(174),
                right: dp(250),
                ..footer
            },
            0xa5b2c7,
            DT_LEFT,
        );
        draw_text(
            dc,
            &app.snapshot.status,
            RECT {
                left: dp(254),
                right: client.right - dp(155),
                ..footer
            },
            0xa5b2c7,
            DT_CENTER,
        );
        draw_text(
            dc,
            &format!("PROFILE {:02} ACTIVE", app.snapshot.active + 1),
            RECT {
                left: client.right - dp(150),
                right: client.right - dp(14),
                ..footer
            },
            0xa5b2c7,
            DT_RIGHT,
        );
        SelectObject(dc, original_font);
        let _ = DeleteObject(font.into());
    }
}

fn paint(hwnd: HWND, app: Option<&Desktop>) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let dirty = ps.rcPaint;
        let width = dirty.right - dirty.left;
        let height = dirty.bottom - dirty.top;
        let mut client = RECT::default();
        if width > 0 && height > 0 && GetClientRect(hwnd, &mut client).is_ok() {
            let memory = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, width, height);
            if !memory.is_invalid() && !bitmap.is_invalid() {
                let original = SelectObject(memory, bitmap.into());
                let _ = SetViewportOrgEx(memory, -dirty.left, -dirty.top, None);
                paint_deck(memory, &dirty, client, scale_for(hwnd), app);
                let _ = BitBlt(
                    dc,
                    dirty.left,
                    dirty.top,
                    width,
                    height,
                    Some(memory),
                    dirty.left,
                    dirty.top,
                    SRCCOPY,
                );
                SelectObject(memory, original);
            } else {
                paint_deck(dc, &dirty, client, scale_for(hwnd), app);
            }
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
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
        WM_ERASEBKGND => LRESULT(1),
        APP_MESSAGE | WM_TIMER => {
            DESKTOP.with(|desktop| {
                if let Ok(mut desktop) = desktop.try_borrow_mut()
                    && let Some(app) = desktop.as_mut()
                {
                    match message {
                        APP_MESSAGE => app.actions(hwnd),
                        WM_TIMER if wparam.0 == TIMER => app.tick(hwnd),
                        _ => (),
                    }
                }
            });
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED => {
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            let change = unsafe { &*(lparam.0 as *const WINDOWPOS) };
            if !change.flags.contains(SWP_NOMOVE | SWP_NOSIZE) {
                DESKTOP.with(|desktop| {
                    if let Ok(mut desktop) = desktop.try_borrow_mut()
                        && let Some(app) = desktop.as_mut()
                    {
                        app.reflow(hwnd);
                    }
                });
            }
            result
        }
        WM_LBUTTONDOWN => {
            let x = lparam.0 as i16 as i32;
            let y = (lparam.0 >> 16) as i16 as i32;
            DESKTOP.with(|desktop| {
                if let Ok(desktop) = desktop.try_borrow()
                    && let Some(app) = desktop.as_ref()
                    && let Some((index, _)) = app.panes.iter().find(|(_, rect)| {
                        x >= rect.left
                            && x < rect.right
                            && y >= rect.top
                            && y < rect.top + scale_for(hwnd)(PANE_HEADER)
                    })
                {
                    send(hwnd.0 as isize, &app.link, Action::PaneHeader(*index));
                }
            });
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
        let icon = LoadIconW(Some(instance), APP_ICON)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: icon,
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
        let dpi = GetDpiForWindow(hwnd);
        let small_icon = LoadImageW(
            Some(instance),
            APP_ICON,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXSMICON, dpi),
            GetSystemMetricsForDpi(SM_CYSMICON, dpi),
            LR_SHARED,
        )?;
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small_icon.0 as isize)),
        );
        let dark = 1u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        set_ui_sets(vec![nsh_base::registry()]);
        let mut app = Desktop::new();
        match window_events::Hooks::install() {
            Ok(hooks) => app._hooks = Some(hooks),
            Err(error) => {
                app.snapshot.status = format!("New browser window tracking unavailable: {error}")
            }
        }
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
        let acquired = WaitForSingleObject(lock, 0);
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
    fn embedded_app_icon_loads_at_title_bar_and_explorer_sizes() {
        unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            for size in [16, 32, 48, 256] {
                let icon = LoadImageW(
                    Some(instance),
                    APP_ICON,
                    IMAGE_ICON,
                    size,
                    size,
                    IMAGE_FLAGS(0),
                )
                .expect("embedded ProfileDeck icon");
                DestroyIcon(HICON(icon.0)).unwrap();
            }
        }
    }

    #[test]
    fn recovery_accepts_more_windows_from_the_replacement_process_without_resetting_the_deadline() {
        let recovery = Recovery {
            pid: 42,
            started: u32::MAX - 100,
        };
        assert!(recovery.accepts(42, 20));
        assert!(recovery.accepts(42, 9_899));
        assert!(!recovery.accepts(42, 9_900));
        assert!(!recovery.accepts(41, 20));
    }

    #[test]
    fn prioritizes_the_source_pane_and_distributes_restored_windows_to_empty_panes() {
        assert_eq!(
            select_capture([(1, CaptureKind::Restored(0)), (4, CaptureKind::Spawned)].into_iter()),
            Some((4, CaptureKind::Spawned))
        );
        assert_eq!(
            select_capture(
                [(1, CaptureKind::Restored(0)), (4, CaptureKind::Restored(0))].into_iter()
            ),
            Some((1, CaptureKind::Restored(0)))
        );
        assert_eq!(
            select_capture(
                [(1, CaptureKind::Restored(1)), (4, CaptureKind::Restored(0))].into_iter()
            ),
            Some((4, CaptureKind::Restored(0)))
        );
    }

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
