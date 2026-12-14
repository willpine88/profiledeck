# ProfileDeck

ProfileDeck is an Edge-style desktop browser dashboard. It opens four independent profiles by default and can display up to six in one window.

## Run locally

Install Node.js 22.12 or later, then:

```sh
npm ci
npm start
```

Choose a profile with its numbered pill, or click inside its pane. The orange border marks the active pane. Switch between one, two, four, and six slots using the layout buttons; smaller layouts show the group containing the active profile. Use **+** in the toolbar to add profiles five and six, or the **+** inside a pane to add a tab to that profile. The address line accepts HTTP(S) URLs or Bing search terms, and the toolbar search button sends a Bing query to the active tab. Settings save display names and home pages for new tabs; set a home page to `profiledeck://home/` to restore the built-in start page.

## Package

Run `npm run build:win` to generate two Windows x64 executables under `dist/`:

- **`ProfileDeck-Setup-<version>-x64.exe`** installs ProfileDeck.
- **`ProfileDeck-Portable-<version>-x64.exe`** runs ProfileDeck without installation. Browser profiles still persist in the user's application data.

Build on Windows, or on Linux with Wine that supports running 32-bit Windows programs (used by the NSIS installer builder). The executables are unsigned. Packaged applications do not need Node.js installed. On Linux, `npm run build:linux` builds an AppImage.

## Runtime and Native Shell research

[Native Shell](https://nsh.dev/) is a Rust-first native UI framework with TSX authoring, Rust extensions, grid layout, and native-backed WebViews. Its [WebView data model](https://nsh.dev/docs/web-view-and-video.md#website-data) shares normal persistent website data across views. The documented alternative is incognito, which is non-persistent and, on Windows, shares an in-memory store between open incognito views. Neither supplies a persistent profile shared by that profile's tabs but isolated from other profiles.

ProfileDeck follows the Native Shell view composition model (workspace grid and per-pane chrome around a WebView), but uses Electron rather than the NSH runtime. Each embedded page is an Electron `WebContentsView` assigned to its profile's own persistent Chromium partition; tabs in the same profile share cookies and site storage, while tabs in other profiles do not. Browsing pages are sandboxed and do not have access to the toolbar IPC. The user agent includes an Edge-style `Edg/` token, but these are **not** Microsoft Edge installations or existing Edge profiles. Launching Edge with separate `--user-data-dir` values would open external browser windows rather than embed them here. Edge Sync and Edge extensions are not included. Website permissions such as camera and microphone are denied in this first version. Site data and settings persist; open tabs do not persist after quitting.

## Verify

```sh
npm test
npm run test:e2e            # With a desktop display
xvfb-run -a npm run test:e2e # Without a desktop display on Linux
```

The desktop test launches the app, switches all four layouts, checks tabs and navigation, then opens the same origin in two profiles. It writes a cookie and a localStorage value in profile 1, checks both are absent in profile 2, and verifies the behavior survives a restart. It also checks that profile settings persist and apply to new tabs. To regenerate the screenshots on a Linux X11 desktop with `xdotool` and ImageMagick installed, set `PROFILEDECK_SCREENSHOTS="$PWD/docs/screenshots"` when running the desktop test.

| Four panes | Six panes |
| --- | --- |
| [![Four independent panes](docs/screenshots/four-panes.png)](docs/screenshots/four-panes.png) | [![Six panes with profile 2 active](docs/screenshots/six-panes.png)](docs/screenshots/six-panes.png) |

[![Two profiles at the same origin, with different values](docs/screenshots/session-isolation.png)](docs/screenshots/session-isolation.png)
