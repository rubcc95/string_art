//! Computations of one image: their tabs, live preview and controls.

use rune::{El, SurfaceFit, Tx, col, el, row};
use rune_kit::shell::{TabItem, TabOrientation};
use rune_kit::{Button, ControlSize, IconButton, IconButtonVariant, Kit, Loader, TabStrip, glyphs};
use string_art_session::workspace::ComputationState;

use crate::app::{ImageView, State};
use crate::settings::preview_frame;
use crate::{t, theme};

pub fn tabs(image: usize, view: &ImageView, k: &Kit) -> El {
    let ids: Vec<String> = (0..view.workspace.computations().len())
        .map(|index| index.to_string())
        .collect();
    let active = view.workspace.active().map(|index| index.to_string());
    let tabs = view
        .workspace
        .computations()
        .iter()
        .zip(&ids)
        .map(|(tab, id)| {
            TabItem::<State>::new(id.clone(), tab.name())
                .avatar(state_dot(tab.state(), k))
                .closable(false)
        });
    let new = IconButton::new(&glyphs::PLUS)
        .variant(IconButtonVariant::Ghost)
        .label(t!("settings.title"))
        .pressed(active.is_none())
        .on_press(move |s: &mut State, _: &mut Tx| show(s, image, None))
        .build(k)
        .key("new-computation");
    row()
        .w_full()
        .h(40.)
        .px(8.)
        .items_center()
        .fill(k.c.layer_01)
        .border_sides([0., 0., 1., 0.], k.c.border_muted)
        .child(
            TabStrip::new("computations", TabOrientation::Horizontal)
                .tabs(tabs)
                .active(active.as_deref())
                .fill(k.c.layer_01)
                .trailing_action(new)
                .on_select(move |s: &mut State, id, _| show(s, image, id.parse().ok()))
                .build(k)
                .grow(1.)
                .min_w(0.),
        )
}

/// What a computation is doing, visible from any other tab.
fn state_dot(state: &ComputationState, k: &Kit) -> El {
    let color = match state {
        ComputationState::Running => k.c.bg_accent,
        ComputationState::Finished => k.c.success.icon,
        ComputationState::Failed(_) => k.c.danger.icon,
        ComputationState::Paused => k.c.warning.icon,
        ComputationState::PreparingBoard | ComputationState::Stopped => k.c.icon_faint,
    };
    row()
        .size(16., 16.)
        .center()
        .child(el().size(8., 8.).radius(4.).fill(color))
}

/// Shows a computation, or the settings.
fn show(s: &mut State, image: usize, computation: Option<usize>) {
    if let Some(view) = s.images.get_mut(image) {
        view.commit_fields();
        view.workspace.show(computation);
    }
}

pub fn screen(image: usize, index: usize, view: &ImageView, k: &Kit) -> El {
    let Some(tab) = view.workspace.computations().get(index) else {
        return col();
    };
    let preview = view
        .previews
        .get(index)
        .filter(|pixels| pixels.size() != (0, 0));
    let Some(preview) = preview else {
        // Its state is all there is to say until the first lines arrive.
        let message = match tab.state() {
            ComputationState::PreparingBoard
            | ComputationState::Stopped
            | ComputationState::Failed(_) => tab.status(),
            _ => t!("workspace.empty"),
        };
        let mut screen = col()
            .key("empty")
            .w_full()
            .grow(1.)
            .center()
            .gap(8.)
            .padding(32.)
            .child(theme::title(tab.name(), k))
            .child(theme::hint(message, k).align(rune::Align::Center));
        if *tab.state() == ComputationState::PreparingBoard {
            let cancel = Button::new(t!("computation.cancel"))
                .control_size(ControlSize::Large)
                .on_press(move |s: &mut State, _: &mut Tx| {
                    if let Some(view) = s.images.get_mut(image) {
                        view.workspace.stop(index);
                    }
                })
                .build(k)
                .key("cancel-preparation");
            screen = screen
                .child(Loader::new().essential(true).build(k))
                .child(cancel);
        }
        return screen;
    };

    let failed = matches!(tab.state(), ComputationState::Failed(_));
    let status = if failed {
        theme::error(tab.status(), k)
    } else {
        theme::hint(tab.status(), k)
    };
    let pause = if *tab.state() == ComputationState::Paused {
        t!("computation.resume")
    } else {
        t!("computation.pause")
    };
    let control = |key: &'static str, label: String, act: fn(&mut ImageView, usize)| {
        Button::new(label)
            .control_size(ControlSize::Large)
            .disabled(!tab.is_controllable())
            .press_on_return(true)
            .on_press(move |s: &mut State, _: &mut Tx| {
                if let Some(view) = s.images.get_mut(image) {
                    act(view, index);
                }
            })
            .build(k)
            .key(key)
    };
    let bar = row()
        .w_full()
        .items_center()
        .gap(12.)
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(4.)
                .child(theme::body(tab.progress(), k))
                .child(status),
        )
        .child(control("pause", pause, |view, index| {
            view.workspace.toggle_pause(index)
        }))
        .child(control("stop", t!("computation.stop"), |view, index| {
            view.workspace.stop(index)
        }));

    col()
        .key(format!("computation-{index}"))
        .w_full()
        .grow(1.)
        .min_h(0.)
        .gap(16.)
        .padding(24.)
        .child(
            preview_frame(col().key("preview").pixels_fit(preview, SurfaceFit::Fit), k)
                .w_full()
                .grow(1.)
                .min_h(0.),
        )
        .child(bar)
}
