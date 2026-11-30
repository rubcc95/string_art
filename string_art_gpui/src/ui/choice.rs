//! On/off switch and segmented choice, for settings that are not numbers.

use gpui::{Div, ElementId, Stateful, div, prelude::*, px, rgb};

use super::{ACCENT, BORDER, FAINT, MUTED, PANEL, TEXT};

/// Pill-shaped on/off switch. The caller adds the click handler.
pub fn toggle_switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .cursor_pointer()
        .flex()
        .when(on, |track| track.justify_end())
        .bg(rgb(if on { ACCENT } else { BORDER }))
        .child(div().size(px(16.)).rounded_full().bg(rgb(0xffffff)))
}

/// One option of a segmented control. Put the options of one choice side by
/// side inside [`segmented`].
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .justify_center()
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .truncate()
        .when(selected, |segment| {
            segment.bg(rgb(ACCENT)).text_color(rgb(0xffffff))
        })
        .when(!selected, |segment| {
            segment
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|style| style.text_color(rgb(TEXT)))
        })
        .child(label.into())
}

/// Container of the [`segment`]s of one choice.
pub fn segmented() -> Div {
    div()
        .w_full()
        .flex()
        .gap_1()
        .p_1()
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
}

/// Label and hint of a setting, the same as a slider's.
pub fn setting_label(label: impl Into<String>, hint: impl Into<String>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_sm().text_color(rgb(TEXT)).child(label.into()))
        .child(div().text_xs().text_color(rgb(FAINT)).child(hint.into()))
}
