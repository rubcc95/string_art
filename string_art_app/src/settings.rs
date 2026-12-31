//! Settings of one image: the ellipse over it, the form and the start button.

mod palette;

use rune::{Cursor, El, Tx, col, el, icon, row};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Hsv, IconButton, Kit, NumberField, SegmentedControl,
    Slider, Switch,
};
use string_art_session::Workspace;
use string_art_session::i18n::{
    decimal_separator_for, format_display_number, format_editable_number, locale,
};
use string_art_session::settings::{
    Colors, DitherSpace, Mode, SelectionCriterion, SettingField, ThreadSettings, Tracing,
};

use crate::app::{ImageView, State};
use crate::{ellipse, t, theme};

pub use palette::Picker;

const FORM_WIDTH: f32 = 360.;

pub fn screen(
    image: usize,
    view: &ImageView,
    picker: &Picker,
    split: bool,
    k: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let preview = preview_frame(ellipse::editor(image, view), k);
    let form = form(image, view, picker, k, overlays);
    if split {
        return row()
            .key("settings")
            .w_full()
            .grow(1.)
            .min_h(0.)
            .gap(24.)
            .padding(24.)
            .child(preview.grow(1.).min_w(0.).h_full())
            .child(
                k.scroll_bar(
                    col()
                        .key("settings-form")
                        .w_full()
                        // Room for the scroll bar and the focus rings.
                        .px(12.)
                        .py(4.)
                        .child(form)
                        .scroll(Default::default()),
                )
                .w(FORM_WIDTH + 24.)
                .h_full()
                .min_h(0.),
            );
    }
    k.scroll_bar(
        col()
            .key("settings-scroll")
            .w_full()
            .items_center()
            .padding(24.)
            .child(
                col()
                    .w_full()
                    .max_w(560.)
                    .gap(20.)
                    .child(preview.w_full().h(280.))
                    .child(form),
            )
            .scroll(Default::default()),
    )
    .w_full()
    .grow(1.)
    .min_h(0.)
}

/// The frame around every image preview.
pub fn preview_frame(content: El, k: &Kit) -> El {
    col()
        .padding(12.)
        .radius(k.radius.xl)
        .border(1., k.c.border_muted)
        .fill(k.c.bg_deep)
        .child(content.w_full().grow(1.).min_h(0.))
}

fn form(image: usize, view: &ImageView, picker: &Picker, k: &Kit, overlays: &mut Vec<El>) -> El {
    let source = view.workspace.image();
    let header = col()
        .w_full()
        .gap(4.)
        .child(theme::title(t!("settings.title"), k))
        .child(theme::body(source.name.clone(), k).truncate())
        .child(theme::hint(
            t!(
                "settings.dimensions",
                width = format_display_number(f64::from(source.width)),
                height = format_display_number(f64::from(source.height)),
            ),
            k,
        ));

    let settings = view.workspace.settings();
    let (locked, mode) = (settings.lock_aspect, settings.mode);
    let lock = IconButton::new(k.glyph.lock)
        .control_size(ControlSize::Regular)
        .label(format!(
            "{} / {}",
            SettingField::Width.label(),
            SettingField::Height.label()
        ))
        .pressed(locked)
        .on_press(move |s: &mut State, _: &mut Tx| edit(s, image, Workspace::toggle_lock))
        .build(k)
        .key("lock-aspect")
        .opacity(if locked { 1. } else { 0.5 });

    // Next to the colors, and next to the lock.
    let apart = [
        SettingField::ThreadWidth,
        SettingField::ThreadOpacity,
        SettingField::Width,
        SettingField::Height,
    ];
    let simple = SettingField::ALL
        .into_iter()
        .filter(|field| field.is_used(mode) && !field.is_advanced() && !apart.contains(field));
    let threads = match mode {
        Mode::Mono => vec![
            colors(image, view, k),
            field(image, view, SettingField::ThreadWidth, k),
            field(image, view, SettingField::ThreadOpacity, k),
        ],
        Mode::Multi => vec![palette::section(image, view, picker, k, overlays)],
    };
    col()
        .w_full()
        .gap(20.)
        .child(header)
        .child(mode_control(image, mode, k))
        .children(threads)
        .children(simple.map(|setting| field(image, view, setting, k)))
        .child(linked_pair(
            field(image, view, SettingField::Width, k),
            field(image, view, SettingField::Height, k),
            lock,
            k,
        ))
        .child(advanced(image, view, k))
        .child(start(image, view, k))
}

