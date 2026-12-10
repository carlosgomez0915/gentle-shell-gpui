//! Folder explorer in the style of oil.nvim: one directory at a time, driven
//! from the keyboard, to pick where Gentle Shell opens. ↵ enters a folder,
//! `-` (or ←, or ⌫ with nothing typed) goes to the parent, `~` goes home and
//! typing filters; an absolute path typed or pasted instead goes there on ↵.
//! With agents running in a WSL distro it browses the distro's tree, read as
//! Linux paths (`/home/me`), the way an editor attached to WSL does; a header
//! button crosses to Windows folders and back.
//! ⌘↵ / Ctrl+↵ opens an agent tab in the selected folder (or the one shown),
//! ⌥↵ / Alt+↵ a terminal; both show the workspace rooted there, creating it,
//! like `gsd <folder>`. Recent workspaces live beside the directory, or in a
//! Shortcuts disclosure when space is tight. Tab moves between the directory
//! and shortcuts without changing the directory selection; Esc returns from
//! shortcuts before clearing the filter or closing. Alt+S switches WSL/Local.
//! On a machine running `gentle-shell-server` ([`ExplorerView::remote`]) it
//! browses that machine's folders through its connection instead, and
//! opening a folder starts a session there. Opened for a tab working on
//! that machine, it starts in the tab's folder there and also offers to
//! show another folder in the tab's Files and Git
//! ([`ExplorerEvent::ShowInTab`]).
//! Opened to pick a folder ([`ExplorerView::picking`]), on this computer or
//! another machine, its main action chooses the folder instead
//! ([`ExplorerEvent::Pick`]) and nothing opens.

use crate::shared::button::ActionButton;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gentle_core::backend::Backend;
use gentle_core::explorer::{
    Entry, distro_crumbs, local_crumbs, typed_parent, typed_path, typed_remote_path, visible,
};

use crate::shared::ui;

mod menu;
mod mutation;
#[cfg(test)]
mod tests;

/// Directories with more entries than this list only the first ones.
const MAX_ENTRIES: usize = 5_000;

pub enum ExplorerEvent {
    /// Open an agent tab in this folder's workspace.
    OpenAgent(PathBuf),
    /// Open a terminal tab in this folder's workspace.
    OpenTerminal(PathBuf),
    OpenFile(PathBuf),
    /// Show this folder of the remote machine in the tab's Files and Git.
    ShowInTab(PathBuf),
    /// Update app-owned shortcuts without closing the picker.
    PinnedFoldersChanged(Vec<PathBuf>),
    /// The folder chosen, when it was opened to pick one.
    Pick(PathBuf),
    Close,
}

impl EventEmitter<ExplorerEvent> for ExplorerView {}

/// The machine a remote explorer browses.
struct RemoteMachine {
    fingerprint: String,
    name: String,
    /// Opened for a tab working there: it offers to show a folder in it.
    for_tab: bool,
}

pub struct ExplorerView {
    /// Folders last opened or closed as workspaces, most recent first.
    recent: Vec<PathBuf>,
    pinned: Vec<PathBuf>,
    pinned_scroll: UniformListScrollHandle,
    menu: Option<menu::FolderMenu>,
    editor: Option<mutation::FolderEditor>,
    mutation: Task<()>,
    menu_anchor: Rc<Cell<Point<Pixels>>>,
    /// Shortcuts have their own cursor; they never offset directory indices.
    recent_selected: usize,
    shortcuts_focused: bool,
    recent_scroll: UniformListScrollHandle,
    /// Allocated panel width, independent of the rail/disclosure presentation.
    panel_width: Rc<Cell<f32>>,
    /// The row scale used by the virtual lists' current pixel offsets.
    list_rem_size: Pixels,
    /// Where agents run: in a WSL distro the explorer starts in its tree,
    /// and a Linux path typed on Windows is in it.
    backend: Backend,
    /// Set when it browses another machine's folders.
    remote: Option<RemoteMachine>,
    /// Opened to pick a folder: its main action chooses one.
    pick: bool,
    /// The folder the filter names as an absolute path, which ↵ goes to.
    typed: Option<PathBuf>,
    /// The folder last asked for, as asked (`~` stays `~`): a typed path
    /// completes from it while it is the typed path's folder.
    asked: Option<PathBuf>,
    /// The listing on its way completes a typed path: it keeps the filter.
    keep_filter: bool,
    dir: PathBuf,
    entries: Vec<Entry>,
    /// Folders holding a `.git`, marked as repositories.
    repos: HashSet<String>,
    /// `entries` matching the filter, as shown.
    shown: Vec<Entry>,
    selected: usize,
    filter: Entity<InputState>,
    /// Why `dir` couldn't be listed.
    error: Option<String>,
    scroll: UniformListScrollHandle,
    /// The folder being read off the UI thread; a newer navigation replaces
    /// it, which drops the older read.
    listing: Task<()>,
    _subscription: Subscription,
}

impl ExplorerView {
    /// Opens on `dir`, with `recent` folders (most recent first) beside
    /// it; `dir` itself is left out of them, as Open here opens it. `backend`
    /// is where agents run.
    pub fn new(
        dir: PathBuf,
        mut recent: Vec<PathBuf>,
        backend: Backend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = crate::features::workspaces::root_key(dir.clone());
        recent.retain(|folder| *folder != shown);
        // Agents in a WSL distro: browse its tree, unless the folder it opens
        // on is already there. The distro's home is found off the UI thread,
        // before the first listing is shown.
        let to_distro = cfg!(windows)
            && matches!(backend, Backend::Wsl { .. })
            && backend.distro_path(&dir.to_string_lossy()).is_none();
        let mut this = Self::empty(recent, backend, None, window, cx);
        if to_distro {
            this.go_distro(window, cx);
        } else {
            this.load(dir, None, window, cx);
        }
        this
    }

    /// Browses the folders of the machine whose key is `fingerprint`, called
    /// `name`, from its home; opening one starts a session there. With
    /// `tab`, the folder there a tab shows, from that folder instead, also
    /// offering to show the folder shown in that tab.
    pub fn remote(
        fingerprint: String,
        name: String,
        tab: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let remote = RemoteMachine {
            fingerprint,
            name,
            for_tab: tab.is_some(),
        };
        let mut this = Self::empty(Vec::new(), Backend::default(), Some(remote), window, cx);
        this.list_remote(tab.unwrap_or_else(|| "~".into()), None, window, cx);
        this
    }

