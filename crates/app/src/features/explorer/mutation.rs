//! Local/host-UNC folder edits. Remote-machine paths never enter this module.
use super::*;
use crate::shared::language;
use std::io;

pub(super) struct FolderEditor {
    parent: PathBuf,
    source: Option<PathBuf>,
    name: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

impl ExplorerView {
    pub(super) fn edit_folder(
        &mut self,
        target: PathBuf,
        rename: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pick
            || self.remote.is_some()
            || self.editor.is_some()
            || target.as_os_str().is_empty()
        {
            return;
        }
        let (parent, value) = if rename {
            let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
                return;
            };
            (parent.to_path_buf(), name.to_string_lossy().into_owned())
        } else {
            (target.clone(), String::new())
        };
        // A pending navigation must not replace the listing beneath the editor.
        self.listing = Task::ready(());
        let name = cx.new(|cx| InputState::new(window, cx));
        name.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.editor = Some(FolderEditor {
            parent,
            source: rename.then_some(target),
            name,
            error: None,
            busy: false,
        });
        cx.notify();
    }

    pub(super) fn cancel_folder_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|edit| edit.busy) {
            return;
        }
        self.editor = None;
        self.filter.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn submit_folder_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() {
            return;
        }
        let Some(edit) = self.editor.as_mut().filter(|edit| !edit.busy) else {
            return;
        };
        let name = edit.name.read(cx).value().to_string();
        if !valid_name(&name) {
            edit.error = Some(language::text(cx, "explorer.invalid_folder_name").to_string());
            cx.notify();
            return;
        }
        edit.busy = true;
        edit.error = None;
        let parent = edit.parent.clone();
        let source = edit.source.clone();
        let pinned = self.pinned.clone();
        self.mutation = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let dest = parent.join(&name);
                    let mut pins = Vec::new();
                    if let Some(source) = &source {
                        // Resolve saved aliases before the old subtree disappears.
                        let root = crate::features::workspaces::root_key(source.clone());
                        let before: Vec<_> = pinned
                            .iter()
                            .map(|p| {
                                let key = crate::features::workspaces::root_key(p.clone());
                                let suffix = key.strip_prefix(&root).ok().map(Path::to_path_buf);
                                (p, suffix)
                            })
                            .collect();
                        move_exclusive(source, &dest)?;
                        for (pin, suffix) in before {
                            let pin = match suffix {
                                Some(suffix) => {
                                    crate::features::workspaces::root_key(dest.join(suffix))
                                }
                                None => pin.clone(),
                            };
                            if crate::features::workspaces::find_root(pins.iter(), &pin).is_none() {
                                pins.push(pin);
                            }
                        }
                    } else {
                        std::fs::create_dir(&dest)?;
                        pins = pinned;
                    }
                    Ok::<_, io::Error>((dest, source, pins))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((dest, source, pins)) => {
                        this.editor = None;
                        if this.pinned != pins {
                            this.pinned = pins;
                            cx.emit(ExplorerEvent::PinnedFoldersChanged(this.pinned.clone()));
                        }
                        let select = if dest.parent() == Some(this.dir.as_path()) {
                            dest.file_name().map(|n| n.to_string_lossy().into_owned())
                        } else {
                            // Context create refreshes the displayed parent without entering its child.
                            this.selected_entry().map(|e| e.name.clone())
                        };
                        let dir = match source {
                            Some(source) => this
                                .dir
                                .strip_prefix(&source)
                                .map(|suffix| dest.join(suffix))
                                .unwrap_or_else(|_| this.dir.clone()),
                            None => this.dir.clone(),
                        };
                        this.keep_filter = false;
                        this.filter.update(cx, |state, cx| state.focus(window, cx));
                        this.load(dir, select, window, cx);
                    }
                    Err(error) => {
                        if let Some(edit) = &mut this.editor {
                            edit.busy = false;
                            edit.error = Some(if error.kind() == io::ErrorKind::AlreadyExists {
                                language::text(cx, "explorer.folder_exists").to_string()
                            } else {
                                language::text(cx, "explorer.folder_edit_failed")
                                    .replace("{}", &error.to_string())
                            });
                            edit.name.update(cx, |state, cx| state.focus(window, cx));
                        }
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    pub(super) fn render_folder_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.editor.as_ref()?;
        let key = if edit.source.is_some() {
            "explorer.rename_folder"
        } else {
            "explorer.new_folder"
        };
        Some(
            div()
                .id("explorer-folder-editor")
                .debug_selector(|| "explorer-folder-scrim".into())
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .occlude()
                .bg(ui::backdrop())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    v_flex()
                        .w(rems(416. / 16.))
                        .max_w_full()
                        .min_w_0()
                        .gap_3()
                        .p_4()
                        .rounded_xl()
                        .bg(ui::surface())
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(language::text(cx, key)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(ui::muted())
                                .truncate()
                                .child(self.display_path(&edit.parent).display().to_string()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .child(language::text(cx, "explorer.folder_name")),
                        )
                        .child(
                            div()
                                .id("explorer-folder-name")
                                .debug_selector(|| "explorer-folder-name".into())
                                .child(Input::new(&edit.name).disabled(edit.busy)),
                        )
                        .when_some(edit.error.clone(), |d, error| {
                            d.child(
                                div()
                                    .debug_selector(|| "explorer-folder-error".into())
                                    .text_xs()
                                    .text_color(ui::danger())
                                    .child(error),
                            )
                        })
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    ActionButton::new("explorer-folder-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label(language::text(cx, "explorer.cancel_edit"))
                                        .disabled(edit.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_folder_edit(window, cx)
                                        })),
                                )
                                .child(
                                    ActionButton::new("explorer-folder-save")
                                        .primary()
                                        .xsmall()
                                        .label(language::text(cx, "explorer.save_edit"))
                                        .disabled(edit.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_folder_edit(window, cx)
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// One literal component, on every host. Windows additionally forbids device
/// names and normalization aliases (trailing dots/spaces and alternate streams).
fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.chars().any(|c| c == '/' || c == '\\' || c == '\0')
    {
        return false;
    }
    if cfg!(windows) {
        if name.ends_with(['.', ' ']) || name.chars().any(|c| c < ' ' || ":*?\"<>|".contains(c)) {
            return false;
        }
        let stem = name
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_uppercase();
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(*prefix).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }) {
            return false;
        }
    }
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn move_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let path = |p: &Path| {
        CString::new(p.as_os_str().as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    };
    let (from, to) = (path(from)?, path(to)?);
    // SAFETY: both arguments point to live NUL-terminated path strings.
    let status = unsafe { rename_exclusive(from.as_ptr(), to.as_ptr()) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
unsafe fn rename_exclusive(from: *const std::ffi::c_char, to: *const std::ffi::c_char) -> i32 {
    unsafe extern "C" {
        fn renameat2(
            olddirfd: i32,
            oldpath: *const std::ffi::c_char,
            newdirfd: i32,
            newpath: *const std::ffi::c_char,
            flags: u32,
        ) -> i32;
    }
    const AT_FDCWD: i32 = -100;
    const RENAME_NOREPLACE: u32 = 1;
    // SAFETY: the caller guarantees valid C strings; both paths resolve from the cwd.
    unsafe { renameat2(AT_FDCWD, from, AT_FDCWD, to, RENAME_NOREPLACE) }
}

#[cfg(target_os = "macos")]
unsafe fn rename_exclusive(from: *const std::ffi::c_char, to: *const std::ffi::c_char) -> i32 {
    unsafe extern "C" {
        fn renamex_np(
            from: *const std::ffi::c_char,
            to: *const std::ffi::c_char,
            flags: u32,
        ) -> i32;
    }
    const RENAME_EXCL: u32 = 4;
    // SAFETY: the caller guarantees valid C strings.
    unsafe { renamex_np(from, to, RENAME_EXCL) }
}

#[cfg(windows)]
fn move_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    fn path(path: &Path) -> io::Result<Vec<u16>> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        wide.push(0);
        Ok(wide)
    }
    let (from, to) = (path(from)?, path(to)?);
    // SAFETY: both buffers are live and NUL-terminated. Zero flags forbid replacement.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn move_exclusive(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
