//! The imported images: the sidebar, and the picker of narrow windows.

use rune::{Cursor, Cx, El, SurfaceFit, Tx, col, el, icon, row};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, Kit, Sheet, glyphs};
use string_art_session::i18n::{format_display_number, tr_plural};

use crate::app::{ImageView, State};
use crate::import;
use crate::{t, theme};

pub fn sidebar(s: &State, rail: bool, k: &Kit) -> El {
    let images = s.images.iter().enumerate().map(|(index, image)| {
        let row =
            image_row(index, s.active == Some(index), k).help(image.workspace.image().name.clone());
        if rail {
            row.justify_center().child(thumbnail(image, 32., k))
        } else {
            let count = image.workspace.computations().len();
            row.child(thumbnail(image, 32., k))
                .child(name(image, k).grow(1.))
                .child(theme::hint(format_display_number(count as f64), k))
        }
    });
    let import = if rail {
        IconButton::new(&glyphs::PLUS)
            .label(t!("sidebar.import"))
            .control_size(ControlSize::Large)
            .disabled(!import::can_pick(s))
            .on_press(import::pick)
            .build(k)
    } else {
        Button::new(t!("sidebar.import"))
            .icon(&glyphs::PLUS)
            .control_size(ControlSize::Large)
            .disabled(!import::can_pick(s))
            .on_press(import::pick)
            .build(k)
            .w_full()
    };

    col()
        .key("image-sidebar")
        .w(if rail {
            theme::SIDEBAR_RAIL_WIDTH
        } else {
            theme::SIDEBAR_WIDTH
        })
        .h_full()
        .min_h(0.)
        .padding(8.)
        .gap(8.)
        .fill(k.c.layer_01)
        .border_sides([0., 1., 0., 0.], k.c.border_muted)
        .child(
            k.scroll_bar(
                col()
                    .key("image-list")
                    .w_full()
                    .gap(4.)
                    .children(images)
                    .scroll(Default::default()),
            )
            .w_full()
            .grow(1.)
            .min_h(0.),
        )
        .child(
            row()
                .w_full()
                .justify_center()
                .child(import.key("sidebar-import")),
        )
}

/// The button of the title bar that opens the picker.
pub fn switcher(image: &ImageView, k: &Kit) -> El {
    row()
        .key("image-switcher")
        .role("button")
        .label(t!("sidebar.title"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .items_center()
        .gap(8.)
        .px(8.)
        .py(4.)
        .max_w(240.)
        .radius(k.radius.md)
        .border(1., k.c.border_muted)
        .hover_fill(k.c.hover)
        .on_press(|s: &mut State, _: &mut Tx| {
            let _ = s.picker.open();
        })
        .child(thumbnail(image, 22., k))
        .child(name(image, k))
        .child(icon(k.glyph.chevron_down, 12.).color(k.c.icon_muted))
}

/// The sheet with every image, while it is open.
pub fn picker(s: &State, k: &Kit, cx: &Cx<State>, overlays: &mut Vec<El>) {
    let rows = s.images.iter().enumerate().map(|(index, image)| {
        let source = image.workspace.image();
        let meta = t!(
            "sidebar.image_meta",
            width = format_display_number(f64::from(source.width)),
            height = format_display_number(f64::from(source.height)),
            computations = tr_plural("sidebar.computations", image.workspace.computations().len()),
        );
        image_row(index, s.active == Some(index), k)
            .child(thumbnail(image, 38., k))
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .gap(2.)
                    .child(name(image, k))
                    .child(theme::hint(meta, k)),
            )
    });
    let import = Button::new(t!("sidebar.import"))
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::ExtraLarge)
        .disabled(!import::can_pick(s))
        .on_press(|s: &mut State, tx: &mut Tx| {
            let _ = s.picker.close();
            import::pick(s, tx);
        })
        .build(k)
        .key("picker-import")
        .w_full();

    Sheet::new("image-picker", &s.picker)
        .title(t!("sidebar.title"))
        .close_label(t!("common.close"))
        .bind(|s: &mut State| &mut s.picker)
        .child(col().w_full().gap(4.).children(rows))
        .footer(import)
        .build(k, cx, overlays);
}

fn image_row(index: usize, active: bool, k: &Kit) -> El {
    row()
        .key(format!("image-{index}"))
        .role("radio")
        .checked(active)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .items_center()
        .gap(10.)
        .padding(6.)
        .radius(k.radius.md)
        .fill(if active {
            k.c.pressed
        } else {
            rune::Color::TRANSPARENT
        })
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut State, _: &mut Tx| {
            s.select_image(index);
            let _ = s.picker.close();
        })
}

fn name(image: &ImageView, k: &Kit) -> El {
    theme::body(image.workspace.image().name.clone(), k).truncate()
}

fn thumbnail(image: &ImageView, size: f32, k: &Kit) -> El {
    el().size(size, size)
        .radius(k.radius.sm)
        .pixels_fit(&image.picture, SurfaceFit::Fill)
}
