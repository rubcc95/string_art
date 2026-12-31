//! Importing an image: the file dialog, the files dropped on the window and
//! the screen shown while there is no image.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use rune::{Curve, Easing, El, FileDialogOptions, FileHandle, Tx, col, el};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use string_art_session::Pool;
use string_art_session::import::{
    Decoding, ImportError, SUPPORTED_EXTENSIONS, extension_support, select_drop_path,
    unsupported_file_message,
};

use crate::app::State;
use crate::{t, theme};

/// The import in progress. There is one at a time.
pub enum Import {
    Idle,
    Reading {
        name: String,
        bytes: Receiver<std::io::Result<Vec<u8>>>,
    },
    Decoding(Decoding),
}

impl Import {
    pub fn is_busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn start(file: FileHandle, pool: &Pool) -> Self {
        let name = file.name().to_owned();
        let (sender, bytes) = channel();
        read(file, sender, pool);
        Self::Reading { name, bytes }
    }
}

#[cfg(not(target_family = "wasm"))]
fn read(file: FileHandle, sender: Sender<std::io::Result<Vec<u8>>>, pool: &Pool) {
    pool.spawn(move || {
        let _ = sender.send(file.read_bytes());
    });
}

/// The browser only lets the main thread read the file it gave us.
#[cfg(target_family = "wasm")]
fn read(file: FileHandle, sender: Sender<std::io::Result<Vec<u8>>>, _: &Pool) {
    wasm_bindgen_futures::spawn_local(async move {
        let _ = sender.send(file.read().await);
    });
}

/// Moves the import on. Returns whether anything visible changed.
pub fn poll(s: &mut State, now: f64) -> bool {
    match &s.import {
        Import::Idle => return false,
        Import::Reading { name, bytes } => match bytes.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(Ok(bytes)) => {
                s.import = Import::Decoding(Decoding::start(&s.pool, name.clone(), bytes));
                return false;
            }
            Ok(Err(error)) => {
                s.import = Import::Idle;
                s.import_failed(ImportError::Read(error.to_string()).localized(), now);
            }
            Err(TryRecvError::Disconnected) => {
                s.import = Import::Idle;
                s.import_failed(t!("import.error.unreadable"), now);
            }
        },
        Import::Decoding(decoding) => {
            let Some(result) = decoding.poll() else {
                return false;
            };
            s.import = Import::Idle;
            match result {
                Ok(image) => s.add_image(image),
                Err(error) => s.import_failed(error.localized(), now),
            }
        }
    }
    true
}

pub fn can_pick(s: &State) -> bool {
    !s.import.is_busy() && !s.dialog_open
}

/// Opens the file dialog.
pub fn pick(s: &mut State, tx: &mut Tx) {
    if !can_pick(s) {
        return;
    }
    s.dialog_open = true;
    let options = FileDialogOptions {
        title: t!("import.pick_title"),
        ..FileDialogOptions::new().filter(t!("import.formats_filter"), SUPPORTED_EXTENSIONS)
    };
    tx.pick_file(options, |s: &mut State, answer, tx| {
        s.dialog_open = false;
        match answer {
            Ok(Some(file)) => import(s, &[file], tx),
            Ok(None) => {}
            Err(error) => s.import_failed(error.to_string(), tx.clock()),
        }
    });
}

/// Imports the first of `files` that can be an image.
fn import(s: &mut State, files: &[FileHandle], tx: &mut Tx) {
    if s.import.is_busy() {
        return;
    }
    let names: Vec<PathBuf> = files.iter().map(|file| file.name().into()).collect();
    let chosen = select_drop_path(&names)
        .and_then(|chosen| names.iter().position(|name| name == chosen))
        .filter(|&index| extension_support(&names[index]) != Some(false));
    match chosen {
        Some(index) => s.import = Import::start(files[index].clone(), &s.pool),
        None => s.import_failed(unsupported_file_message(&display_name(&names)), tx.clock()),
    }
}