/// Whether to draw with one thread or with several.
fn mode_control(image: usize, mode: Mode, k: &Kit) -> El {
    const MODES: [Mode; 2] = [Mode::Mono, Mode::Multi];
    let labels = [t!("settings.mode.mono"), t!("settings.mode.multi")];
    SegmentedControl::new(&labels, MODES.iter().position(|m| *m == mode))
        .key("mode")
        .label(t!("settings.mode.label"))
        .on_pick(move |s: &mut State, index, _| {
            // What is being typed belongs to the thread on screen.
            if let Some(view) = s.images.get_mut(image) {
                view.commit_fields();
                view.workspace.set_mode(MODES[index]);
            }
        })
        .build(k)
}

/// The colors of the thread and of the board, with only one thread.
fn colors(image: usize, view: &ImageView, k: &Kit) -> El {
    let selected = view.workspace.settings().mono.colors;
    let labels = Colors::ALL.map(Colors::label);
    let position = Colors::ALL.iter().position(|c| *c == selected);
    col()
        .key("one-thread")
        .w_full()
        .gap(8.)
        .child(theme::body(t!("settings.colors.label"), k))
        .child(
            SegmentedControl::new(&labels, position)
                .key("colors")
                .fit()
                .label(t!("settings.colors.label"))
                .on_pick(move |s: &mut State, index, _| {
                    edit(s, image, |w| w.set_colors(Colors::ALL[index]));
                })
                .build(k),
        )
}

/// Runs `change` on the workspace of `image`.
fn edit(s: &mut State, image: usize, change: impl FnOnce(&mut Workspace)) {
    if let Some(view) = s.images.get_mut(image) {
        change(&mut view.workspace);
    }
}

fn setting_label(label: String, hint: String, k: &Kit) -> El {
    col()
        .grow(1.)
        .min_w(0.)
        .gap(4.)
        .child(theme::body(label, k))
        .child(theme::hint(hint, k))
}

/// A label, a slider and a number to type.
fn field(image: usize, view: &ImageView, setting: SettingField, k: &Kit) -> El {
    let settings = view.workspace.settings();
    let (min, max) = setting.range(settings);
    let value = setting.value(settings);
    let step = setting.step(settings.units);
    let slot = SettingField::ALL
        .iter()
        .position(|candidate| *candidate == setting)
        .expect("every field is in ALL");

    let number = NumberField::new(&view.fields[slot])
        .controlled_value(Some(value))
        .range(min..=max)
        .step(step)
        .decimals(setting.decimals(settings.units))
        .decimal_separator(decimal_separator_for(&locale()))
        .allow_empty(false)
        .select_all_on_focus(true)
        .suffix(setting.suffix(settings.units))
        .label(setting.label())
        .on_edit_opt(move |s: &mut State| Some(&mut s.images.get_mut(image)?.fields[slot]))
        .on_commit(move |s: &mut State, value| {
            if let Some(value) = value {
                edit(s, image, |w| w.set_field(setting, value));
            }
        })
        .build(k)
        .key(format!("number-{slot}"))
        .w(112.);

    let slider = Slider::new(format!("slider-{slot}"), value as f32)
        .range(min as f32..=max as f32)
        .keyboard_step(step as f32)
        .label(setting.label())
        .hide_label()
        .fill()
        .on_change(move |s: &mut State, value: f32, done| {
            let value = snap(f64::from(value), min, max, step);
            edit(s, image, |w| {
                w.drag_field(setting, value);
                if done {
                    w.release_field();
                }
            });
        })
        .build(k);

    col()
        .key(format!("field-{slot}"))
        .w_full()
        .gap(8.)
        .child(
            row()
                .w_full()
                .gap(12.)
                .child(setting_label(setting.label(), setting.hint(), k))
                .child(number),
        )
        .child(row().w_full().child(slider))
}

