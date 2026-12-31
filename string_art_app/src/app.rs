//! Application state, and the window around the screens.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use rune::{Cx, El, Pixels, Tx, WakeKey, col, el, row};
use rune_kit::{Kit, NumberFieldState, SheetState, Toast, ToastRegion, glyphs};
use string_art_session::config::Config;
use string_art_session::import::ImportedImage;
use string_art_session::settings::{MAX_THREADS, SettingField};
use string_art_session::units::{self, UnitSystem};
use string_art_session::{Pool, Workspace, guard, i18n};

use crate::ellipse::MaskKey;
use crate::import::{self, DragHover, Import};
use crate::theme::{self, Sidebar};
use crate::{computation, prefs, settings, sidebar, t};

/// Interval between two looks at the work of the other threads.
const TICK: Duration = Duration::from_millis(40);
/// Interval between two looks when nothing is running.
const IDLE_TICK: Duration = Duration::from_secs(1);
const WAKE: WakeKey = WakeKey::new(1);
/// Seconds a toast stays.
const TOAST_SECONDS: f64 = 5.;

pub struct State {
    kit: Kit,
    pub config: Config,
    pub pool: Pool,
    pub images: Vec<ImageView>,
    pub active: Option<usize>,
    /// The image picker of narrow windows.
    pub picker: SheetState,
    /// Whether the language/units preferences popover is open.
    pub prefs_open: bool,
    /// The popover of the form that picks a color.
    pub color: settings::Picker,
    pub import: Import,
    /// Whether a file dialog is open. Avoids stacking several.
    pub dialog_open: bool,
    pub drag: Option<DragHover>,
    pub last_drag: Option<DragHover>,
    toasts: Vec<ToastEntry>,
    next_toast: u64,
    fatal_reported: bool,
}

/// One imported image and what the window remembers about it.
pub struct ImageView {
    pub workspace: Workspace,
    pub picture: Pixels,
    /// What is being typed in each field, in the order of
    /// [`SettingField::ALL`]. The value itself is in the workspace.
    pub fields: [NumberFieldState; SettingField::ALL.len()],
    pub advanced_open: bool,
    /// Which threads of the palette show the factors of their rings.
    pub factors_open: [bool; MAX_THREADS],
    /// The preview of each computation.
    pub previews: Vec<Pixels>,
    /// Cache key and revision for `ellipse::mask`, avoiding re-tessellation
    /// during scroll and unrelated form edits.
    mask_key: Cell<Option<MaskKey>>,
    mask_rev: Rc<Cell<u64>>,
}

struct ToastEntry {
    id: u64,
    title: String,
    description: String,
    /// When it closes on its own.
    due: Option<f64>,
}

pub fn init() -> State {
    let config = string_art_session::init();
    rune::labels::set_locale(&i18n::locale());
    State {
        kit: theme::kit(),
        config,
        pool: Pool::new(),
        images: Vec::new(),
        active: None,
        picker: SheetState::new(),
        prefs_open: false,
        color: settings::Picker::new(),
        import: Import::Idle,
        dialog_open: false,
        drag: None,
        last_drag: None,
        toasts: Vec::new(),
        next_toast: 0,
        fatal_reported: false,
    }
}

/// Runs at the start of every frame, after every handler and when its own
/// timer ends. Returns whether anything visible changed.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = import::poll(s, now);

    for (index, image) in s.images.iter_mut().enumerate() {
        changed |= image.tick(s.active == Some(index));
    }

    let toasts = s.toasts.len();
    s.toasts
        .retain(|toast| toast.due.is_none_or(|due| now < due));
    changed |= s.toasts.len() != toasts;

    // A panic outside the work the session guards: some thread may be gone.
    if !s.fatal_reported && guard::fatal() {
        s.fatal_reported = true;
        s.toast(
            t!("app.fatal_error.title"),
            t!("app.fatal_error.description"),
            None,
        );
        changed = true;
    }

    let busy = s.import.is_busy() || s.images.iter().any(|image| image.workspace.needs_tick());
    tx.wake_after_key(WAKE, if busy { TICK } else { IDLE_TICK });
    changed
}

impl State {
    pub fn add_image(&mut self, image: ImportedImage) {
        self.active = Some(self.images.len());
        self.images.push(ImageView::new(image, self.pool.clone()));
    }

    pub fn select_image(&mut self, index: usize) {
        if let Some(current) = self.active.and_then(|i| self.images.get_mut(i)) {
            current.commit_fields();
        }
        if index < self.images.len() {
            self.active = Some(index);
        }
    }

    pub fn set_language(&mut self, tag: &str) {
        i18n::set_locale(tag);
        rune::labels::set_locale(tag);
        self.config.language = Some(tag.to_owned());
        let _ = self.config.save();
        for image in &mut self.images {
            image.commit_fields();
            image.refresh_fields();
        }
    }

    pub fn set_units(&mut self, system: UnitSystem) {
        units::set_current(system);
        self.config.units = Some(system);
        let _ = self.config.save();
        for image in &mut self.images {
            image.commit_fields();
            image.workspace.set_units(system);
            image.refresh_fields();
        }
    }

    pub fn import_failed(&mut self, message: String, now: f64) {
        self.toast(t!("import.error.title"), message, Some(now + TOAST_SECONDS));
    }

    fn toast(&mut self, title: String, description: String, due: Option<f64>) {
        self.next_toast += 1;
        self.toasts.push(ToastEntry {
            id: self.next_toast,
            title,
            description,
            due,
        });
    }
}