fn display_name(files: &[PathBuf]) -> String {
    files.first().and_then(|file| file.file_name()).map_or_else(
        || t!("import.dropped_name"),
        |name| name.to_string_lossy().into_owned(),
    )
}

// ---- Dropped files ----

/// What the window says about the files being dragged over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragHover {
    /// It can be imported. Browsers hide the name until the drop.
    Accepted {
        name: Option<String>,
    },
    Rejected {
        name: String,
    },
    /// An import is running and drops are ignored for now.
    Busy,
}

impl DragHover {
    fn of(files: Option<&[PathBuf]>, busy: bool) -> Self {
        match files {
            _ if busy => Self::Busy,
            None => Self::Accepted { name: None },
            Some(files) => match select_drop_path(files) {
                Some(file) => Self::Accepted {
                    name: Some(display_name(std::slice::from_ref(file))),
                },
                None => Self::Rejected {
                    name: display_name(files),
                },
            },
        }
    }
}

/// Makes `root`, the whole window, take dropped files.
pub fn accept_drops(root: El) -> El {
    root.on_drop_hover(|s: &mut State, over, tx| {
        s.drag = over.then(|| DragHover::of(tx.drag_paths(), s.import.is_busy()));
        if let Some(hover) = &s.drag {
            s.last_drag = Some(hover.clone());
        }
    })
    .on_drop_file_handles(|s: &mut State, files, tx| {
        s.drag = None;
        import(s, files, tx);
    })
}

/// Covers the window while files are dragged over it.
pub fn drag_overlay(hover: &DragHover, visible: bool, k: &Kit) -> El {
    let (colors, title, hint) = match hover {
        DragHover::Accepted { name } => (
            &k.c.info,
            match name {
                Some(name) => t!("import.overlay.accepted_named", name = name),
                None => t!("import.overlay.accepted"),
            },
            t!("import.overlay.release"),
        ),
        DragHover::Rejected { name } => (
            &k.c.danger,
            t!("import.overlay.rejected", name = name),
            t!("import.overlay.rejected_hint"),
        ),
        DragHover::Busy => (
            &k.c.warning,
            t!("import.overlay.busy"),
            t!("import.overlay.busy_hint"),
        ),
    };
    col()
        .key("drag-overlay")
        .inert()
        .pin(Some(0.), Some(0.), Some(0.), Some(0.))
        .opacity(if visible { 1. } else { 0. })
        .opacity_motion(Curve::tween(0.18, Easing::EASE_OUT))
        .center()
        .padding(32.)
        // Over the drop zone of the import screen, under the title bar.
        .child(el().h(theme::TITLE_BAR_HEIGHT))
        .fill(k.c.page.alpha(0.9))
        .child(
            drop_zone(k)
                .fill(colors.bg)
                .border(1., colors.border)
                .child(theme::title(title, k).wrap().align(rune::Align::Center))
                .child(theme::hint(hint, k).align(rune::Align::Center)),
        )
}

fn drop_zone(k: &Kit) -> El {
    col()
        .w_full()
        .max_w(760.)
        .h(420.)
        .shrink()
        .center()
        .gap(16.)
        .padding(32.)
        .radius(k.radius.xl)
}

/// The screen shown while there is no image.
pub fn screen(s: &State, k: &Kit) -> El {
    let label = if s.import.is_busy() {
        t!("import.busy")
    } else {
        t!("import.choose")
    };
    col()
        .key("import")
        .grow(1.)
        .h_full()
        .center()
        .padding(32.)
        .child(
            drop_zone(k)
                .fill(k.c.layer_01)
                .border(1., k.c.border_base)
                .child(theme::title(t!("import.drop_here"), k))
                .child(theme::hint(t!("common.or"), k))
                .child(
                    Button::new(label)
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::ExtraLarge)
                        .disabled(!can_pick(s))
                        .press_on_return(true)
                        .on_press(pick)
                        .build(k)
                        .key("import-image"),
                )
                .child(el().h(4.))
                .child(theme::hint(t!("import.formats"), k).align(rune::Align::Center)),
        )
}
