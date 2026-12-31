//! What the form shows of a work of several threads: the color of the board
//! and the palette.

use rune::{Cursor, El, TextEdit, Tx, col, el, row};
use rune_kit::{
    Button, ColorPicker, ColorPickerLabel, ControlSize, Hsv, IconButton, Kit, Placement, Popover,
    glyphs,
};
use string_art_session::Workspace;
use string_art_session::settings::{COLORS, SettingField};

use super::{edit, field, setting_label};
use crate::app::{ImageView, State};
use crate::{t, theme};

/// Side of the squares that show a color.
const SWATCH: f32 = 28.;

/// What the color being picked is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Board,
    /// The selected thread.
    Thread,
}

/// The popover that picks a color. There is only one open at a time.
pub struct Picker {
    open: Option<Target>,
    /// Kept apart from the settings, which have no hue for the grays.
    color: Hsv,
    hex: TextEdit,
}

impl Picker {
    pub fn new() -> Self {
        let color = Hsv::from_srgb8([0; 3]);
        Self {
            open: None,
            color,
            hex: TextEdit::new(color.hex()),
        }
    }

    fn toggle(&mut self, target: Target, color: [u8; 3]) {
        if self.open.take() == Some(target) {
            return;
        }
        self.open = Some(target);
        self.color = Hsv::from_srgb8(color);
        self.hex = TextEdit::new(self.color.hex());
    }
}

pub fn section(
    image: usize,
    view: &ImageView,
    picker: &Picker,
    k: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let multi = &view.workspace.settings().multi;
    let board = color_button(image, Target::Board, multi.board, picker, k, overlays);
    let color = multi.thread().color;
    let thread = color_button(image, Target::Thread, color, picker, k, overlays);

    let swatches = multi.threads().iter().enumerate().map(|(index, thread)| {
        let chosen = index == multi.selected();
        swatch(thread.color, k)
            .key(format!("thread-{index}"))
            .role("radio")
            .label(Hsv::from_srgb8(thread.color).hex())
            .checked(chosen)
            .outline(
                2.,
                2.,
                if chosen {
                    k.c.bg_accent
                } else {
                    k.c.page.alpha(0.)
                },
            )
            .on_press(move |s: &mut State, _: &mut Tx| {
                edit(s, image, |w| w.select_thread(index));
            })
    });
    let add = IconButton::new(&glyphs::PLUS)
        .control_size(ControlSize::Regular)
        .label(t!("settings.palette.add"))
        .disabled(!multi.can_add())
        .on_press(move |s: &mut State, _: &mut Tx| edit(s, image, Workspace::add_thread))
        .build(k)
        .key("add-thread");
    let remove = IconButton::new(k.glyph.close)
        .control_size(ControlSize::Regular)
        .label(t!("settings.palette.remove"))
        .disabled(!multi.can_remove())
        .on_press(move |s: &mut State, _: &mut Tx| edit(s, image, Workspace::remove_thread))
        .build(k)
        .key("remove-thread");

    let suggest = Button::new(t!("settings.palette.suggest"))
        .control_size(ControlSize::Regular)
        .disabled(view.workspace.is_suggesting())
        .on_press(move |s: &mut State, _: &mut Tx| edit(s, image, Workspace::suggest_colors))
        .build(k)
        .key("suggest-colors");

    let selected = col()
        .w_full()
        .gap(16.)
        .padding(12.)
        .radius(k.radius.lg)
        .border(1., k.c.border_muted)
        .child(
            row()
                .w_full()
                .gap(8.)
                .items_center()
                .child(theme::body(t!("settings.palette.color"), k).grow(1.))
                .child(thread)
                .child(remove),
        )
        .child(field(image, view, SettingField::ThreadWidth, k))
        .child(field(image, view, SettingField::ThreadOpacity, k));

    col()
        .key("several-threads")
        .w_full()
        .gap(20.)
        .child(
            row()
                .w_full()
                .gap(12.)
                .items_center()
                .child(setting_label(
                    t!("settings.board.label"),
                    t!("settings.board.hint"),
                    k,
                ))
                .child(board),
        )
        .child(
            col()
                .w_full()
                .gap(12.)
                .child(setting_label(
                    t!("settings.palette.label"),
                    t!("settings.palette.hint"),
                    k,
                ))
                .child(
                    row()
                        .key("palette")
                        .role("radiogroup")
                        .label(t!("settings.palette.label"))
                        .w_full()
                        .gap(10.)
                        .flex_wrap()
                        .items_center()
                        .children(swatches)
                        .child(add),
                )
                .child(row().child(suggest))
                .child(selected),
        )
}

/// A square of `color` that can be pressed.
fn swatch(color: [u8; 3], k: &Kit) -> El {
    el().size(SWATCH, SWATCH)
        .radius(k.radius.md)
        .fill(Hsv::from_srgb8(color).to_color())
        .border(1., k.c.border_base)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
}

/// The color of `target`, that opens the popover to change it.
fn color_button(
    image: usize,
    target: Target,
    color: [u8; 3],
    picker: &Picker,
    k: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let (key, label) = match target {
        Target::Board => ("board-color", t!("settings.board.label")),
        Target::Thread => ("thread-color", t!("settings.palette.color")),
    };
    let open = picker.open == Some(target);
    let trigger = swatch(color, k)
        .key(key)
        .role("button")
        .label(label.clone())
        .on_press(move |s: &mut State, _: &mut Tx| s.color.toggle(target, color));
    let mut popover = Popover::new(format!("{key}-popover"))
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomEnd)
        .padding(16.)
        .label(label)
        .on_close(|s: &mut State| s.color.open = None);
    if open {
        popover = popover.child(
            ColorPicker::new(picker.color)
                .labels(picker_label)
                .swatches(COLORS.map(Hsv::from_srgb8))
                .hex_field(&picker.hex, |s: &mut State| &mut s.color.hex)
                .on_change(move |s: &mut State, hsv, _| {
                    s.color.color = hsv;
                    edit(s, image, |w| match target {
                        Target::Board => w.set_board(hsv.to_srgb8()),
                        Target::Thread => w.set_thread_color(hsv.to_srgb8()),
                    });
                })
                .build(k)
                .key("color-picker"),
        );
    }
    popover.build(k, overlays)
}

/// What the picker says to assistive technology, translated.
fn picker_label(label: ColorPickerLabel) -> Option<String> {
    Some(match label {
        ColorPickerLabel::Square => t!("settings.color.square"),
        ColorPickerLabel::SquareValue {
            saturation,
            brightness,
        } => format!("{saturation} % / {brightness} %"),
        ColorPickerLabel::Hue => t!("settings.color.hue"),
        ColorPickerLabel::Swatches => t!("settings.color.suggested"),
        _ => return None,
    })
}
