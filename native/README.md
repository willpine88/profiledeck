# ProfileDeck for Windows

This Rust app uses [Native Shell](https://nsh.dev/docs/windows.md) v0.9.0 for its
toolbar. Native Shell renders Rust components in a Win32 child window with
Direct2D and DirectWrite. The grid is a Win32 host for actual Microsoft Edge and
Google Chrome windows; it does not use WebView2, Electron, or a separate
browser engine.

## Build Windows x64

On Windows 10 (1809 or newer) or Windows 11, install
[Rust via rustup](https://rustup.rs/) and Visual Studio Build Tools with
**Desktop development with C++** and a Windows SDK. Run in PowerShell from the
repository root:

```powershell
rustup update stable
rustup target add x86_64-pc-windows-msvc --toolchain stable
cd native
cargo +stable test --locked --target x86_64-pc-windows-msvc
cargo +stable build --locked --release --target x86_64-pc-windows-msvc
.\target\x86_64-pc-windows-msvc\release\profiledeck.exe
```

The `Native Windows build` GitHub Actions workflow also uploads
`profiledeck-windows-x64` with the executable. Neither the NSH CLI nor a
JavaScript runtime is needed for this Rust-only build. Run the platform-neutral
unit tests on Linux with `cargo test --locked --manifest-path native/Cargo.toml`.

## Use

1. Open ProfileDeck as the same standard Windows user that runs Edge and Chrome.
2. Choose Edge or Chrome and optionally filter by profile name or directory.
   Select a profile and click **+ Add**. The app reads the browser's existing
   `%LOCALAPPDATA%\Microsoft\Edge\User Data\Local State` or
   `%LOCALAPPDATA%\Google\Chrome\User Data\Local State` and lets the browser
   open that real profile. It does not copy or read its cookies, passwords, or
   extension data.
3. The **1 / 2 / 4 / 6** layout buttons choose the visible grid size. Narrower
   layouts hide extra panes without closing their windows; select a numbered
   pane to reveal it. **Settings** can refresh the profile list or detach the
   active window. Closing ProfileDeck normally returns its docked windows to
   the desktop instead of terminating a shared browser process.

While a pane is opening, avoid manually opening another window in the same
browser. Chromium may forward `--new-window` to an existing browser process, so
ProfileDeck looks for a new top-level Chromium window from the matching browser
executable; if several candidates appear, none is docked. Cross-process
reparenting is best-effort: different privilege levels, display scaling,
browser updates, or browser policies may interfere with docking or popups.

## Windows smoke test

Start Edge and Chrome normally with existing profiles and leave those windows
open. Launch a pane from each browser in ProfileDeck and confirm that the
original windows stay outside the deck and that the docked windows show the
expected profile, existing site login and extensions. Add six panes, exercise
all four layouts, resize the deck, click inside different panes to check the
active border, and then detach one pane and exit. The remaining browser windows
should be restored to the desktop and remain usable.
