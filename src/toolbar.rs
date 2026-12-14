use crate::desktop::{Action, Snapshot, ToolbarLink, send};
use nsh_base::{button, input};
use nsh_core::{
    element::{AnyValue, PropError, PropSpec, Slot, TsTypes},
    prelude::*,
};
use std::{
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

pub const HEIGHT: i32 = 52;
pub const SEARCH_HEIGHT: i32 = 92;
pub const PROFILE_COLORS: [u32; 6] = [0xf5a764, 0x72b3fa, 0x6ed8b3, 0xb99bfc, 0xf188a5, 0xe5cd76];
const FONT: &str = "Segoe UI Variable";

fn label(value: &'static str) -> impl IntoElement {
    text(value)
        .font_family(FONT)
        .text_color(rgb(0xaab4c6))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
}

fn control(
    name: &'static str,
    width: f32,
    background: u32,
    selected: impl Fn() -> bool + 'static,
    click: impl Fn() + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    let selected = Rc::new(selected);
    let ring = selected.clone();
    button()
        .accessibility_label(name)
        .tooltip(text(name).font_family(FONT))
        .w(px(width))
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(if width == 28.0 { 14.0 } else { 6.0 }))
        .border_1()
        .border_color(move || {
            if ring() {
                rgb(0xe79855)
            } else {
                rgb(background)
            }
        })
        .bg(move || {
            if selected() {
                rgb(0x423125)
            } else {
                rgb(background)
            }
        })
        .hover(|s| s.bg(rgb(0x3d4758)))
        .active(|s| s.bg(rgb(0x4e3829)))
        .on_press(click)
        .child(content)
}

fn caption(value: &'static str) -> impl IntoElement {
    text(value)
        .font_family(FONT)
        .text_color(rgb(0xe1e6ef))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
}

fn icon(value: &'static str) -> impl IntoElement {
    text(value)
        .font_family("Segoe MDL2 Assets")
        .text_color(rgb(0xbfcce0))
        .text_size(px(13.0))
}

fn divider() -> impl IntoElement {
    view().w(px(1.0)).h(px(24.0)).bg(rgb(0x393f4c))
}

fn grid(count: usize, columns: usize, color: u32, filled: bool) -> impl IntoElement {
    (0..count.div_ceil(columns)).fold(view().flex_col().gap(px(2.0)), |grid, _| {
        grid.child((0..columns).fold(view().flex_row().gap(px(2.0)), |row, _| {
            let dot = view().w(px(5.0)).h(px(5.0)).rounded(px(1.0));
            row.child(if filled {
                dot.bg(rgb(color))
            } else {
                dot.border_1().border_color(rgb(color))
            })
        }))
    })
}

#[derive(Clone, Default)]
pub struct ToolbarProps {
    pub host: isize,
    pub shared: Arc<Mutex<Snapshot>>,
    pub link: ToolbarLink,
}

impl PartialEq for ToolbarProps {
    fn eq(&self, other: &Self) -> bool {
        self.host == other.host
            && Arc::ptr_eq(&self.shared, &other.shared)
            && self.link == other.link
    }
}

impl Props for ToolbarProps {
    fn spec(_: &mut TsTypes) -> Vec<PropSpec> {
        Vec::new()
    }
    fn initial() -> Self {
        Self::default()
    }
    fn set(&mut self, _: &str, _: Option<AnyValue>) -> Result<bool, PropError> {
        Ok(false)
    }
    fn set_slot(&mut self, _: &str, _: Option<Slot>) -> bool {
        false
    }
    fn set_children(&mut self, _: Children) -> bool {
        false
    }
}

pub struct Toolbar;

impl Component for Toolbar {
    type Props = ToolbarProps;
    type Event = NoEvent;

    fn view(props: ToolbarProps, _: Scope<NoEvent>) -> impl IntoElement {
        toolbar(props)
    }
}