/// The nearest multiple of `step` inside the range.
fn snap(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let value = if step > 0. {
        (value / step).round() * step
    } else {
        value
    };
    value.clamp(min, max)
}

/// Two fields with a narrow column to their right that links them.
fn linked_pair(first: El, second: El, middle: El, k: &Kit) -> El {
    let line = || el().w(1.).grow(1.).fill(k.c.border_base);
    row()
        .w_full()
        .gap(8.)
        .child(col().grow(1.).min_w(0.).gap(20.).child(first).child(second))
        .child(
            col()
                .w(28.)
                .py(20.)
                .gap(4.)
                .items_center()
                .child(line())
                .child(middle)
                .child(line()),
        )
}

/// The header of a section that opens and closes.
fn disclosure(
    key: String,
    open: bool,
    title: El,
    k: &Kit,
    toggle: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .items_center()
        .justify_between()
        .py(4.)
        .on_press(move |s: &mut State, _: &mut Tx| toggle(s))
        .child(title)
        .child(
            icon(
                if open {
                    k.glyph.chevron_up
                } else {
                    k.glyph.chevron_down
                },
                14.,
            )
            .color(k.c.icon_muted),
        )
}

/// Walker, tracing, criterion, weights of the colors, rings and resolution,
/// collapsed by default.
fn advanced(image: usize, view: &ImageView, k: &Kit) -> El {
    let open = view.advanced_open;
    let title = theme::body(t!("settings.advanced"), k);
    let header = disclosure("advanced".into(), open, title, k, move |s| {
        if let Some(view) = s.images.get_mut(image) {
            view.advanced_open = !view.advanced_open;
        }
    });
    let section = col()
        .w_full()
        .gap(20.)
        .border_sides([1., 0., 0., 0.], k.c.border_muted)
        .child(header);
    if !open {
        return section;
    }

    let settings = view.workspace.settings();
    let cached = settings.cached;
    let tracing = settings.tracing;
    let tracings = Tracing::ALL.map(Tracing::label);
    let traced = Tracing::ALL.iter().position(|t| *t == tracing);
    let selected = settings.criterion;
    let labels = SelectionCriterion::ALL.map(SelectionCriterion::label);
    let position = SelectionCriterion::ALL.iter().position(|c| *c == selected);
    section
        .child(
            row()
                .w_full()
                .gap(12.)
                .child(setting_label(
                    t!("settings.cached.label"),
                    t!("settings.cached.hint"),
                    k,
                ))
                .child(
                    Switch::new(cached)
                        .key("cached")
                        .label(t!("settings.cached.label"))
                        .hide_label()
                        .on_toggle(move |s: &mut State| edit(s, image, |w| w.set_cached(!cached)))
                        .build(k),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(8.)
                .child(setting_label(
                    t!("settings.tracing.label"),
                    tracing.hint(),
                    k,
                ))
                .child(
                    SegmentedControl::new(&tracings, traced)
                        .key("tracing")
                        .fit()
                        .label(t!("settings.tracing.label"))
                        .on_pick(move |s: &mut State, index, _| {
                            edit(s, image, |w| w.set_tracing(Tracing::ALL[index]));
                        })
                        .build(k),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(8.)
                .child(setting_label(
                    t!("settings.criterion.label"),
                    selected.hint(),
                    k,
                ))
                .child(
                    SegmentedControl::new(&labels, position)
                        .key("criterion")
                        .fit()
                        .label(t!("settings.criterion.label"))
                        .on_pick(move |s: &mut State, index, _| {
                            edit(s, image, |w| {
                                w.set_criterion(SelectionCriterion::ALL[index])
                            });
                        })
                        .build(k),
                ),
        )
        .children(
            (selected == SelectionCriterion::SquaredError)
                .then(|| field(image, view, SettingField::Alpha, k)),
        )
        .children((settings.mode == Mode::Multi).then(|| weights(image, view, k)))
        .children((settings.mode == Mode::Multi).then(|| rings(image, view, k)))
        // The resolution always follows the aspect of the work: there is
        // nothing to toggle here.
        .child(linked_pair(
            field(image, view, SettingField::ResolutionWidth, k),
            field(image, view, SettingField::ResolutionHeight, k),
            el().size(6., 6.).radius(3.).fill(k.c.border_strong),
            k,
        ))
}

/// How the image is shared out among several threads.
fn weights(image: usize, view: &ImageView, k: &Kit) -> El {
    let multi = &view.workspace.settings().multi;
    let selected = multi.dither_space;
    let labels = DitherSpace::ALL.map(DitherSpace::label);
    let position = DitherSpace::ALL.iter().position(|s| *s == selected);
    col()
        .key("weights")
        .w_full()
        .gap(20.)
        .child(
            col()
                .w_full()
                .gap(8.)
                .child(setting_label(
                    t!("settings.dither_space.label"),
                    selected.hint(),
                    k,
                ))
                .child(
                    SegmentedControl::new(&labels, position)
                        .key("dither-space")
                        .fit()
                        .label(t!("settings.dither_space.label"))
                        .on_pick(move |s: &mut State, index, _| {
                            edit(s, image, |w| w.set_dither_space(DitherSpace::ALL[index]));
                        })
                        .build(k),
                ),
        )
        .child(field(image, view, SettingField::Mix, k))
        .children(
            multi
                .uses_softness()
                .then(|| field(image, view, SettingField::Softness, k)),
        )
}

/// The rings and, with more than one, their factors for every color.
fn rings(image: usize, view: &ImageView, k: &Kit) -> El {
    let multi = &view.workspace.settings().multi;
    let threads = if multi.rings > 1 {
        multi.threads()
    } else {
        &[]
    };
    let factors = threads.iter().enumerate().map(|(index, thread)| {
        ring_factors(
            image,
            index,
            thread,
            multi.rings,
            view.factors_open[index],
            k,
        )
    });
    col()
        .key("rings")
        .w_full()
        .gap(12.)
        .child(field(image, view, SettingField::Rings, k))
        .children(factors)
}

/// The factors of the rings for one thread of the palette, collapsed by
/// default. The first ring is always open: there is nothing to set.
fn ring_factors(
    image: usize,
    index: usize,
    thread: &ThreadSettings,
    rings: u8,
    open: bool,
    k: &Kit,
) -> El {
    let color = Hsv::from_srgb8(thread.color);
    let title = row()
        .gap(10.)
        .items_center()
        .child(
            el().size(18., 18.)
                .radius(k.radius.sm)
                .fill(color.to_color())
                .border(1., k.c.border_base),
        )
        .child(theme::body(color.hex(), k));
    let header = disclosure(format!("factors-{index}"), open, title, k, move |s| {
        if let Some(view) = s.images.get_mut(image) {
            view.factors_open[index] = !view.factors_open[index];
        }
    });
    let section = col().w_full().gap(12.).child(header);
    if !open {
        return section;
    }
    let sliders = (1..usize::from(rings)).map(|ring| {
        let value = thread.ring_factors[ring];
        let label = t!("settings.rings.factor", number = (ring + 1).to_string());
        let slider = Slider::new(format!("factor-{index}-{ring}"), value)
            .range(0. ..=1.)
            .keyboard_step(0.01)
            .label(label.clone())
            .hide_label()
            .fill()
            .on_change(move |s: &mut State, value: f32, _| {
                edit(s, image, |w| {
                    w.set_ring_factor(index, ring, f64::from(value));
                });
            })
            .build(k);
        col()
            .w_full()
            .gap(4.)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(theme::body(label, k))
                    .child(theme::body(format_editable_number(f64::from(value), 2), k)),
            )
            .child(row().w_full().child(slider))
    });
    section
        .child(theme::hint(t!("settings.rings.factor_hint"), k))
        .children(sliders)
}

fn start(image: usize, view: &ImageView, k: &Kit) -> El {
    let shortfall = view.workspace.memory_shortfall();
    let button = Button::new(t!("settings.start"))
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::ExtraLarge)
        .disabled(shortfall.is_some())
        .press_on_return(true)
        .on_press(move |s: &mut State, _: &mut Tx| {
            if let Some(view) = s.images.get_mut(image) {
                view.commit_fields();
                view.workspace.start();
            }
        })
        .build(k)
        .key("start")
        .w_full();
    col()
        .w_full()
        .gap(8.)
        .children(shortfall.map(|message| theme::error(message, k)))
        .child(button)
}
