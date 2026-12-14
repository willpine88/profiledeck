use crate::desktop::{Action, Snapshot, ToolbarLink, send};
use nsh_base::{button, input};
use nsh_core::{
    element::{AnyValue, PropError, PropSpec, Slot, TsTypes},
    prelude::*,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub const HEIGHT: i32 = 76;
pub const SEARCH_HEIGHT: i32 = 114;

fn label(value: &'static str) -> impl IntoElement {
    text(value)
        .text_color(rgb(0xaab4c6))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
}

fn control(
    value: &'static str,
    width: f32,
    selected: impl Fn() -> bool + 'static,
    click: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w(px(width))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded(px(if width < 30.0 { 14.0 } else { 6.0 }))
        .bg(move || {
            if selected() {
                rgb(0x75451e)
            } else {
                rgb(0x252c39)
            }
        })
        .hover(|s| s.bg(rgb(0x3d4758)))
        .on_press(click)
        .child(
            text(value)
                .text_color(rgb(0xf1e7dd))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD),
        )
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
                27.0,
                move || snapshot.with(|s| s.active == index),
                {
                    let dispatch = dispatch.clone();
                    move || dispatch(Action::Activate(index))
                },
            ))
        },
    );
    let layouts = [(1, "1"), (2, "2"), (4, "4"), (6, "6")].into_iter().fold(
        view().flex_row().gap(px(4.0)),
        |row, (count, value)| {
            row.child(control(
                value,
                28.0,
                move || snapshot.with(|s| s.layout == count),
                {
                    let dispatch = dispatch.clone();
                    move || dispatch(Action::Layout(count))
                },
            ))
        },
    );
    view()
        .flex_1()
        .bg(rgb(0x181c24))
        .px(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(48.0))
                .gap(px(8.0))
                .child(text("▦").text_color(rgb(0xf5a764)).text_size(px(21.0)))
                .child(
                    text("ProfileDeck")
                        .text_color(rgb(0xf2f5fb))
                        .text_size(px(16.0))
                        .font_weight(FontWeight::BOLD),
                )
                .child(label("PROFILES"))
                .child(pills)
                .child(control("Edge / Chrome ▾", 104.0, || false, {
                    let dispatch = dispatch.clone();
                    move || dispatch(Action::Pick)
                }))
                .child(label("LAYOUT"))
                .child(layouts)
                .child(view().flex_1())
                .child(control("+", 32.0, || false, {
                    let dispatch = dispatch.clone();
                    move || dispatch(Action::Add)
                }))
                .child(control(
                    "Search",
                    58.0,
                    move || snapshot.with(|s| s.search),
                    {
                        let dispatch = dispatch.clone();
                        move || dispatch(Action::ToggleSearch)
                    },
                ))
                .child(control(
                    "Settings",
                    64.0,
                    || false,
                    move || dispatch(Action::Settings),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(26.0))
                .gap(px(8.0))
                .child(
                    text(move || {
                        snapshot.with(|s| format!("PANE {}  ·  {}", s.active + 1, s.profile))
                    })
                    .text_color(rgb(0xffc38f))
                    .text_size(px(12.0)),
                )
                .child(view().flex_1())
                .child(
                    text(move || snapshot.with(|s| s.status.clone()))
                        .text_color(rgb(0xaab4c6))
                        .text_size(px(12.0)),
                ),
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
                    .child(control("Go", 48.0, || false, submit.clone()))
            },
        ))
}