fn toolbar(ToolbarProps { host, shared, link }: ToolbarProps) -> impl IntoElement {
    let snapshot = signal(shared.lock().unwrap().clone());
    let dispatch = move |action| send(host, &link, action);
    spawn(async move {
        loop {
            timer(Duration::from_millis(100)).await;
            let new = shared.lock().unwrap().clone();
            if snapshot.get_untracked() != new {
                snapshot.set(new);
            }
        }
    });
    let query = signal(String::new());
    let search = dispatch.clone();
    let submit = move || {
        let value = query.get_untracked();
        if !value.trim().is_empty() {
            search(Action::SubmitSearch(value));
            query.set(String::new());
        }
    };
    let pills = ["1", "2", "3", "4", "5", "6"].into_iter().enumerate().fold(
        view().flex_row().gap(px(4.0)),
        |row, (index, value)| {
            row.child(control(
                value,
                28.0,
                0x252c39,
                move || snapshot.with(|s| s.active == index),
                {
                    let dispatch = dispatch.clone();
                    move || dispatch(Action::Activate(index))
                },
                text(value)
                    .font_family(FONT)
                    .text_color(rgb(PROFILE_COLORS[index]))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::BOLD),
            ))
        },
    );
    let layouts = [
        (1, 1, "One pane"),
        (2, 2, "Two panes"),
        (4, 2, "Four panes"),
        (6, 3, "Six panes"),
    ]
    .into_iter()
    .fold(
        view()
            .flex_row()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(7.0))
            .bg(rgb(0x11151b)),
        |row, (count, columns, name)| {
            row.child(control(
                name,
                30.0,
                0x11151b,
                move || snapshot.with(|s| s.layout == count),
                {
                    let dispatch = dispatch.clone();
                    move || dispatch(Action::Layout(count))
                },
                grid(count, columns, 0xbfcce0, false),
            ))
        },
    );
    view()
        .flex_1()
        .bg(rgb(0x181c24))
        .px(px(14.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(52.0))
                .gap(px(9.0))
                .child(
                    view()
                        .p(px(6.0))
                        .rounded(px(7.0))
                        .bg(rgb(0x37291f))
                        .child(grid(4, 2, 0xf5a764, true)),
                )
                .child(
                    text("ProfileDeck")
                        .font_family(FONT)
                        .text_color(rgb(0xf2f5fb))
                        .text_size(px(16.0))
                        .font_weight(FontWeight::BOLD),
                )
                .child(
                    text(move || snapshot.with(|s| format!("{}/6", s.occupied)))
                        .font_family(FONT)
                        .text_color(rgb(0xaab4c6))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(divider())
                .child(label("PROFILES"))
                .child(pills)
                .child(control(
                    "Choose an Edge or Chrome profile",
                    108.0,
                    0x252c39,
                    || false,
                    {
                        let dispatch = dispatch.clone();
                        move || dispatch(Action::Pick)
                    },
                    caption("Edge / Chrome ▾"),
                ))
                .child(divider())
                .child(label("LAYOUT"))
                .child(layouts)
                .child(view().flex_1())
                .child(control(
                    "Add profile",
                    30.0,
                    0x252c39,
                    || false,
                    {
                        let dispatch = dispatch.clone();
                        move || dispatch(Action::Add)
                    },
                    icon("\u{E710}"),
                ))
                .child(control(
                    "Search",
                    30.0,
                    0x252c39,
                    move || snapshot.with(|s| s.search),
                    {
                        let dispatch = dispatch.clone();
                        move || dispatch(Action::ToggleSearch)
                    },
                    icon("\u{E721}"),
                ))
                .child(control(
                    "Settings",
                    30.0,
                    0x252c39,
                    || false,
                    move || dispatch(Action::Settings),
                    icon("\u{E713}"),
                )),
        )
        .child(when(
            move || snapshot.with(|s| s.search),
            move || {
                let submit_on_enter = submit.clone();
                view()
                    .flex_row()
                    .h(px(36.0))
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        input()
                            .flex_1()
                            .h(px(30.0))
                            .px(px(8.0))
                            .bg(rgb(0x252c39))
                            .rounded(px(6.0))
                            .text_color(rgb(0xf2f5fb))
                            .placeholder("Search the web in the active browser")
                            .value(move || query.get())
                            .on_change(move |value: &str| query.set(value.to_owned()))
                            .on_submit(move |_: &str| submit_on_enter()),
                    )
                    .child(control(
                        "Go",
                        48.0,
                        0x252c39,
                        || false,
                        submit.clone(),
                        caption("Go"),
                    ))
            },
        ))
}
