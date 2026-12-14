use nsh_base::{button, input};
use nsh_core::prelude::*;
use profiledeck::grid::{Layout, SLOT_COUNT};
use profiledeck::profiles::{Browser, Profile};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

const BACKGROUND: AdaptiveColor = AdaptiveColor::rgb(0x151a24, 0x151a24);
const BUTTON: AdaptiveColor = AdaptiveColor::rgb(0x252d3e, 0x252d3e);
const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x315eb6, 0x315eb6);
const TEXT: AdaptiveColor = AdaptiveColor::rgb(0xe8edf8, 0xe8edf8);
const MUTED: AdaptiveColor = AdaptiveColor::rgb(0xa7b4cc, 0xa7b4cc);
const PAGE_SIZE: usize = 4;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub profiles: Vec<Profile>,
    pub slots: [Option<Profile>; SLOT_COUNT],
    pub layout: Layout,
    pub active: usize,
    pub status: String,
    pub pending: bool,
}

pub(crate) enum Command {
    Activate(usize),
    Layout(Layout),
    Launch(Profile),
    Detach,
    Refresh,
}

type Bridge = (Snapshot, VecDeque<Command>);
static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);

fn bridge() -> MutexGuard<'static, Option<Bridge>> {
    BRIDGE.lock().unwrap()
}

pub(crate) fn publish(snapshot: Snapshot) {
    let mut bridge = bridge();
    bridge
        .get_or_insert_with(|| (Snapshot::default(), VecDeque::new()))
        .0 = snapshot;
}

pub(crate) fn drain() -> VecDeque<Command> {
    bridge()
        .as_mut()
        .map(|(_, queue)| std::mem::take(queue))
        .unwrap_or_default()
}

fn submit(command: Command) {
    if let Some((_, queue)) = bridge().as_mut() {
        queue.push_back(command);
    }
}

fn current() -> Snapshot {
    bridge()
        .as_ref()
        .map(|(state, _)| state.clone())
        .unwrap_or_default()
}

fn chip(
    label: impl Fn() -> String + 'static,
    selected: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .h(px(30.0))
        .px(px(10.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(9.0))
        .bg(move || if selected() { ACCENT } else { BUTTON })
        .on_press(press)
        .child(text(label).text_size(px(13.0)).text_color(TEXT))
}

fn filtered(state: &Snapshot, browser: Browser, query: &str) -> Vec<Profile> {
    state
        .profiles
        .iter()
        .filter(|p| p.browser == browser && p.matches(query))
        .cloned()
        .collect()
}

fn short_label(label: &str) -> String {
    if label.chars().count() > 15 {
        label.chars().take(14).chain(['…']).collect()
    } else {
        label.to_owned()
    }
}

#[component]
pub fn Toolbar() -> impl IntoElement {
    let state = signal(current());
    let browser = signal(
        if state
            .get_untracked()
            .profiles
            .iter()
            .any(|p| p.browser == Browser::Edge)
        {
            Browser::Edge
        } else {
            Browser::Chrome
        },
    );
    let query = signal(String::new());
    let page = signal(0usize);
    let selected = signal(None::<Profile>);
    let settings = signal(false);
    let _refresh = set_interval(Duration::from_millis(100), move || {
        let next = current();
        if next != state.get_untracked() {
            state.set(next);
        }
    });
    let matches = move || filtered(&state.get(), browser.get(), &query.get());
    let at = move |index: usize| matches().get(page.get() * PAGE_SIZE + index).cloned();

    view()
        .flex_1()
        .px(px(12.0))
        .py(px(6.0))
        .gap(px(4.0))
        .bg(BACKGROUND)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(text("ProfileDeck").text_size(px(16.0)).text_color(TEXT))
                .child((0..SLOT_COUNT).map(move |i| {
                    chip(
                        move || {
                            let state = state.get();
                            match &state.slots[i] {
                                Some(p) => format!("{} {}", i + 1, &p.browser.name()[..1]),
                                None => (i + 1).to_string(),
                            }
                        },
                        move || state.get().active == i,
                        move || submit(Command::Activate(i)),
                    )
                }))
                .child(view().flex_1())
                .child(text("Layout").text_size(px(12.0)).text_color(MUTED))
                .child(Layout::ALL.into_iter().map(move |layout| {
                    chip(
                        move || layout.count().to_string(),
                        move || state.get().layout == layout,
                        move || submit(Command::Layout(layout)),
                    )
                }))
                .child(chip(
                    || "⚙ Settings".into(),
                    move || settings.get(),
                    move || settings.update(|value| *value = !*value),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(Browser::ALL.into_iter().map(move |kind| {
                    chip(
                        move || kind.name().into(),
                        move || browser.get() == kind,
                        move || {
                            browser.set(kind);
                            selected.set(None);
                            page.set(0);
                        },
                    )
                }))
                .child(
                    input()
                        .placeholder("Search profiles")
                        .value(query)
                        .on_change(move |value: &str| {
                            query.set(value.to_owned());
                            selected.set(None);
                            page.set(0);
                        })
                        .flex_1()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(9.0))
                        .bg(BUTTON)
                        .text_color(TEXT)
                        .placeholder_color(MUTED.dark),
                )
                .child(chip(
                    || "+ Add".into(),
                    move || state.get().pending,
                    move || {
                        let rows = matches();
                        if let Some(profile) = selected
                            .get()
                            .filter(|p| rows.contains(p))
                            .or_else(|| at(0))
                        {
                            submit(Command::Launch(profile));
                        }
                    },
                )),
        )
        .child(dynamic(move || {
            if settings.get() {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(chip(
                        || "Refresh profiles".into(),
                        || false,
                        || submit(Command::Refresh),
                    ))
                    .child(chip(
                        || "Detach active pane".into(),
                        || false,
                        || submit(Command::Detach),
                    ))
                    .child(
                        text("Docked windows return to the desktop when ProfileDeck closes.")
                            .text_size(px(12.0))
                            .text_color(MUTED),
                    )
            } else {
                let count = matches().len();
                let start = page.get() * PAGE_SIZE;
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        (start..count.min(start + PAGE_SIZE))
                            .enumerate()
                            .map(move |(i, _)| {
                                chip(
                                    move || at(i).map(|p| short_label(&p.name)).unwrap_or_default(),
                                    move || {
                                        at(i).is_some_and(|p| selected.get().as_ref() == Some(&p))
                                    },
                                    move || selected.set(at(i)),
                                )
                            }),
                    )
                    .child((page.get() > 0 || count > PAGE_SIZE).then(|| {
                        chip(
                            || "‹".into(),
                            || false,
                            move || page.update(|n| *n = n.saturating_sub(1)),
                        )
                    }))
                    .child((count > PAGE_SIZE).then(|| {
                        chip(
                            || "›".into(),
                            || false,
                            move || {
                                if (page.get() + 1) * PAGE_SIZE < matches().len() {
                                    page.update(|n| *n += 1);
                                }
                            },
                        )
                    }))
                    .child(view().flex_1())
                    .child(
                        text(move || {
                            let status = state.get().status;
                            if !status.is_empty() {
                                status
                            } else if matches().is_empty() {
                                "No matching profiles".into()
                            } else {
                                selected
                                    .get()
                                    .map(|p| format!("Selected: {}", p.name))
                                    .unwrap_or_else(|| "Choose a profile, then + Add".into())
                            }
                        })
                        .text_size(px(12.0))
                        .text_color(MUTED),
                    )
            }
        }))
}
