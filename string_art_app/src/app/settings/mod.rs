//! Per-image settings panel and its model.

mod model;

pub(super) use model::{Axis, SelectionCriterion, SettingField, Settings};

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Render, Subscription, Window, div, prelude::*, rgb,
};
use rust_i18n::t;

use crate::ui::{self, SliderField, SliderFieldEvent};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SettingsPanelEvent {
    Changed(Settings),
    /// A slider was released after a drag.
    Released,
}

pub(super) struct SettingsPanel {
    settings: Settings,
    fields: Vec<(SettingField, Entity<SliderField>)>,
    /// Focus handle of the workspace's start button. It follows the numeric
    /// fields in the tab order and is owned here so the button can be rendered
    /// outside the panel.
    start_focus: FocusHandle,
    /// Whether the advanced section is expanded.
    advanced_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsPanelEvent> for SettingsPanel {}

impl SettingsPanel {
    pub fn new(settings: Settings, cx: &mut Context<Self>) -> Self {
        let mut fields = Vec::new();
        let mut subscriptions = Vec::new();

        for field in SettingField::ALL {
            let (min, max) = field.range(&settings);
            let slider = cx.new(|cx| {
                SliderField::new(
                    field.label(),
                    field.hint(),
                    field.suffix(settings.units),
                    field.value(&settings),
                    min,
                    max,
                    field.step(settings.units),
                    field.decimals(settings.units),
                    cx,
                )
            });
            let subscription = cx.subscribe(&slider, move |this, _, event, cx| match *event {
                SliderFieldEvent::Changed(value) => this.on_field_changed(field, value, cx),
                SliderFieldEvent::Released => cx.emit(SettingsPanelEvent::Released),
            });
            fields.push((field, slider));
            subscriptions.push(subscription);
        }

        Self {
            settings,
            fields,
            // Tab stops without an explicit index default to 0, so index 1
            // places the button after every numeric field.
            start_focus: cx.focus_handle().tab_stop(true).tab_index(1),
            advanced_open: false,
            _subscriptions: subscriptions,
        }
    }

    #[allow(dead_code)]
    pub fn settings(&self) -> Settings {
        self.settings
    }

    pub fn start_focus(&self) -> FocusHandle {
        self.start_focus.clone()
    }

    /// Keeps the physical size in proportion with the ellipse after it has
    /// been resized. The width stays fixed unless the resulting height leaves
    /// the accepted range.
    pub fn set_ellipse_aspect(&mut self, aspect: f64, cx: &mut Context<Self>) {
        if (f64::from(self.settings.aspect()) - aspect).abs() <= 1e-6 {
            return;
        }
        self.settings.set_ellipse_aspect(aspect);
        self.sync_size_sliders(cx);
        cx.emit(SettingsPanelEvent::Changed(self.settings));
    }

    #[allow(dead_code)]
    pub fn set_settings(&mut self, settings: Settings, cx: &mut Context<Self>) {
        self.settings = settings;
        for (field, slider) in &self.fields {
            let (min, max) = field.range(&settings);
            let value = field.value(&settings);
            slider.update(cx, |slider, cx| {
                slider.set_range(min, max, cx);
                slider.set_value(value, cx);
            });
        }
        cx.notify();
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, slider) in &self.fields {
            slider.update(cx, |slider, cx| slider.commit(window, cx));
        }
        let values = self
            .fields
            .iter()
            .map(|(field, slider)| (*field, slider.read(cx).value()))
            .collect::<Vec<_>>();
        for (field, value) in values {
            self.settings.apply(field, value);
        }
        cx.emit(SettingsPanelEvent::Changed(self.settings));
    }

    /// Whether the pointer is dragging any slider.
    pub fn is_dragging(&self, cx: &gpui::App) -> bool {
        self.fields
            .iter()
            .any(|(_, slider)| slider.read(cx).is_dragging())
    }

    /// Takes the proportion the ellipse could reach when it could not take
    /// the one the form asked for. The dimension along `kept` stays; the other
    /// one is corrected. Nothing is emitted: the caller already knows.
    pub fn correct_aspect(&mut self, kept: Axis, aspect: f64, cx: &mut Context<Self>) {
        self.settings.set_aspect_keeping(kept, aspect);
        self.sync_size_sliders(cx);
    }

    fn sync_size_sliders(&mut self, cx: &mut Context<Self>) {
        for field in [SettingField::Width, SettingField::Height] {
            let value = field.value(&self.settings);
            if let Some(slider) = self.slider(field) {
                slider.update(cx, |slider, cx| slider.set_value(value, cx));
            }
        }
        self.sync_resolution_sliders(cx);
    }

    /// The resolution follows the aspect: its range and both sides change
    /// with it, and each side changes with the other.
    fn sync_resolution_sliders(&mut self, cx: &mut Context<Self>) {
        for field in [
            SettingField::ResolutionWidth,
            SettingField::ResolutionHeight,
        ] {
            let (min, max) = field.range(&self.settings);
            let value = field.value(&self.settings);
            if let Some(slider) = self.slider(field) {
                slider.update(cx, |slider, cx| {
                    slider.set_range(min, max, cx);
                    slider.set_value(value, cx);
                });
            }
        }
    }

    fn toggle_lock(&mut self, cx: &mut Context<Self>) {
        self.settings.lock_aspect = !self.settings.lock_aspect;
        cx.emit(SettingsPanelEvent::Changed(self.settings));
        cx.notify();
    }