    /// Its main action (and ⌘↵) chooses the folder instead of opening
    /// anything there.
    pub fn picking(mut self) -> Self {
        self.pick = true;
        self
    }

    /// Nothing read yet, the filter focused.
    fn empty(
        recent: Vec<PathBuf>,
        backend: Backend,
        remote: Option<RemoteMachine>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::shared::language::text(
                cx,
                "explorer.filter_placeholder",
            ))
        });
        filter.update(cx, |state, cx| state.focus(window, cx));
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.refilter(None, window, cx);
                }
            },
        );
        Self {
            recent,
            pinned: Vec::new(),
            pinned_scroll: UniformListScrollHandle::new(),
            menu: None,
            editor: None,
            mutation: Task::ready(()),
            menu_anchor: Rc::default(),
            recent_selected: 0,
            shortcuts_focused: false,
            recent_scroll: UniformListScrollHandle::new(),
            panel_width: Rc::default(),
            list_rem_size: window.rem_size(),
            backend,
            remote,
            pick: false,
            typed: None,
            asked: None,
            keep_filter: false,
            dir: PathBuf::new(),
            entries: Vec::new(),
            repos: HashSet::new(),
            shown: Vec::new(),
            selected: 0,
            filter,
            error: None,
            scroll: UniformListScrollHandle::new(),
            listing: Task::ready(()),
            _subscription: subscription,
        }
    }

    /// Restore app-owned shortcuts without changing the starting directory.
    pub fn with_pinned_folders(mut self, pinned: Vec<PathBuf>) -> Self {
        self.pinned = pinned;
        self
    }

    fn shortcut_count(&self) -> usize {
        self.pinned.len() + self.recent.len()
    }

    fn is_pinned(&self, folder: &Path) -> bool {
        crate::features::workspaces::find_root(
            self.pinned.iter(),
            &crate::features::workspaces::root_key(folder.to_path_buf()),
        )
        .is_some()
    }

    fn toggle_pin(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if self.remote.is_some() || folder.as_os_str().is_empty() {
            return;
        }
        let folder = crate::features::workspaces::root_key(folder);
        if let Some(index) = crate::features::workspaces::find_root(self.pinned.iter(), &folder) {
            self.pinned.remove(index);
        } else {
            self.pinned.push(folder);
        }
        self.recent_selected = self
            .recent_selected
            .min(self.shortcut_count().saturating_sub(1));
        if self.shortcut_count() == 0 {
            self.shortcuts_focused = false;
        }
        cx.emit(ExplorerEvent::PinnedFoldersChanged(self.pinned.clone()));
        cx.notify();
    }

    fn scroll_shortcut(&self) {
        if self.recent_selected < self.pinned.len() {
            self.pinned_scroll
                .scroll_to_item(self.recent_selected, ScrollStrategy::Nearest);
        } else {
            self.recent_scroll.scroll_to_item(
                self.recent_selected.saturating_sub(self.pinned.len()),
                ScrollStrategy::Nearest,
            );
        }
    }

    /// Show `dir` once it is read, selecting the entry named `select` when it
    /// is there. The folder shown stays until then.
    fn load(
        &mut self,
        dir: PathBuf,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.asked = Some(dir.clone());
        if self.remote.is_some() {
            self.list_remote(remote_path(&dir), select, window, cx);
        } else {
            self.list(move || (dir, select), window, cx);
        }
    }

    /// Show the folder `find` names, off the UI thread (it may ask the
    /// backend or touch a slow share), with the entry it names selected.
    fn list(
        &mut self,
        find: impl FnOnce() -> (PathBuf, Option<String>) + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.listing = cx.spawn_in(window, async move |this, cx| {
            let (dir, select, read) = cx
                .background_executor()
                .spawn(async move {
                    let (dir, select) = find();
                    let read = read_dir(&dir);
                    (dir, select, read)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.show(dir, read, select, window, cx)
            });
        });
    }

    /// Show the remote machine's folder `path` once it answers, with the
    /// entry named `select` selected.
    fn list_remote(
        &mut self,
        path: String,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.asked = Some(PathBuf::from(&path));
        let Some(machine) = &self.remote else {
            return;
        };
        let asked = crate::features::remote::browse(&machine.fingerprint, &path, cx);
        self.listing = cx.spawn_in(window, async move |this, cx| {
            let browsed = match asked {
                Ok(answer) => answer
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("The connection to that machine closed.".into())),
                Err(why) => Err(why),
            };
            let _ = this.update_in(cx, |this, window, cx| match browsed {
                Ok((dir, found)) => {
                    let repos = found
                        .iter()
                        .filter(|e| e.repo)
                        .map(|e| e.name.clone())
                        .collect();
                    let entries = found
                        .into_iter()
                        .map(|e| Entry {
                            name: e.name,
                            is_dir: e.dir,
                        })
                        .collect();
                    this.show(PathBuf::from(dir), Ok((entries, repos)), select, window, cx)
                }
                Err(why) => this.show(
                    PathBuf::from(path),
                    Err(std::io::Error::other(why)),
                    select,
                    window,
                    cx,
                ),
            });
        });
    }

    /// Go to `path`, a typed one: a file shows in its folder, selected.
    fn go_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // The machine says whether it is a folder.
        if self.remote.is_some() {
            self.list_remote(remote_path(&path), None, window, cx);
            return;
        }
        self.list(
            move || match (path.is_file(), path.parent(), path.file_name()) {
                (true, Some(parent), Some(name)) => (
                    parent.to_path_buf(),
                    Some(name.to_string_lossy().into_owned()),
                ),
                _ => (path, None),
            },
            window,
            cx,
        );
    }

    /// Browse the WSL distro agents run in: its user's home, else its root.
    fn go_distro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.list(
            move || {
                let home = crate::features::backend::remote_home(&backend);
                let dir = backend.host_path(home.as_deref().unwrap_or("/"));
                (PathBuf::from(dir), None)
            },
            window,
            cx,
        );
    }

    fn show(
        &mut self,
        dir: PathBuf,
        read: std::io::Result<(Vec<Entry>, HashSet<String>)>,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (entries, repos, error) = match read {
            Ok((entries, repos)) => (entries, repos, None),
            Err(error) => (Vec::new(), HashSet::new(), Some(error.to_string())),
        };
        self.dir = dir;
        self.entries = entries;
        self.repos = repos;
        self.error = error;
        if !std::mem::take(&mut self.keep_filter) {
            self.filter
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.refilter(select, window, cx);
    }

    fn refilter(&mut self, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        self.typed = match &self.remote {
            Some(_) => typed_remote_path(&filter),
            None => typed_path(&filter, &self.backend, cfg!(windows)),
        }
        .map(PathBuf::from);
        // A typed path completes: its folder's entries that match its last
        // part, once that folder is listed (asked for here otherwise).
        let completing = self.typed.as_ref().and_then(|typed| {
            let typed = typed.to_string_lossy();
            typed_parent(&typed).map(|(parent, prefix)| (PathBuf::from(parent), prefix.to_string()))
        });
        self.shown = match (self.typed.is_some(), completing) {
            (false, _) => visible(&self.entries, &filter),
            (true, Some((parent, prefix))) if self.asked.as_ref() == Some(&parent) => {
                if self.error.is_some() {
                    Vec::new()
                } else {
                    visible(&self.entries, &prefix)
                }
            }
            (true, Some((parent, _))) => {
                self.keep_filter = true;
                self.load(parent, None, window, cx);
                Vec::new()
            }
            (true, None) => Vec::new(),
        };
        self.shortcuts_focused = false;
        self.recent_selected = 0;
        self.selected = select
            .and_then(|name| self.shown.iter().position(|e| e.name == name))
            .unwrap_or(0);
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// ⇥ on a typed path: its last part becomes the folder selected, and
    /// the path goes on into it.
    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry().filter(|e| e.is_dir).cloned() else {
            return;
        };
        let Some(typed) = self
            .typed
            .as_ref()
            .map(|t| t.to_string_lossy().into_owned())
        else {
            return;
        };
        let Some((parent, _)) = typed_parent(&typed) else {
            return;
        };
        let separator = if parent.ends_with('\\') { '\\' } else { '/' };
        let path = format!("{parent}{}{separator}", entry.name);
        self.filter
            .update(cx, |state, cx| state.set_value(path, window, cx));
        self.refilter(None, window, cx);
    }

    /// Directory indices are independent of shortcut visibility and focus.
    fn rows(&self) -> usize {
        self.shown.len()
    }

    fn selected_recent(&self) -> Option<&PathBuf> {
        self.pinned
            .iter()
            .chain(self.recent.iter())
            .nth(self.recent_selected)
            .filter(|_| self.shortcuts_focused)
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.shown.get(self.selected)
    }

    fn toggle_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcut_count() == 0 {
            return;
        }
        self.shortcuts_focused = !self.shortcuts_focused;
        if self.shortcuts_focused {
            self.scroll_shortcut();
        } else {
            self.filter.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    fn focus_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcut_count() > 0 {
            self.recent_selected = 0;
            if !self.shortcuts_focused {
                self.toggle_shortcuts(window, cx);
            } else {
                self.scroll_shortcut();
                cx.notify();
            }
        }
    }

    /// Use the same tree switch for its visible button and Alt+S.
    fn switch_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() || !matches!(self.backend, Backend::Wsl { .. }) {
            return;
        }
        if self.in_distro() {
            self.go_local_home(window, cx);
        } else {
            self.go_distro(window, cx);
        }
    }

    /// The folder an "open here" acts on: the selected recent folder or
    /// folder, else the one shown; none until the first folder is read, nor
    /// while a path is typed and no folder of it is selected (↵ goes there
    /// first).
    fn target(&self) -> Option<PathBuf> {
        if self.dir.as_os_str().is_empty() {
            return None;
        }
        if let Some(folder) = self.selected_recent() {
            return Some(folder.clone());
        }
        if self.typed.is_some() {
            return self
                .selected_entry()
                .filter(|entry| entry.is_dir)
                .map(|entry| self.dir.join(&entry.name));
        }
        Some(match self.selected_entry() {
            Some(entry) if entry.is_dir => self.dir.join(&entry.name),
            _ => self.dir.clone(),
        })
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.shortcuts_focused {
            let len = self.shortcut_count() as isize;
            if len > 0 {
                self.recent_selected =
                    (self.recent_selected as isize + delta).rem_euclid(len) as usize;
                self.scroll_shortcut();
                cx.notify();
            }
            return;
        }
        if self.rows() == 0 {
            return;
        }
        let len = self.rows() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Enter a directory row: browse a folder or open a local file.
    fn enter(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.shown.get(index).cloned() else {
            return;
        };
        let path = self.dir.join(&entry.name);
        if entry.is_dir {
            self.load(path, None, window, cx);
        } else if self.remote.is_none() && !self.pick {
            cx.emit(ExplorerEvent::OpenFile(path));
        }
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else {
            return;
        };
        let from = self
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        self.load(parent, from, window, cx);
    }

    /// `~`: the home of the tree shown, the distro's, the remote machine's
    /// or this computer's.
    fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() {
            self.list_remote("~".into(), None, window, cx);
        } else if self.in_distro() {
            self.go_distro(window, cx);
        } else {
            self.go_local_home(window, cx);
        }
    }

    fn go_local_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(home) = dirs::home_dir() {
            self.load(home, None, window, cx);
        }
    }

    /// Whether the folder shown is in the WSL distro agents run in.
    fn in_distro(&self) -> bool {
        self.remote.is_none()
            && self
                .backend
                .distro_path(&self.dir.to_string_lossy())
                .is_some()
    }

    /// How `path` reads: its Linux path when it is in the WSL distro agents
    /// run in, else as it is.
    fn display_path(&self, path: &Path) -> PathBuf {
        if self.remote.is_some() {
            return path.to_path_buf();
        }
        self.backend
            .distro_path(&path.to_string_lossy())
            .map_or_else(|| path.to_path_buf(), PathBuf::from)
    }

    fn open_agent(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.target() {
            cx.emit(if self.pick {
                ExplorerEvent::Pick(target)
            } else {
                ExplorerEvent::OpenAgent(target)
            });
        }
    }

    /// A terminal opens on this computer only: none for a remote machine,
    /// nor while picking a folder.
    fn open_terminal(&mut self, cx: &mut Context<Self>) {
        if self.remote.is_none()
            && !self.pick
            && let Some(target) = self.target()
        {
            cx.emit(ExplorerEvent::OpenTerminal(target));
        }
    }

    /// Both raw keys and the workspace's bound CloseOverlay action must
    /// dismiss only the innermost layer, including an in-flight editor.
    fn press_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            self.cancel_folder_edit(window, cx);
        } else if self.menu.is_some() {
            self.close_folder_menu(window, cx);
        } else if self.shortcuts_focused {
            self.toggle_shortcuts(window, cx);
        } else if !self.filter.read(cx).value().is_empty() {
            self.filter
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.refilter(None, window, cx);
        } else {
            cx.emit(ExplorerEvent::Close);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // PopupMenu owns navigation, activation and Escape while focused.
        if self.menu.is_some() {
            return;
        }
        if self.editor.is_some() {
            match event.keystroke.key.as_str() {
                "escape" => self.press_escape(window, cx),
                "enter" => self.submit_folder_edit(window, cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let secondary = if cfg!(target_os = "macos") {
            m.platform
        } else {
            m.control
        };
        let typed = !self.filter.read(cx).value().is_empty();
        match keystroke.key.as_str() {
            "f10" if m.shift => self.open_folder_menu(self.menu_anchor.get(), window, cx),
            "f2" if !m.modified() => {
                if (self.shortcuts_focused || self.selected_entry().is_some_and(|e| e.is_dir))
                    && let Some(target) = self.target()
                {
                    self.edit_folder(target, true, window, cx);
                }
            }
            "n" if m.alt && !m.control && !m.platform => {
                self.edit_folder(self.dir.clone(), false, window, cx);
            }
            "p" if m.alt && !m.control && !m.platform => {
                if (self.shortcuts_focused || self.selected_entry().is_some_and(|e| e.is_dir))
                    && let Some(target) = self.target()
                {
                    self.toggle_pin(target, cx);
                }
            }
            "escape" => self.press_escape(window, cx),
            "left" if m.alt && !m.control && !m.platform => {
                self.focus_shortcuts(window, cx);
            }
            "right" if m.alt && !m.control && !m.platform => {
                if self.shortcuts_focused {
                    self.toggle_shortcuts(window, cx);
                }
            }
            "enter" if secondary => self.open_agent(cx),
            "enter" if m.alt => self.open_terminal(cx),
            "enter" | "right" if self.shortcuts_focused => {
                if let Some(folder) = self.selected_recent().cloned() {
                    self.load(folder, None, window, cx);
                }
            }
            // A typed path: into the folder it completes to, else there.
            "enter" => match self.typed.clone() {
                Some(_) if self.selected_entry().is_some_and(|e| e.is_dir) => {
                    self.enter(self.selected, window, cx)
                }
                Some(path) => self.go_to(path, window, cx),
                None => self.enter(self.selected, window, cx),
            },
            // ⇥ completes a typed path to the folder selected.
            "tab" if self.typed.is_some() => self.complete(window, cx),
            "tab" if !m.control && !m.platform && !m.alt && self.shortcut_count() > 0 => {
                self.toggle_shortcuts(window, cx)
            }
            "s" if m.alt && !m.control && !m.platform => self.switch_tree(window, cx),
            "up" if m.alt => self.go_up(window, cx),
            "up" => self.move_selection(-1, cx),
            "down" => self.move_selection(1, cx),
            "p" if m.control => self.move_selection(-1, cx),
            "n" if m.control => self.move_selection(1, cx),
            "right" if !typed && self.selected_entry().is_some_and(|e| e.is_dir) => {
                self.enter(self.selected, window, cx)
            }
            "left" | "backspace" if !typed && !m.modified() => self.go_up(window, cx),
            // oil's keys, while nothing is typed (then they filter as usual).
            "-" if !typed && !m.modified() => self.go_up(window, cx),
            _ if !typed && keystroke.key_char.as_deref() == Some("~") => self.go_home(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The path shown as clickable segments: click one to go there. The
    /// current folder always shows whole (truncated only when it alone is
    /// wider than the row); the earlier segments give way from the first.
    fn render_crumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // In the distro: its name, then the Linux path's folders.
        let mut crumbs: Vec<(String, PathBuf)> =
            match distro_crumbs(&self.dir.to_string_lossy(), &self.backend)
                .filter(|_| self.remote.is_none())
            {
                Some(crumbs) => crumbs
                    .into_iter()
                    .map(|crumb| (crumb.label, PathBuf::from(crumb.path)))
                    .collect(),
                None => local_crumbs(&self.dir)
                    .into_iter()
                    .map(|crumb| (crumb.label, PathBuf::from(crumb.path)))
                    .collect(),
            };
        let full = SharedString::from(self.display_path(&self.dir).display().to_string());
        let current = crumbs.pop().map(|(label, path)| {
            self.render_crumb(crumbs.len(), label, path, Some(full), cx)
                // Never yields to the earlier segments, only to the row.
                .flex_shrink_0()
                .max_w_full()
        });
        let height = rems(24. / 16.);
        h_flex()
            .debug_selector(|| "explorer-crumbs".into())
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_0p5()
            .text_size(rems(13. / 16.))
            .child(
                // One row pinned to its end: when the path is longer than
                // the room, the first segments run off the left edge and
                // are clipped, the later ones stay next to the current
                // folder with no gap before them.
                h_flex()
                    .min_w_0()
                    .h(height)
                    .justify_end()
                    .gap_0p5()
                    .overflow_hidden()
                    .children(crumbs.into_iter().enumerate().map(|(i, (label, path))| {
                        self.render_crumb(i, label, path, None, cx)
                            .flex_none()
                            .h(height)
                    })),
            )
            .children(current.map(|crumb| crumb.h(height)))
    }

    /// Segment `i` of the path: a chevron after the first, then its label,
    /// with the full path in a tooltip when given.
    fn render_crumb(
        &self,
        i: usize,
        label: String,
        path: PathBuf,
        full: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = full.is_some();
        h_flex()
            .min_w_0()
            .gap_0p5()
            .when(i > 0, |d| {
                d.child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .flex_none()
                        .text_color(ui::muted()),
                )
            })
            .child(
                div()
                    .id(("explorer-crumb", i))
                    .debug_selector(move || format!("explorer-crumb-{i}"))
                    .min_w_0()
                    .truncate()
                    .px_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(if current { ui::fg() } else { ui::muted() })
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.load(path.clone(), None, window, cx)
                    }))
                    .when_some(full, |d, full| {
                        d.tooltip(move |window, cx| ui::tooltip(full.clone()).build(window, cx))
                    })
                    .child(label),
            )
    }

    /// A list header: "Recent", or the folder shown above its entries.
    fn render_header(&self, section: &str, cx: &App) -> Stateful<Div> {
        let (id, label) = match section {
            "pinned" => (
                "explorer-pinned-header",
                crate::shared::language::text(cx, "explorer.pinned"),
            ),
            "recent" => (
                "explorer-recent-header",
                crate::shared::language::text(cx, "explorer.recent"),
            ),
            _ => (
                "explorer-entries-header",
                ui::split_path(&self.display_path(&self.dir)).1,
            ),
        };
        h_flex()
            .id(id)
            .debug_selector(move || id.into())
            .w_full()
            .h(rems(32. / 16.))
            .flex_none()
            .items_end()
            .px_3()
            .pb_1p5()
            .text_size(rems(12. / 16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ui::muted())
            .child(div().min_w_0().truncate().child(label))
    }

    /// Recent folder `i` (also its selectable row): its name, and where it is.
    fn render_recent(
        &self,
        i: usize,
        folder: &Path,
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (parent, name) = ui::split_path(&self.display_path(folder));
        let full = SharedString::from(self.display_path(folder).display().to_string());
        let folder = folder.to_path_buf();
        let index = if pinned { i } else { self.pinned.len() + i };
        let id = if pinned {
            "explorer-pinned"
        } else {
            "explorer-recent"
        };
        ui::option_row(
            (id, i),
            self.shortcuts_focused && self.recent_selected == index,
        )
        .debug_selector(move || format!("{id}-{i}"))
        .h(rems(48. / 16.))
        .relative()
        .when(
            self.shortcuts_focused && self.recent_selected == index,
            |row| row.child(self.track_menu_anchor()),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if this.pick {
                    return;
                }
                this.shortcuts_focused = true;
                this.recent_selected = index;
                this.open_folder_menu(event.position, window, cx);
            }),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.load(folder.clone(), None, window, cx);
        }))
        .tooltip(move |window, cx| ui::tooltip(full.clone()).build(window, cx))
        .child(
            div()
                .debug_selector(move || format!("{id}-{i}-icon"))
                .flex_none()
                .child(
                    Icon::new(if pinned {
                        IconName::Pin
                    } else {
                        IconName::FolderClock
                    })
                    .small()
                    .text_color(if pinned {
                        ui::accent()
                    } else {
                        ui::muted()
                    }),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .debug_selector(move || format!("{id}-{i}-title"))
                        .truncate()
                        .text_sm()
                        .text_color(ui::fg())
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(parent),
                ),
        )
    }

    /// A selectable row's frame: selection, hover, click selects and a
    /// double click enters.
    fn row_frame(
        &self,
        id: (&'static str, usize),
        selector: String,
        row: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = row == self.selected;
        h_flex()
            .relative()
            .when(selected && !self.shortcuts_focused, |row| {
                row.child(self.track_menu_anchor())
            })
            .id(id)
            .debug_selector(move || selector)
            .w_full()
            .h(rems(32. / 16.))
            .flex_none()
            .px_3()
            .gap_2()
            .rounded_lg()
            .cursor_pointer()
            .when(selected, |d| d.bg(ui::raised()))
            .when(!selected, |d| d.hover(|s| s.bg(ui::surface_hover())))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if this.pick {
                        return;
                    }
                    this.shortcuts_focused = false;
                    this.selected = row;
                    this.open_folder_menu(event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.shortcuts_focused = false;
                this.selected = row;
                if event.click_count() > 1 {
                    this.enter(row, window, cx);
                }
                cx.notify();
            }))
    }

    /// Entry `i` of the folder, selectable row `row`.
    fn render_row(
        &self,
        row: usize,
        i: usize,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let repo = entry.is_dir && self.repos.contains(&entry.name);
        let icon = match (entry.is_dir, repo) {
            (true, true) => IconName::FolderGit,
            (true, false) => IconName::Folder,
            _ => IconName::File,
        };
        self.row_frame(("explorer-row", i), format!("explorer-row-{i}"), row, cx)
            .child(Icon::new(icon).small().text_color(if entry.is_dir {
                ui::accent()
            } else {
                ui::muted()
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(rems(14. / 16.))
                    .text_color(if entry.is_dir { ui::fg() } else { ui::muted() })
                    .child(if entry.is_dir {
                        format!("{}/", entry.name)
                    } else {
                        entry.name.clone()
                    }),
            )
            .when(entry.is_dir && !self.pick, |d| {
                d.child(
                    ActionButton::new(("explorer-row-actions", i))
                        .debug_selector(move || format!("explorer-row-actions-{i}"))
                        .ghost()
                        .xsmall()
                        .flex_none()
                        .icon(Icon::new(IconName::Ellipsis))
                        .tooltip(crate::shared::language::text(cx, "explorer.actions_tip"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.shortcuts_focused = false;
                            this.selected = row;
                            this.open_folder_menu(window.mouse_position(), window, cx);
                            cx.stop_propagation();
                        })),
                )
            })
            .when(repo, |d| {
                d.child(div().text_xs().text_color(ui::muted()).child("repo"))
            })
    }

    /// One shortcut list and scroll handle, shared by the rail and drawer.
    fn render_shortcuts(&self, drawer: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let selector = if drawer {
            "explorer-shortcuts-drawer"
        } else {
            "explorer-shortcuts-rail"
        };
        v_flex()
            .id(selector)
            .debug_selector(move || selector.into())
            .w(rems(if drawer { 336. / 16. } else { 208. / 16. }))
            .max_w_full()
            .flex_none()
            .min_w_0()
            .min_h_0()
            .rounded_lg()
            .bg(ui::surface())
            .when(drawer, |rail| {
                rail.absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .occlude()
                    .child(
                        h_flex()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(crate::shared::language::text(cx, "explorer.shortcuts")),
                            )
                            .child(
                                ActionButton::new("explorer-shortcuts-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::X))
                                    .tooltip(crate::shared::language::text(
                                        cx,
                                        "explorer.close_shortcuts",
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_shortcuts(window, cx)
                                    })),
                            ),
                    )
            })
            .when(!self.pinned.is_empty(), |rail| {
                rail.child(self.render_header("pinned", cx)).child(
                    uniform_list(
                        "explorer-pinned-list",
                        self.pinned.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|i| this.render_recent(i, &this.pinned[i], true, cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .h(rems(self.pinned.len().min(4) as f32 * 48. / 16.))
                    .min_h_0()
                    .p_2()
                    .track_scroll(&self.pinned_scroll),
                )
            })
            .when(!self.recent.is_empty(), |rail| {
                rail.child(self.render_header("recent", cx))
            })
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "explorer-shortcuts-list",
                            self.recent.len(),
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|i| this.render_recent(i, &this.recent[i], false, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .flex_1()
                        .min_h_0()
                        .p_2()
                        .track_scroll(&self.recent_scroll),
                    )
                    .vertical_scrollbar(&self.recent_scroll),
            )
    }

    /// With agents in a WSL distro, the button that crosses trees: to this
    /// computer's folders from the distro's, to the distro's from anywhere
    /// else. On a remote machine, its name instead.
    fn render_switch(&self, compact: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(machine) = &self.remote {
            return Some(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .px_1p5()
                    .debug_selector(|| "explorer-machine".into())
                    .text_xs()
                    .text_color(ui::muted())
                    .child(Icon::new(IconName::Server).xsmall())
                    .child(machine.name.clone())
                    .into_any_element(),
            );
        }
        let Backend::Wsl { distro } = &self.backend else {
            return None;
        };
        let (id, icon, label, tooltip) = if self.in_distro() {
            (
                "explorer-windows",
                IconName::Monitor,
                "Windows".to_string(),
                "Browse this computer's folders".to_string(),
            )
        } else {
            (
                "explorer-distro",
                IconName::Server,
                distro.clone(),
                format!("Browse {distro} (WSL), where agents run"),
            )
        };
        Some(
            ActionButton::new(id)
                .ghost()
                .xsmall()
                .flex_none()
                .debug_selector(|| "explorer-switch".into())
                .icon(Icon::new(icon))
                .when(!compact, |button| button.label(label))
                .tooltip(tooltip)
                .on_click(cx.listener(|this, _, window, cx| this.switch_tree(window, cx)))
                .into_any_element(),
        )
    }
}