impl ImageView {
    fn new(image: ImportedImage, pool: Pool) -> Self {
        let (width, height) = image.preview.dimensions();
        let picture = Pixels::from_rgba(width, height, image.preview.as_raw().clone());
        Self {
            workspace: Workspace::new(image, pool),
            picture,
            fields: std::array::from_fn(|_| NumberFieldState::empty()),
            advanced_open: false,
            factors_open: [false; MAX_THREADS],
            previews: Vec::new(),
            mask_key: Cell::new(None),
            mask_rev: Rc::new(Cell::new(0)),
        }
    }

    pub fn mask_rev(&self, key: MaskKey) -> Rc<Cell<u64>> {
        if self.mask_key.get() != Some(key) {
            self.mask_key.set(Some(key));
            self.mask_rev.set(self.mask_rev.get().wrapping_add(1));
        }
        Rc::clone(&self.mask_rev)
    }

    /// Flushes any in-progress numeric edit into the workspace before leaving
    /// the settings form or starting a computation.
    pub fn commit_fields(&mut self) {
        let separator = i18n::decimal_separator_for(&i18n::locale());
        for (slot, setting) in SettingField::ALL.into_iter().enumerate() {
            if !self.fields[slot].is_focused() {
                continue;
            }
            let raw = self.fields[slot].text().trim().replace(separator, ".");
            if let Ok(value) = raw.parse::<f64>()
                && value.is_finite()
            {
                self.workspace.set_field(setting, value);
            }
            let current = setting.value(self.workspace.settings());
            self.fields[slot].set_value(Some(current));
        }
    }

    /// Resets cached text buffers so every field re-formats with the current
    /// locale and unit system.
    pub fn refresh_fields(&mut self) {
        for (slot, setting) in SettingField::ALL.into_iter().enumerate() {
            let current = setting.value(self.workspace.settings());
            self.fields[slot].set_value(Some(current));
        }
    }

    pub fn tick(&mut self, shown: bool) -> bool {
        let changed = self.workspace.tick(shown);
        if let Some(index) = self.workspace.active()
            && let Some(image) = self.workspace.take_preview(index)
        {
            if self.previews.len() <= index {
                self.previews.resize_with(index + 1, Pixels::new);
            }
            self.previews[index].set(image.width, image.height, image.pixels);
        }
        changed
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = &s.kit;
    let width = cx.window_width();
    let sidebar = Sidebar::for_width(width);
    let mut overlays = Vec::new();

    let mut content = row().key("content").w_full().grow(1.).min_h(0.);
    let mut switcher = None;
    match s
        .active
        .and_then(|index| Some((index, s.images.get(index)?)))
    {
        None => content = content.child(import::screen(s, k)),
        Some((index, image)) => {
            if sidebar == Sidebar::Hidden {
                switcher = Some(sidebar::switcher(image, k));
                sidebar::picker(s, k, cx, &mut overlays);
            } else {
                content = content.child(sidebar::sidebar(s, sidebar == Sidebar::Rail, k));
            }
            content = content.child(workspace(
                index,
                image,
                &s.color,
                theme::split_settings(width),
                k,
                &mut overlays,
            ));
        }
    }

    let prefs_button = prefs::button(s, k, &mut overlays);
    // System bars and the soft keyboard of phones. Zero elsewhere.
    let [top, right, bottom, left] = cx.safe_area();
    let window = col()
        .key("window")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom.max(cx.keyboard_inset()))
        .pl(left)
        .fill(k.c.page)
        .child(title_bar(switcher, prefs_button, k, cx))
        .child(content);

    if let Some(hover) = s.drag.as_ref().or(s.last_drag.as_ref()) {
        overlays.push(import::drag_overlay(hover, s.drag.is_some(), k));
    }
    if !s.toasts.is_empty() {
        let region = s.toasts.iter().fold(ToastRegion::new(), |region, toast| {
            region.toast(toast_card(toast, k))
        });
        overlays.push(region.build(k));
    }
    import::accept_drops(rune_kit::root(window, overlays))
}

/// The title bar moves the window, and leaves room for its controls.
fn title_bar(switcher: Option<El>, prefs: El, k: &Kit, cx: &Cx<State>) -> El {
    let insets = cx.chrome_insets();
    row()
        .key("title-bar")
        .w_full()
        .h(theme::TITLE_BAR_HEIGHT)
        .items_center()
        .gap(8.)
        .fill(k.c.layer_01)
        .border_sides([0., 0., 1., 0.], k.c.border_muted)
        .window_drag()
        .child(el().w(insets.leading.max(16.) - 8.))
        .child(theme::title(t!("app.title"), k))
        .child(el().grow(1.))
        .children(switcher)
        .child(prefs)
        .child(el().w((insets.trailing + 8.).max(16.) - 8.))
}

fn toast_card(toast: &ToastEntry, k: &Kit) -> El {
    let id = toast.id;
    Toast::new(format!("toast-{id}"), toast.title.clone())
        .description(toast.description.clone())
        .icon(k, &glyphs::WARNING)
        .role("alert")
        .on_close(move |s: &mut State| s.toasts.retain(|toast| toast.id != id))
        .build(k)
}

/// The tabs of one image and the screen they select.
fn workspace(
    index: usize,
    image: &ImageView,
    color: &settings::Picker,
    split: bool,
    k: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let mut main = col()
        .key(format!("workspace-{index}"))
        .grow(1.)
        .min_w(0.)
        .h_full()
        .min_h(0.);
    if !image.workspace.computations().is_empty() {
        main = main.child(computation::tabs(index, image, k));
    }
    main.child(match image.workspace.active() {
        None => settings::screen(index, image, color, split, k, overlays),
        Some(computation) => computation::screen(index, computation, image, k),
    })
}
