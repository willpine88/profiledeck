#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod profiles;
mod update;
#[cfg(windows)]
mod window_events;

#[cfg(windows)]
mod browser;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod toolbar;

#[cfg(windows)]
fn main() {
    desktop::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("ProfileDeck runs on Windows.");
}
