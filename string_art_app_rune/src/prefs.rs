//! Language and unit system preferences popover in the title bar.

use rune::{Color, Cursor, El, Tx, col, icon, row};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Placement, Popover, SegmentedControl};
use string_art_session::i18n::{self, SUPPORTED_LOCALES};
use string_art_session::units::{self, UnitSystem};

use crate::app::State;
use crate::{t, theme};

const UNITS: [UnitSystem; 2] = [UnitSystem::Metric, UnitSystem::Imperial];

/// The title-bar button that opens the preferences popover.
pub fn button(s: &State, k: &Kit, overlays: &mut Vec<El>) -> El {
    let current_locale = i18n::locale();
    let current_units = units::current();
    let unit_badge = current_units.size_unit().symbol();
    let label = format!("{} · {}", current_locale.to_ascii_uppercase(), unit_badge);

    let trigger = Button::new(label)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut State, _: &mut Tx| {
            s.prefs_open = !s.prefs_open;
        })
        .build(k)
        .key("preferences-trigger");

    let unit_labels = [t!("prefs.units.metric"), t!("prefs.units.imperial")];
    let unit_index = UNITS.iter().position(|&u| u == current_units);

    let languages = SUPPORTED_LOCALES.iter().map(|&(code, native_name)| {
        let active = current_locale == code;
        row()
            .key(format!("lang-{code}"))
            .role("radio")
            .checked(active)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .items_center()
            .justify_between()
            .px(10.)
            .py(6.)
            .radius(k.radius.md)
            .fill(if active {
                k.c.pressed
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut State, _: &mut Tx| {
                s.set_language(code);
            })
            .child(theme::body(native_name, k))
            .children(active.then(|| icon(k.glyph.check_small, 14.).color(k.c.bg_accent)))
    });

    let body = col()
        .w_full()
        .gap(16.)
        .child(
            col()
                .w_full()
                .gap(8.)
                .child(theme::hint(t!("prefs.units"), k))
                .child(
                    SegmentedControl::new(&unit_labels, unit_index)
                        .key("prefs-units")
                        .label(t!("prefs.units"))
                        .on_pick(|s: &mut State, index, _| {
                            s.set_units(UNITS[index]);
                        })
                        .build(k),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(6.)
                .child(theme::hint(t!("prefs.language"), k))
                .child(col().w_full().gap(2.).children(languages)),
        );

    Popover::new("preferences")
        .trigger(trigger)
        .open(s.prefs_open)
        .placement(Placement::BottomEnd)
        .min_width(250.)
        .padding(16.)
        .label(t!("prefs.title"))
        .on_close(|s: &mut State| s.prefs_open = false)
        .child(body)
        .build(k, overlays)
}
