use std::cell::RefCell;
use windows::Win32::{
    Foundation::*,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount},
    UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const INPUT_WINDOW_MS: u32 = 2_000;
const SHOW_WINDOW_MS: u32 = 10_000;

#[derive(Clone, Copy)]
pub struct Shown {
    pub hwnd: HWND,
    pub created: u32,
    pub source: Option<HWND>,
}

#[derive(Default)]
struct Events {
    input: Option<Input>,
    created: Vec<Shown>,
    shown: Vec<Shown>,
}

struct Input {
    hwnd: HWND,
    started: u32,
    latest: u32,
}

impl Input {
    fn preceded(&self, time: u32) -> bool {
        recent(self.latest, time, INPUT_WINDOW_MS)
            || (recent(self.started, time, self.latest.wrapping_sub(self.started))
                && recent(time, self.latest, INPUT_WINDOW_MS))
    }
}

thread_local! {
    static EVENTS: RefCell<Events> = RefCell::default();
}

fn recent(earlier: u32, later: u32, within: u32) -> bool {
    later.wrapping_sub(earlier) <= within
}

pub fn take_shown() -> Vec<Shown> {
    if unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0 {
        return Vec::new();
    }
    EVENTS.with_borrow_mut(|events| std::mem::take(&mut events.shown))
}

pub fn now() -> u32 {
    unsafe { GetTickCount() }
}

fn record_input(hwnd: HWND, time: u32) {
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    EVENTS.with_borrow_mut(|events| {
        events.input = (!root.0.is_null()).then_some(Input {
            hwnd: root,
            started: time,
            latest: time,
        });
    });
}

unsafe extern "system" fn keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        record_input(unsafe { GetForegroundWindow() }, event.time);
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

unsafe extern "system" fn mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
        match message.0 as u32 {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL => {
                record_input(unsafe { WindowFromPoint(event.pt) }, event.time);
            }
            WM_MOUSEMOVE if unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0 => {
                let foreground = unsafe { GetForegroundWindow() };
                EVENTS.with_borrow_mut(|events| {
                    if let Some(input) = events.input.as_mut()
                        && input.hwnd == foreground
                    {
                        input.latest = event.time;
                    }
                });
            }
            _ => (),
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

unsafe extern "system" fn window(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    time: u32,
) {
    if hwnd.0.is_null() || object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    if event == EVENT_OBJECT_CREATE && !crate::browser::is_browser_window(hwnd) {
        return;
    }
    EVENTS.with_borrow_mut(|events| {
        events
            .created
            .retain(|item| recent(item.created, time, SHOW_WINDOW_MS));
        if let Some(index) = events.created.iter().position(|item| item.hwnd == hwnd) {
            let created = events.created.swap_remove(index);
            if event == EVENT_OBJECT_SHOW {
                events.shown.push(created);
            }
        }
        if event == EVENT_OBJECT_CREATE {
            events.created.push(Shown {
                hwnd,
                created: time,
                source: events
                    .input
                    .as_ref()
                    .filter(|input| input.preceded(time))
                    .map(|input| input.hwnd),
            });
        }
    });
}

#[derive(Default)]
pub struct Hooks {
    keyboard: HHOOK,
    mouse: HHOOK,
    events: HWINEVENTHOOK,
}

impl Hooks {
    pub fn install() -> windows::core::Result<Self> {
        let mut hooks = Self::default();
        unsafe {
            let module = GetModuleHandleW(None)?;
            hooks.keyboard =
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module.into()), 0)?;
            hooks.mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(module.into()), 0)?;
            hooks.events = SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_SHOW,
                None,
                Some(window),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hooks.events.0.is_null() {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(hooks)
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        unsafe {
            if !self.events.0.is_null() {
                let _ = UnhookWinEvent(self.events);
            }
            if !self.mouse.0.is_null() {
                let _ = UnhookWindowsHookEx(self.mouse);
            }
            if !self.keyboard.0.is_null() {
                let _ = UnhookWindowsHookEx(self.keyboard);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_must_precede_creation_within_two_seconds_even_across_tick_wrap() {
        assert!(recent(100, 2_100, INPUT_WINDOW_MS));
        assert!(!recent(100, 2_101, INPUT_WINDOW_MS));
        assert!(!recent(100, 99, INPUT_WINDOW_MS));
        assert!(recent(u32::MAX - 500, 700, INPUT_WINDOW_MS));
    }

    #[test]
    fn drag_creation_can_be_delivered_after_a_newer_mouse_move() {
        let drag = Input {
            hwnd: HWND::default(),
            started: 100,
            latest: 3_000,
        };
        assert!(drag.preceded(2_980));
        assert!(!drag.preceded(99));
        assert!(!drag.preceded(5_001));
    }
}