/// `path` as the remote machine reads it: `/` between its parts, whatever
/// this computer joins them with.
pub(crate) fn remote_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    }
}

/// `dir`'s entries (at most [`MAX_ENTRIES`]) and which folders are git repos.
fn read_dir(dir: &Path) -> std::io::Result<(Vec<Entry>, HashSet<String>)> {
    let mut entries = Vec::new();
    let mut repos = HashSet::new();
    for item in std::fs::read_dir(dir)?.flatten().take(MAX_ENTRIES) {
        let name = item.file_name().to_string_lossy().into_owned();
        // Follow symlinks so a linked folder can be entered.
        let is_dir = item.path().is_dir();
        if is_dir && item.path().join(".git").exists() {
            repos.insert(name.clone());
        }
        entries.push(Entry { name, is_dir });
    }
    Ok((entries, repos))
}

impl ExplorerView {
    fn dismiss_from_backdrop(&self, cx: &mut Context<Self>) {
        // Keep the editor alive until its mutation can report the result.
        if self.editor.is_none() {
            cx.emit(ExplorerEvent::Close);
        }
    }
}

impl Render for ExplorerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.list_rem_size != window.rem_size() {
            self.list_rem_size = window.rem_size();
            // Uniform lists retain pixel offsets, not logical row anchors.
            // Reapply the cursors at the new row scale so zoom cannot leave
            // a selected row outside the virtualized range. Drawer toggles
            // and width-only changes keep the existing scroll untouched.
            self.scroll
                .scroll_to_item(self.selected, ScrollStrategy::Nearest);
            self.scroll_shortcut();
        }
        // 208px shortcuts + 336px directory/action minimum + 32px insets,
        // scaled with text. The rail yields before the directory gets squeezed.
        // Measure the allocated panel, not a column whose width changes.
        let compact = self.panel_width.get() > 0.
            && self.panel_width.get() < f32::from(rems(576. / 16.).to_pixels(window.rem_size()));
        let width = self.panel_width.clone();
        let view = cx.entity_id();
        let list = if self.rows() == 0 {
            let text = match (&self.typed, &self.error) {
                (_, Some(error)) => format!("Can't read this folder: {error}"),
                (Some(path), None) => format!("↵ goes to {}", self.display_path(path).display()),
                (None, None) if self.entries.is_empty() => "Empty folder".into(),
                (None, None) => "No matches".into(),
            };
            v_flex()
                .id("explorer-list")
                .flex_1()
                .min_h_0()
                .p_2()
                // Nothing to say before the first folder is read.
                .when(!self.dir.as_os_str().is_empty(), |d| {
                    d.child(
                        div()
                            .py_8()
                            .text_center()
                            .text_sm()
                            .text_color(ui::muted())
                            .child(text),
                    )
                })
                .into_any_element()
        } else {
            uniform_list(
                "explorer-list",
                self.shown.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|i| this.render_row(i, i, &this.shown[i], cx))
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .p_2()
            .track_scroll(&self.scroll)
            .into_any_element()
        };
        let (secondary, alt) = if cfg!(target_os = "macos") {
            ("⌘", "⌥")
        } else {
            ("Ctrl", "Alt")
        };
        let remote = self.remote.as_ref().map(|machine| machine.name.clone());
        let for_tab = !self.pick && self.remote.as_ref().is_some_and(|machine| machine.for_tab);
        let show_in_tab = remote.as_ref().filter(|_| for_tab).map(|name| {
            ActionButton::new("explorer-show-in-tab")
                .primary()
                .xsmall()
                .flex_none()
                .debug_selector(|| "explorer-show-in-tab".into())
                .icon(Icon::new(IconName::Folder))
                .label(crate::shared::language::text(cx, "explorer.show_in_tab"))
                .tooltip(
                    crate::shared::language::text(cx, "explorer.show_in_tab_tip")
                        .replace("{}", name),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.dir.as_os_str().is_empty() {
                        cx.emit(ExplorerEvent::ShowInTab(this.dir.clone()))
                    }
                }))
        });
        let open_here = ActionButton::new("explorer-open-agent");
        // One primary action: showing the folder in the tab, when offered.
        let open_here = if for_tab {
            open_here.ghost()
        } else {
            open_here.primary()
        };
        let open_tip = match &remote {
            _ if self.pick => crate::shared::language::text(cx, "explorer.pick_tip"),
            Some(name) => {
                crate::shared::language::text(cx, "explorer.open_tip_remote").replace("{}", name)
            }
            None => crate::shared::language::text(cx, "explorer.open_tip"),
        };
        let pick = self.pick;
        // Picking, its main action chooses the folder shown.
        let open_here = if pick {
            open_here
                .icon(Icon::new(IconName::Check))
                .label(crate::shared::language::text(cx, "explorer.pick"))
        } else {
            open_here.icon(Icon::new(IconName::Bot)).label("Open here")
        };
        let agent_hint = if pick {
            crate::shared::language::text(cx, "explorer.pick_hint")
        } else {
            "Gentle Shell".to_string()
        };

        let panel = v_flex()
            .id("explorer")
            .relative()
            .debug_selector(|| "explorer".into())
            .w(rems(896. / 16.))
            .h(rems(656. / 16.))
            .min_w_0()
            .max_w_full()
            .max_h_full()
            .rounded_2xl()
            .border_1()
            .border_color(ui::border_strong())
            .bg(ui::screen_bg())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .h(rems(48. / 16.))
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(ui::border())
                    .child(
                        ActionButton::new("explorer-up")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::ArrowUp))
                            .tooltip("Parent folder (-)")
                            .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
                    )
                    .child(self.render_crumbs(cx))
                    .children(self.render_switch(compact, cx))
                    .children(show_in_tab)
                    .child(
                        open_here
                            .xsmall()
                            .flex_none()
                            .debug_selector(move || {
                                if pick {
                                    "explorer-pick"
                                } else {
                                    "explorer-open-agent"
                                }
                                .into()
                            })
                            .tooltip(open_tip)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.dir.as_os_str().is_empty() {
                                    cx.emit(if this.pick {
                                        ExplorerEvent::Pick(this.dir.clone())
                                    } else {
                                        ExplorerEvent::OpenAgent(this.dir.clone())
                                    })
                                }
                            })),
                    ),
            )
            .child(
                h_flex()
                    .h(rems(44. / 16.))
                    .min_w_0()
                    .flex_none()
                    .px_4()
                    .gap_3()
                    .debug_selector(|| "explorer-input-row".into())
                    .child(Icon::new(IconName::Search).text_color(ui::muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(rems(14. / 16.))
                            .child(Input::new(&self.filter).appearance(false)),
                    )
                    .when(self.remote.is_none() && !pick, |row| {
                        row.child(
                            ActionButton::new("explorer-new-folder")
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .debug_selector(|| "explorer-new-folder".into())
                                .icon(Icon::new(IconName::Plus))
                                .tooltip(crate::shared::language::text(
                                    cx,
                                    "explorer.new_folder_tip",
                                ))
                                .when(!compact, |button| {
                                    button.label(crate::shared::language::text(
                                        cx,
                                        "explorer.new_folder",
                                    ))
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.edit_folder(this.dir.clone(), false, window, cx)
                                })),
                        )
                    })
                    .when(self.remote.is_none(), |row| {
                        let pinned = self.is_pinned(&self.dir);
                        row.child(
                            div()
                                .flex_none()
                                .when(pinned, |d| {
                                    d.debug_selector(|| "explorer-pin-current-active".into())
                                })
                                .child(
                                    ActionButton::new("explorer-pin-current")
                                        .ghost()
                                        .xsmall()
                                        .flex_none()
                                        .debug_selector(|| "explorer-pin-current".into())
                                        .icon(Icon::new(IconName::Pin))
                                        .tooltip(crate::shared::language::text(
                                            cx,
                                            if pinned {
                                                "explorer.unpin_here"
                                            } else {
                                                "explorer.pin_here"
                                            },
                                        ))
                                        .when(!compact, |button| {
                                            button.label(crate::shared::language::text(
                                                cx,
                                                if pinned {
                                                    "explorer.unpin_here"
                                                } else {
                                                    "explorer.pin_here"
                                                },
                                            ))
                                        })
                                        .text_color(if pinned { ui::accent() } else { ui::muted() })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_pin(this.dir.clone(), cx)
                                        })),
                                ),
                        )
                    })
                    .when(compact && self.shortcut_count() > 0, |row| {
                        row.child(
                            ActionButton::new("explorer-shortcuts-toggle")
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .debug_selector(|| "explorer-shortcuts-toggle".into())
                                .icon(Icon::new(IconName::FolderClock))
                                .label(crate::shared::language::text(cx, "explorer.shortcuts"))
                                .tooltip(crate::shared::language::text(
                                    cx,
                                    "explorer.shortcuts_tip",
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_shortcuts(window, cx)
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .relative()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .mx_3()
                    .mb_3()
                    .rounded_lg()
                    .bg(ui::well())
                    .when(!compact && self.shortcut_count() > 0, |body| {
                        body.child(self.render_shortcuts(false, cx))
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(self.render_header("entries", cx))
                            .child(
                                v_flex()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .child(list)
                                    .vertical_scrollbar(&self.scroll),
                            ),
                    )
                    .when(compact && self.shortcuts_focused, |body| {
                        body.child(self.render_shortcuts(true, cx))
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .min_w_0()
                    .px_4()
                    .py_3()
                    .gap_4()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(
                        v_flex()
                            .debug_selector(|| "explorer-hints".into())
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                ui::hint_row(
                                    [
                                        ui::hint(
                                            [ui::kbd("↵")],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.hint_enter",
                                            ),
                                        )
                                        .debug_selector(|| "explorer-hint-enter".into()),
                                        ui::hint(
                                            [ui::kbd("-")],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.hint_parent",
                                            ),
                                        )
                                        .debug_selector(|| "explorer-hint-parent".into()),
                                        ui::hint(
                                            [ui::kbd("~")],
                                            crate::shared::language::text(cx, "explorer.hint_home"),
                                        )
                                        .debug_selector(|| "explorer-hint-home".into()),
                                    ]
                                    .into_iter()
                                    .chain((self.shortcut_count() > 0).then(|| {
                                        ui::hint(
                                            [ui::kbd(crate::shared::language::text(
                                                cx,
                                                "explorer.focus_panes_key",
                                            ))],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.focus_panes",
                                            ),
                                        )
                                        .debug_selector(|| "explorer-hint-focus-panes".into())
                                    }))
                                    .chain(
                                        (remote.is_none()
                                            && matches!(self.backend, Backend::Wsl { .. }))
                                        .then(|| {
                                            ui::hint(
                                                [ui::kbd(crate::shared::language::text(
                                                    cx,
                                                    "explorer.switch_tree_key",
                                                ))],
                                                crate::shared::language::text(
                                                    cx,
                                                    "explorer.switch_tree",
                                                ),
                                            )
                                        }),
                                    ),
                                )
                                .flex_none()
                                .gap_2()
                                .debug_selector(|| "explorer-hints-navigation".into()),
                            )
                            .child(
                                ui::hint_row(
                                    std::iter::once(ui::hint(
                                        [ui::key_button(
                                            "explorer-agent",
                                            format!("{secondary} ↵"),
                                        )
                                        .debug_selector(|| "explorer-agent".into())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.open_agent(cx)),
                                        )],
                                        agent_hint,
                                    ))
                                    .chain((remote.is_none() && !pick).then(|| {
                                        ui::hint(
                                            [ui::key_button(
                                                "explorer-terminal",
                                                format!("{alt} ↵"),
                                            )
                                            .debug_selector(|| "explorer-terminal".into())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_terminal(cx)
                                            }))],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.hint_terminal",
                                            ),
                                        )
                                    }))
                                    .chain((remote.is_none() && !pick).then(|| {
                                        ui::hint(
                                            [ui::kbd(crate::shared::language::text(
                                                cx,
                                                "explorer.new_folder_key",
                                            ))],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.new_folder",
                                            ),
                                        )
                                        .debug_selector(|| "explorer-hint-alt-n".into())
                                    }))
                                    .chain((remote.is_none() && !pick).then(|| {
                                        ui::hint(
                                            [ui::kbd(crate::shared::language::text(
                                                cx,
                                                "explorer.pin_key",
                                            ))],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.pin_toggle",
                                            ),
                                        )
                                        .debug_selector(|| "explorer-hint-alt-p".into())
                                    }))
                                    .chain(remote.is_none().then(|| {
                                        ui::hint(
                                            [ui::kbd(crate::shared::language::text(
                                                cx,
                                                "explorer.rename_key",
                                            ))],
                                            crate::shared::language::text(
                                                cx,
                                                "explorer.rename_folder",
                                            ),
                                        )
                                        .debug_selector(|| "explorer-hint-f2".into())
                                    }))
                                    .chain((!pick).then(
                                        || {
                                            ui::hint(
                                                [ui::kbd(crate::shared::language::text(
                                                    cx,
                                                    "explorer.actions_key",
                                                ))],
                                                crate::shared::language::text(
                                                    cx,
                                                    "explorer.actions",
                                                ),
                                            )
                                        },
                                    )),
                                )
                                .flex_none()
                                .gap_2()
                                .debug_selector(|| "explorer-hints-actions".into()),
                            ),
                    )
                    .child(ui::hint(
                        [ui::key_button("explorer-close", "esc")
                            .debug_selector(|| "explorer-close".into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.shortcuts_focused {
                                    this.toggle_shortcuts(window, cx);
                                } else {
                                    this.dismiss_from_backdrop(cx);
                                }
                            }))],
                        crate::shared::language::text(cx, "explorer.hint_close"),
                    )),
            )
            .children(self.render_folder_editor(cx));

        div()
            .id("explorer-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(32.))
            .occlude()
            // Bound actions dispatch before raw key listeners in the real
            // workspace. Consume CloseOverlay here, before the workspace can
            // discard the picker (and an editor still performing a mutation).
            .on_action(cx.listener(
                |this, _: &crate::features::workspace::CloseOverlay, window, cx| {
                    this.press_escape(window, cx);
                    cx.stop_propagation();
                },
            ))
            .map(|overlay| {
                // macOS binds Alt+Left/Right to input actions, dispatched before
                // raw keys. Capture them above the focused filter, but leave
                // menu/editor input and browsers without shortcuts alone.
                #[cfg(target_os = "macos")]
                let overlay = overlay
                    .capture_action(cx.listener(
                        |this, _: &gpui_kit::base::input::MoveToPreviousWord, window, cx| {
                            if this.menu.is_none()
                                && this.editor.is_none()
                                && this.shortcut_count() > 0
                            {
                                this.focus_shortcuts(window, cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .capture_action(cx.listener(
                        |this, _: &gpui_kit::base::input::MoveToNextWord, window, cx| {
                            if this.menu.is_none()
                                && this.editor.is_none()
                                && this.shortcut_count() > 0
                            {
                                if this.shortcuts_focused {
                                    this.toggle_shortcuts(window, cx);
                                }
                                cx.stop_propagation();
                            }
                        },
                    ));
                overlay
            })
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|this, _, _, cx| this.dismiss_from_backdrop(cx)))
            .children(self.render_folder_menu())
            .child(ui::pop_in(
                "explorer-in",
                div()
                    .relative()
                    .flex()
                    .min_w_0()
                    .max_w_full()
                    .max_h_full()
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                let measured = f32::from(bounds.size.width);
                                if (measured - width.get()).abs() > 0.1 {
                                    width.set(measured);
                                    cx.notify(view);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(panel),
            ))
    }
}
