#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod host;
#[cfg(windows)]
mod toolbar;

#[cfg(windows)]
fn main() {
    if let Err(error) = host::run() {
        host::report_startup_error(&error.to_string());
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("ProfileDeck requires Windows 10 or 11.");
}