    /// Width and height of the work, with the lock that links them in a
    /// narrow column to their right.
    fn size_fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lock = ui::lock_button("settings-lock-aspect", self.settings.lock_aspect)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_lock(cx)));
        self.linked_pair(SettingField::Width, SettingField::Height, lock)
    }

    /// Two fields side by side with a narrow column to their right that links
    /// them, with `middle` halfway between.
    fn linked_pair(
        &self,
        first: SettingField,
        second: SettingField,
        middle: impl IntoElement,
    ) -> impl IntoElement {
        let column = div()
            .flex_none()
            .w(gpui::px(28.))
            .py(gpui::px(22.))
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(ui::link_line())
            .child(middle)
            .child(ui::link_line());

        div()
            .w_full()
            .flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .children(self.slider(first))
                    .children(self.slider(second)),
            )
            .child(column)
    }

    fn set_cached(&mut self, cached: bool, cx: &mut Context<Self>) {
        if self.settings.cached != cached {
            self.settings.cached = cached;
            cx.emit(SettingsPanelEvent::Changed(self.settings));
            cx.notify();
        }
    }

    fn set_criterion(&mut self, criterion: SelectionCriterion, cx: &mut Context<Self>) {
        if self.settings.criterion != criterion {
            self.settings.criterion = criterion;
            cx.emit(SettingsPanelEvent::Changed(self.settings));
            cx.notify();
        }
    }

    fn slider(&self, field: SettingField) -> Option<Entity<SliderField>> {
        self.fields
            .iter()
            .find(|(candidate, _)| *candidate == field)
            .map(|(_, slider)| slider.clone())
    }

    /// Walker and selection criterion, collapsed by default.
    fn advanced(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.advanced_open;
        let header = div()
            .id("settings-advanced")
            .flex()
            .items_center()
            .justify_between()
            .py_1()
            .cursor_pointer()
            .text_sm()
            .text_color(rgb(ui::MUTED))
            .hover(|style| style.text_color(rgb(ui::TEXT)))
            .child(t!("settings.advanced").to_string())
            .child(if open { "▾" } else { "▸" })
            .on_click(cx.listener(|this, _, _, cx| {
                this.advanced_open = !this.advanced_open;
                cx.notify();
            }));

        let mut section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_5()
            .pt_3()
            .border_t_1()
            .border_color(rgb(ui::BORDER))
            .child(header);
        if !open {
            return section;
        }

        let cached = self.settings.cached;
        section = section.child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(ui::setting_label(
                    t!("settings.cached.label"),
                    t!("settings.cached.hint"),
                ))
                .child(
                    ui::toggle_switch("settings-cached", cached)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_cached(!cached, cx))),
                ),
        );

        let selected = self.settings.criterion;
        let segments = SelectionCriterion::ALL
            .into_iter()
            .enumerate()
            .map(|(index, criterion)| {
                ui::segment(
                    ("settings-criterion", index),
                    criterion.label(),
                    criterion == selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_criterion(criterion, cx)))
            });
        section = section.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(ui::setting_label(
                    t!("settings.criterion.label"),
                    selected.hint(),
                ))
                .child(ui::segmented().children(segments)),
        );

        if selected == SelectionCriterion::SquaredError {
            section = section.children(self.slider(SettingField::Alpha));
        }

        // The resolution is always linked to the aspect of the work: the
        // column only shows the link, there is nothing to toggle.
        section.child(self.linked_pair(
            SettingField::ResolutionWidth,
            SettingField::ResolutionHeight,
            div().size(gpui::px(6.)).rounded_full().bg(rgb(ui::BORDER)),
        ))
    }

    fn on_field_changed(&mut self, field: SettingField, value: f64, cx: &mut Context<Self>) {
        self.settings.apply(field, value);
        let applied = field.value(&self.settings);
        if (applied - value).abs() > f64::EPSILON {
            if let Some((_, slider)) = self
                .fields
                .iter()
                .find(|(candidate, _)| *candidate == field)
            {
                slider.update(cx, |slider, cx| slider.set_value(applied, cx));
            }
        }

        if matches!(field, SettingField::Width | SettingField::Height) {
            let other = if field == SettingField::Width {
                SettingField::Height
            } else {
                SettingField::Width
            };
            let value = other.value(&self.settings);
            if let Some((_, slider)) = self
                .fields
                .iter()
                .find(|(candidate, _)| *candidate == other)
            {
                slider.update(cx, |slider, cx| slider.set_value(value, cx));
            }
        }

        if field == SettingField::Nails {
            let (min, max) = SettingField::MinDistance.range(&self.settings);
            let value = self.settings.min_nail_distance as f64;
            if let Some((_, slider)) = self
                .fields
                .iter()
                .find(|(candidate, _)| *candidate == SettingField::MinDistance)
            {
                slider.update(cx, |slider, cx| {
                    slider.set_range(min, max, cx);
                    slider.set_value(value, cx);
                });
            }
        }

        // Any of the sizes may have changed the aspect or the resolution.
        if matches!(
            field,
            SettingField::Width
                | SettingField::Height
                | SettingField::ResolutionWidth
                | SettingField::ResolutionHeight
        ) {
            self.sync_resolution_sliders(cx);
        }

        cx.emit(SettingsPanelEvent::Changed(self.settings));
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_5()
            .children(
                self.fields
                    .iter()
                    .filter(|(field, _)| {
                        !field.is_advanced()
                            && !matches!(field, SettingField::Width | SettingField::Height)
                    })
                    .map(|(_, slider)| slider.clone()),
            )
            .child(self.size_fields(cx))
            .child(self.advanced(cx))
    }
}
