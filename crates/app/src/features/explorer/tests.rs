//! The explorer in a headless window over a temporary folder: what it lists,
//! when, and which rows it draws.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

// Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
use gpui_kit::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, px, rems,
    size,
};

use gentle_core::backend::Backend;

use super::{ExplorerEvent, ExplorerView};

/// A temporary folder, removed when dropped.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> Temp {
    let dir = std::env::temp_dir().join(format!("gs-explorer-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Temp(dir)
}

/// A file, a folder, a repository and (on Unix) links to both folders.
fn project(root: &Path) {
    std::fs::write(root.join("notes.txt"), "").unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "").unwrap();
    std::fs::create_dir_all(root.join("repo/.git")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("src"), root.join("linked")).unwrap();
        std::os::unix::fs::symlink(root.join("repo"), root.join("linked-repo")).unwrap();
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
}

fn open(cx: &mut TestAppContext, dir: PathBuf) -> (Entity<ExplorerView>, &mut VisualTestContext) {
    open_with(cx, dir, Vec::new())
}

fn open_with(
    cx: &mut TestAppContext,
    dir: PathBuf,
    recent: Vec<PathBuf>,
) -> (Entity<ExplorerView>, &mut VisualTestContext) {
    open_on(cx, dir, recent, Backend::Local)
}

fn open_on(
    cx: &mut TestAppContext,
    dir: PathBuf,
    recent: Vec<PathBuf>,
    backend: Backend,
) -> (Entity<ExplorerView>, &mut VisualTestContext) {
    init(cx);
    let (view, cx) =
        cx.add_window_view(|window, cx| ExplorerView::new(dir, recent, backend, window, cx));
    cx.run_until_parked();
    (view, cx)
}

fn load(view: &Entity<ExplorerView>, dir: PathBuf, cx: &mut VisualTestContext) {
    view.update_in(cx, |this, window, cx| this.load(dir, None, window, cx));
}

/// The rows as shown: folders with a trailing slash.
fn shown(view: &Entity<ExplorerView>, cx: &VisualTestContext) -> Vec<String> {
    view.read_with(cx, |this, _| {
        this.shown
            .iter()
            .map(|e| format!("{}{}", e.name, if e.is_dir { "/" } else { "" }))
            .collect()
    })
}

fn dir(view: &Entity<ExplorerView>, cx: &VisualTestContext) -> PathBuf {
    view.read_with(cx, |this, _| this.dir.clone())
}

fn row(i: usize) -> &'static str {
    Box::leak(format!("explorer-row-{i}").into_boxed_str())
}

/// Redraw at `rem` px per rem (16 is 100 %, 24 is 150 %) in a window
/// `width` px wide.
fn zoom(view: &Entity<ExplorerView>, rem: f32, width: f32, cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(width), px(900.)));
    cx.update(|window, _| window.set_rem_size(px(rem)));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
}

fn bounds(selector: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.left() >= outer.left()
        && inner.right() <= outer.right()
        && inner.top() >= outer.top()
        && inner.bottom() <= outer.bottom()
}

#[gpui_kit::test]
fn lists_folders_first_marking_repositories_and_following_links(cx: &mut TestAppContext) {
    let root = temp("list");
    project(&root.0);
    let (view, cx) = open(cx, root.0.clone());

    assert_eq!(dir(&view, cx), root.0);
    let repos = view.read_with(cx, |this, _| this.repos.clone());
    if cfg!(unix) {
        assert_eq!(
            shown(&view, cx),
            ["linked/", "linked-repo/", "repo/", "src/", "notes.txt"]
        );
        assert_eq!(repos, HashSet::from(["repo".into(), "linked-repo".into()]));
    } else {
        assert_eq!(shown(&view, cx), ["repo/", "src/", "notes.txt"]);
        assert_eq!(repos, HashSet::from(["repo".into()]));
    }
}

#[gpui_kit::test]
fn the_folder_is_read_off_the_ui_thread_keeping_the_previous_one_shown(cx: &mut TestAppContext) {
    let root = temp("off-thread");
    project(&root.0);
    let (view, cx) = open(cx, root.0.clone());
    let before = shown(&view, cx);

    load(&view, root.0.join("src"), cx);
    // Navigating returns before the folder is read: the previous listing
    // stays until the new one arrives.
    assert_eq!(dir(&view, cx), root.0);
    assert_eq!(shown(&view, cx), before);

    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("src"));
    assert_eq!(shown(&view, cx), ["main.rs"]);
}

#[gpui_kit::test]
fn nothing_opens_before_the_first_folder_is_read(cx: &mut TestAppContext) {
    let root = temp("first");
    init(cx);
    let window = cx.add_window(|window, cx| {
        ExplorerView::new(root.0.clone(), Vec::new(), Backend::Local, window, cx)
    });
    let view = window.root(cx).unwrap();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &ExplorerEvent, _| {
            if let ExplorerEvent::OpenAgent(folder) | ExplorerEvent::OpenTerminal(folder) = event {
                seen.borrow_mut().push(folder.clone());
            }
        })
    });

    view.update(cx, |this, cx| {
        this.open_agent(cx);
        this.open_terminal(cx);
    });
    assert!(opened.borrow().is_empty());

    cx.run_until_parked();
    view.update(cx, |this, cx| this.open_agent(cx));
    assert_eq!(*opened.borrow(), std::slice::from_ref(&root.0));
}

#[gpui_kit::test]
fn the_latest_navigation_wins(cx: &mut TestAppContext) {
    let root = temp("latest");
    project(&root.0);
    let (view, cx) = open(cx, root.0.clone());

    load(&view, root.0.join("src"), cx);
    load(&view, root.0.join("repo"), cx);
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("repo"));
    assert!(shown(&view, cx).is_empty());

    load(&view, root.0.join("repo"), cx);
    load(&view, root.0.join("src"), cx);
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("src"));
    assert_eq!(shown(&view, cx), ["main.rs"]);
}

#[gpui_kit::test]
fn going_up_selects_the_folder_left_and_clears_the_filter(cx: &mut TestAppContext) {
    let root = temp("up");
    project(&root.0);
    let (view, cx) = open(cx, root.0.join("src"));
    view.update_in(cx, |this, window, cx| {
        this.filter
            .update(cx, |state, cx| state.set_value("ma", window, cx))
    });
    cx.run_until_parked();

    view.update_in(cx, |this, window, cx| this.go_up(window, cx));
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0);
    view.read_with(cx, |this, cx| {
        assert_eq!(this.filter.read(cx).value(), "");
        assert_eq!(this.selected_entry().map(|e| e.name.as_str()), Some("src"));
    });
}

#[gpui_kit::test]
fn an_unreadable_folder_says_why(cx: &mut TestAppContext) {
    let root = temp("missing");
    let missing = root.0.join("gone");
    let why = std::fs::read_dir(&missing).unwrap_err().to_string();
    let (view, cx) = open(cx, missing.clone());

    assert_eq!(dir(&view, cx), missing);
    assert!(shown(&view, cx).is_empty());
    assert_eq!(view.read_with(cx, |this, _| this.error.clone()), Some(why));
}

/// A pasted absolute path is not a filter: the list says where ↵ goes,
/// nothing opens until then, and ↵ shows that folder (a file in its folder,
/// selected).
#[gpui_kit::test]
fn a_pasted_path_goes_there_on_enter(cx: &mut TestAppContext) {
    let root = temp("paste");
    project(&root.0);
    let (view, cx) = open(cx, root.0.join("src"));

    cx.simulate_input(&root.0.join("repo").display().to_string());
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        assert_eq!(this.typed.as_deref(), Some(root.0.join("repo").as_path()));
        // It completes from its folder: the folder it names comes first.
        assert_eq!(this.selected_entry().map(|e| e.name.as_str()), Some("repo"));
        assert_eq!(this.target(), Some(root.0.join("repo")));
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("repo"));
    view.read_with(cx, |this, cx| {
        assert_eq!(this.filter.read(cx).value(), "");
        assert_eq!(this.typed, None);
    });

    cx.simulate_input(&root.0.join("notes.txt").display().to_string());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0);
    view.read_with(cx, |this, _| {
        assert_eq!(
            this.selected_entry().map(|e| e.name.as_str()),
            Some("notes.txt")
        );
    });
}

#[gpui_kit::test]
fn a_long_folder_draws_the_rows_in_view_and_follows_the_selection(cx: &mut TestAppContext) {
    let root = temp("long");
    for i in 0..300 {
        std::fs::write(root.0.join(format!("file-{i:03}")), "").unwrap();
    }
    let (view, cx) = open(cx, root.0.clone());

    // The virtualized directory keeps a full-width, text-scaled first row.
    let first = bounds(row(0), cx);
    assert_eq!(first.size.height, px(32.));
    assert!(inside(first, bounds("explorer", cx)));
    assert!(cx.debug_bounds(row(299)).is_none());

    // ↑ from the first row wraps to the last, scrolled into view.
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |this, _| this.selected), 299);
    assert!(cx.debug_bounds(row(299)).is_some());
    assert!(cx.debug_bounds(row(0)).is_none());
}

/// What ⌘↵ would open now.
fn opens(view: &Entity<ExplorerView>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(view, move |_, event: &ExplorerEvent, _| {
            if let ExplorerEvent::OpenAgent(folder) = event {
                seen.borrow_mut().push(folder.clone());
            }
        })
    });
    view.update(cx, |this, cx| this.open_agent(cx));
    opened.take()
}

fn drawn(selector: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

/// Shortcuts stay beside the directory, never displacing its selection.
/// Tab reaches their independent keyboard cursor; Enter browses a shortcut.
#[gpui_kit::test]
fn recent_shortcuts_are_separate_from_folder_selection(cx: &mut TestAppContext) {
    let root = temp("recent");
    project(&root.0);
    let elsewhere = temp("recent-elsewhere");
    std::fs::create_dir_all(elsewhere.0.join("inner")).unwrap();
    let other = root.0.join("repo");
    // The folder shown is no recent row of its own (Open here opens it),
    // however it was reached.
    let itself = dunce::canonicalize(&root.0).unwrap();
    let recent = vec![elsewhere.0.clone(), itself, other.clone()];
    let (view, cx) = open_with(cx, root.0.clone(), recent);

    assert!(drawn("explorer-recent-header", cx));
    assert!(drawn("explorer-recent-0", cx));
    assert!(drawn("explorer-recent-1", cx));
    assert!(!drawn("explorer-recent-2", cx));
    assert!(drawn("explorer-row-0", cx), "the folder's entries follow");
    assert!(bounds("explorer-recent-1", cx).right() <= bounds("explorer-row-0", cx).left());
    let first_entry = shown(&view, cx)[0].trim_end_matches('/').to_string();
    assert_eq!(opens(&view, cx), [root.0.join(&first_entry)]);

    cx.simulate_keystrokes("tab");
    assert_eq!(opens(&view, cx), std::slice::from_ref(&elsewhere.0));
    cx.simulate_keystrokes("down");
    assert_eq!(opens(&view, cx), std::slice::from_ref(&other));
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(opens(&view, cx), [root.0.join(&first_entry)]);

    // Typing filters only the directory, not the shortcuts.
    cx.simulate_input("src");
    assert!(drawn("explorer-recent-0", cx));
    assert!(drawn("explorer-recent-header", cx));
    assert_eq!(shown(&view, cx), ["src/"]);
    assert_eq!(opens(&view, cx), [root.0.join("src")]);
    // Esc clears the filter and they come back.
    cx.simulate_keystrokes("escape");
    assert!(drawn("explorer-recent-0", cx));

    // Enter on a shortcut browses it; shortcuts remain available.
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), elsewhere.0);
    assert_eq!(shown(&view, cx), ["inner/"]);
    assert!(drawn("explorer-recent-0", cx));
    assert_eq!(opens(&view, cx), [elsewhere.0.join("inner")]);

    // Back on the folder it opened on, from `src`: they show again and
    // `src` stays selected.
    load(&view, root.0.join("src"), cx);
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| this.go_up(window, cx));
    cx.run_until_parked();
    assert!(drawn("explorer-recent-0", cx));
    assert_eq!(opens(&view, cx), [root.0.join("src")]);
}

#[gpui_kit::test]
fn shortcuts_compact_at_the_panel_width_and_restore_selection(cx: &mut TestAppContext) {
    let root = temp("compact");
    for i in 0..300 {
        std::fs::write(root.0.join(format!("file-{i:03}")), "").unwrap();
    }
    let elsewhere = temp("compact-recent");
    let (view, cx) = open_with(cx, root.0.clone(), vec![elsewhere.0.clone()]);
    cx.simulate_keystrokes("up");
    for rem in [12.8, 16., 24.] {
        // 576 rem-scaled panel pixels plus the overlay's 64px margin.
        for (panel_width, wide) in [(577., true), (575., false), (576., true), (575., false)] {
            zoom(&view, rem, panel_width * rem / 16. + 64., cx);
            assert_eq!(drawn("explorer-shortcuts-rail", cx), wide);
            assert_eq!(drawn("explorer-shortcuts-toggle", cx), !wide);
            assert_eq!(view.read_with(cx, |this, _| this.selected), 299);
            assert!(drawn(row(299), cx));
            if !wide {
                cx.simulate_keystrokes("tab");
                assert!(drawn("explorer-shortcuts-drawer", cx));
                assert_eq!(
                    opens(&view, cx).as_slice(),
                    std::slice::from_ref(&elsewhere.0)
                );
                cx.simulate_keystrokes("escape");
                assert!(!drawn("explorer-shortcuts-drawer", cx));
                assert_eq!(view.read_with(cx, |this, _| this.selected), 299);
            }
        }
    }
}

/// With no recent folder the list is the folder's entries alone.
#[gpui_kit::test]
fn without_recent_folders_no_header_shows(cx: &mut TestAppContext) {
    let root = temp("no-recent");
    project(&root.0);
    let (_view, cx) = open(cx, root.0.clone());
    assert!(!drawn("explorer-recent-header", cx));
    assert!(drawn("explorer-row-0", cx));
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let at = bounds(selector, cx).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// Observe opening/closing, not the implementation's pin-change event.
type OpeningEvents = Rc<RefCell<Vec<(&'static str, PathBuf)>>>;

fn opening_events(
    view: &Entity<ExplorerView>,
    cx: &mut VisualTestContext,
) -> (OpeningEvents, gpui_kit::Subscription) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let subscription = cx.update(|_, cx| {
        cx.subscribe(view, move |_, event: &ExplorerEvent, _| {
            let event = match event {
                ExplorerEvent::OpenAgent(path) => ("workspace", path.clone()),
                ExplorerEvent::OpenTerminal(path) => ("terminal", path.clone()),
                ExplorerEvent::OpenFile(path) => ("file", path.clone()),
                ExplorerEvent::Close => ("close", PathBuf::new()),
                _ => return,
            };
            seen.borrow_mut().push(event);
        })
    });
    (events, subscription)
}

/// Pin here means the displayed directory, not the selected child. The
/// indicated toggle lives beside the input and never opens or closes anything.
#[gpui_kit::test]
fn pin_here_toggles_the_displayed_folder_in_the_input_row(cx: &mut TestAppContext) {
    let root = temp("pin-current");
    project(&root.0);
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    for (rem, width) in [(12.8, 1920.), (16., 560.), (24., 800.)] {
        zoom(&view, rem, width, cx);
        assert!(inside(
            bounds("explorer-pin-current", cx),
            bounds("explorer-input-row", cx)
        ));
    }
    assert!(!drawn("explorer-pin-current-active", cx));
    click("explorer-pin-current", cx);
    assert!(drawn("explorer-pin-current-active", cx));
    assert!(!drawn("explorer-pinned-header", cx));
    assert!(drawn("explorer-shortcuts-toggle", cx));
    click("explorer-shortcuts-toggle", cx);
    assert!(drawn("explorer-pinned-header", cx));
    assert!(drawn("explorer-pinned-0", cx));
    cx.simulate_keystrokes("escape");
    click("explorer-pin-current", cx);
    assert!(!drawn("explorer-pin-current-active", cx));
    assert!(!drawn("explorer-pinned-0", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
}

/// Capture every picker result, including accidental opens and dismissal.
fn picking_events(
    view: &Entity<ExplorerView>,
    cx: &mut VisualTestContext,
) -> (OpeningEvents, gpui_kit::Subscription) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let subscription = cx.update(|_, cx| {
        cx.subscribe(view, move |_, event: &ExplorerEvent, _| {
            let event = match event {
                ExplorerEvent::OpenAgent(path) => ("workspace", path.clone()),
                ExplorerEvent::OpenTerminal(path) => ("terminal", path.clone()),
                ExplorerEvent::OpenFile(path) => ("file", path.clone()),
                ExplorerEvent::ShowInTab(path) => ("tab", path.clone()),
                ExplorerEvent::Pick(path) => ("pick", path.clone()),
                ExplorerEvent::PinnedFoldersChanged(_) => ("pins", PathBuf::new()),
                ExplorerEvent::Close => ("close", PathBuf::new()),
            };
            seen.borrow_mut().push(event);
        })
    });
    (events, subscription)
}

fn open_picking<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
    recent: Vec<PathBuf>,
    pinned: Vec<PathBuf>,
) -> (Entity<ExplorerView>, &'a mut VisualTestContext) {
    init(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        ExplorerView::new(root.to_path_buf(), recent, Backend::Local, window, cx)
            .with_pinned_folders(pinned)
            .picking()
    });
    cx.run_until_parked();
    (view, cx)
}

fn right_click(selector: &'static str, cx: &mut VisualTestContext) {
    let at = bounds(selector, cx).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

/// Try both unsafe actions if a menu leaks through, so RED observes the
/// actual emitted events rather than merely the presence of a popup.
fn rejects_picking_menu(
    events: &OpeningEvents,
    cx: &mut VisualTestContext,
    mut invoke: impl FnMut(&mut VisualTestContext),
) {
    let mut offered = false;
    for action in ["explorer-menu-open-agent", "explorer-menu-open-terminal"] {
        invoke(cx);
        offered |= drawn("explorer-folder-menu", cx);
        if drawn(action, cx) {
            click(action, cx);
        } else if drawn("explorer-folder-menu", cx) {
            cx.simulate_keystrokes("escape");
        }
    }
    assert!(
        events.borrow().is_empty(),
        "unexpected events: {:?}",
        events.borrow()
    );
    assert!(!offered, "folder actions must not be offered while picking");
}

fn assert_picking_selection(events: &OpeningEvents, target: PathBuf, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    });
    assert_eq!(events.take(), [("pick", target)]);
}

#[gpui_kit::test]
fn picking_rejects_keyboard_menus_for_directory_and_shortcuts(cx: &mut TestAppContext) {
    let root = temp("pick-keyboard");
    let recent = temp("pick-keyboard-recent");
    let pinned = temp("pick-keyboard-pinned");
    std::fs::create_dir_all(root.0.join("child")).unwrap();
    let (view, cx) = open_picking(cx, &root.0, vec![recent.0.clone()], vec![pinned.0.clone()]);
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| cx.simulate_keystrokes("shift-f10"));
    cx.simulate_keystrokes("tab");
    rejects_picking_menu(&events, cx, |cx| cx.simulate_keystrokes("shift-f10"));
    cx.simulate_keystrokes("down");
    rejects_picking_menu(&events, cx, |cx| cx.simulate_keystrokes("shift-f10"));
    assert_eq!(dir(&view, cx), root.0);
}

#[gpui_kit::test]
fn picking_rejects_directory_right_click_menu(cx: &mut TestAppContext) {
    let root = temp("pick-row");
    let recent = temp("pick-row-recent");
    std::fs::create_dir_all(root.0.join("child")).unwrap();
    std::fs::create_dir_all(root.0.join("other")).unwrap();
    let (view, cx) = open_picking(cx, &root.0, vec![recent.0.clone()], Vec::new());
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| right_click(row(1), cx));
    assert_eq!(dir(&view, cx), root.0);
    assert_picking_selection(&events, root.0.join("child"), cx);
    cx.simulate_keystrokes("tab");
    rejects_picking_menu(&events, cx, |cx| right_click(row(1), cx));
    assert_picking_selection(&events, recent.0.clone(), cx);
}

#[gpui_kit::test]
fn picking_rejects_recent_right_click_menu(cx: &mut TestAppContext) {
    let root = temp("pick-recent");
    let recent = temp("pick-recent-target");
    let (view, cx) = open_picking(cx, &root.0, vec![recent.0.clone()], Vec::new());
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| right_click("explorer-recent-0", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert_picking_selection(&events, root.0.clone(), cx);
}

#[gpui_kit::test]
fn picking_rejects_pinned_right_click_menu(cx: &mut TestAppContext) {
    let root = temp("pick-pinned");
    let pinned = temp("pick-pinned-target");
    let (view, cx) = open_picking(cx, &root.0, Vec::new(), vec![pinned.0.clone()]);
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| right_click("explorer-pinned-0", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert_picking_selection(&events, root.0.clone(), cx);
}

/// Picking a bot folder must not offer disk edits, even through shortcuts.
#[gpui_kit::test]
fn picking_hides_new_folder_and_blocks_edit_shortcuts(cx: &mut TestAppContext) {
    let root = temp("pick-no-edits");
    std::fs::create_dir(root.0.join("source")).unwrap();
    std::fs::write(root.0.join("source/keep.txt"), "untouched").unwrap();
    let (view, cx) = open_picking(cx, &root.0, Vec::new(), Vec::new());
    let (events, _subscription) = picking_events(&view, cx);
    let new_folder_offered = drawn("explorer-new-folder", cx);
    let mut unblocked_shortcuts = Vec::new();
    for key in ["alt-n", "f2"] {
        cx.simulate_keystrokes(key);
        if drawn("explorer-folder-name", cx) {
            unblocked_shortcuts.push(key);
            // Cancel a leaked editor so both shortcuts are exercised in RED.
            cx.simulate_keystrokes("escape");
        }
        assert!(events.borrow().is_empty());
        assert_eq!(dir(&view, cx), root.0);
    }
    let children: Vec<_> = std::fs::read_dir(&root.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(children, [std::ffi::OsString::from("source")]);
    assert_eq!(
        std::fs::read_to_string(root.0.join("source/keep.txt")).unwrap(),
        "untouched"
    );
    assert!(
        !new_folder_offered && unblocked_shortcuts.is_empty(),
        "picking offered New Folder: {new_folder_offered}; unblocked edit shortcuts: {unblocked_shortcuts:?}"
    );
}

#[gpui_kit::test]
fn picking_hides_directory_action_button(cx: &mut TestAppContext) {
    let root = temp("pick-button");
    std::fs::create_dir_all(root.0.join("child")).unwrap();
    let (view, cx) = open_picking(cx, &root.0, Vec::new(), Vec::new());
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| {
        if drawn("explorer-row-actions-0", cx) {
            click("explorer-row-actions-0", cx);
        }
    });
    assert!(!drawn("explorer-row-actions-0", cx));
    assert_eq!(dir(&view, cx), root.0);
}

fn remote_picking(cx: &mut TestAppContext) -> (Entity<ExplorerView>, &mut VisualTestContext) {
    init(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        ExplorerView::remote(
            "test-machine".into(),
            "Remote".into(),
            Some("/srv".into()),
            window,
            cx,
        )
        .picking()
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.show(
            PathBuf::from("/srv"),
            Ok((
                vec![
                    gentle_core::explorer::Entry {
                        name: "project".into(),
                        is_dir: true,
                    },
                    gentle_core::explorer::Entry {
                        name: "z-other".into(),
                        is_dir: true,
                    },
                ],
                HashSet::new(),
            )),
            None,
            window,
            cx,
        );
    });
    cx.run_until_parked();
    (view, cx)
}

#[gpui_kit::test]
fn picking_rejects_remote_keyboard_menu(cx: &mut TestAppContext) {
    let (view, cx) = remote_picking(cx);
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| cx.simulate_keystrokes("shift-f10"));
    assert_eq!(dir(&view, cx), PathBuf::from("/srv"));
}

#[gpui_kit::test]
fn picking_rejects_remote_right_click_menu(cx: &mut TestAppContext) {
    let (view, cx) = remote_picking(cx);
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| right_click(row(1), cx));
    assert_eq!(dir(&view, cx), PathBuf::from("/srv"));
    assert_picking_selection(&events, PathBuf::from("/srv").join("project"), cx);
}

#[gpui_kit::test]
fn picking_hides_remote_directory_action_button(cx: &mut TestAppContext) {
    let (view, cx) = remote_picking(cx);
    let (events, _subscription) = picking_events(&view, cx);
    rejects_picking_menu(&events, cx, |cx| {
        if drawn("explorer-row-actions-0", cx) {
            click("explorer-row-actions-0", cx);
        }
    });
    assert!(!drawn("explorer-row-actions-0", cx));
}

/// Existing selection actions remain usable; files and terminals never open.
#[gpui_kit::test]
fn picking_keeps_navigation_pinning_and_selection_without_opening(cx: &mut TestAppContext) {
    let root = temp("pick-selection");
    std::fs::create_dir_all(root.0.join("child")).unwrap();
    std::fs::write(root.0.join("notes.txt"), "").unwrap();
    let (view, cx) = open_picking(cx, &root.0, Vec::new(), Vec::new());
    let (events, _subscription) = picking_events(&view, cx);
    cx.simulate_keystrokes("alt-enter down enter");
    assert!(events.borrow().is_empty());
    assert_eq!(dir(&view, cx), root.0);
    click("explorer-pick", cx);
    assert_eq!(events.take(), [("pick", root.0.clone())]);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "up cmd-enter"
    } else {
        "up ctrl-enter"
    });
    assert_eq!(events.take(), [("pick", root.0.join("child"))]);
    click("explorer-pin-current", cx);
    assert_eq!(events.take(), [("pins", PathBuf::new())]);
    assert!(drawn("explorer-pin-current-active", cx));
    assert!(drawn("explorer-pinned-0", cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("child"));
    assert!(events.borrow().is_empty());
}

/// Shift+F10 acts on the selected folder, even with a different recent
/// shortcut available. Both menu open actions emit the exact child path.
#[gpui_kit::test]
fn selected_folder_menu_opens_workspace_and_terminal_at_that_folder(cx: &mut TestAppContext) {
    let root = temp("menu-keyboard");
    project(&root.0);
    let elsewhere = temp("menu-recent");
    let (view, cx) = open_with(cx, root.0.clone(), vec![elsewhere.0.clone()]);
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_input("src");
    cx.run_until_parked();
    for (action, kind) in [
        ("explorer-menu-open-agent", "workspace"),
        ("explorer-menu-open-terminal", "terminal"),
    ] {
        cx.simulate_keystrokes("shift-f10");
        assert!(drawn("explorer-folder-menu", cx));
        assert!(events.borrow().is_empty());
        click(action, cx);
        assert_eq!(events.take(), [(kind, root.0.join("src"))]);
        assert_eq!(dir(&view, cx), root.0);
        assert!(!drawn("explorer-folder-menu", cx));
    }
}

/// A pointer menu first selects the row under the pointer, rather than
/// opening the previously selected row or the directory shown in the header.
#[gpui_kit::test]
fn right_click_folder_menu_uses_the_clicked_row(cx: &mut TestAppContext) {
    let root = temp("menu-pointer");
    std::fs::create_dir_all(root.0.join("a")).unwrap();
    std::fs::create_dir_all(root.0.join("b")).unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    let at = bounds(row(1), cx).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    assert!(drawn("explorer-folder-menu", cx));
    assert!(events.borrow().is_empty());
    click("explorer-menu-open-agent", cx);
    assert_eq!(events.take(), [("workspace", root.0.join("b"))]);
    assert_eq!(dir(&view, cx), root.0);
}

/// Pin/unpin in the selected folder's menu changes the shortcut shelf, not
/// the current directory. A pinned row is a real navigation shortcut.
#[gpui_kit::test]
fn selected_folder_menu_toggles_a_browsable_pin(cx: &mut TestAppContext) {
    let root = temp("menu-pin");
    project(&root.0);
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_input("src");
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-folder-menu", cx));
    click("explorer-menu-pin", cx);
    assert!(!drawn("explorer-folder-menu", cx));
    assert!(drawn("explorer-pinned-0", cx));
    assert!(!drawn("explorer-pinned-1", cx));
    assert!(!drawn("explorer-pin-current-active", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-menu-unpin", cx));
    click("explorer-menu-unpin", cx);
    assert!(!drawn("explorer-pinned-0", cx));
    cx.simulate_keystrokes("shift-f10");
    click("explorer-menu-pin", cx);
    click("explorer-pinned-0", cx);
    let expected = dunce::canonicalize(root.0.join("src")).unwrap();
    assert_eq!(dir(&view, cx), expected);
    assert!(drawn("explorer-pin-current-active", cx));
    assert_eq!(shown(&view, cx), ["main.rs"]);
    assert!(events.borrow().is_empty());
}

/// WSL is a local host-path shortcut, not a remote-machine namespace. Feed
/// the listing a distro would return, without starting WSL or touching a share.
#[gpui_kit::test]
fn wsl_folder_pin_keeps_its_host_target_and_configured_backend(cx: &mut TestAppContext) {
    init(cx);
    let backend = Backend::Wsl {
        distro: "Ubuntu-24.04".into(),
    };
    let root = PathBuf::from(backend.host_path("/home/devel"));
    let expected = backend.clone();
    let (view, cx) =
        cx.add_window_view(|window, cx| ExplorerView::empty(Vec::new(), backend, None, window, cx));
    view.update_in(cx, |this, window, cx| {
        this.show(
            root.clone(),
            Ok((
                vec![gentle_core::explorer::Entry {
                    name: "project".into(),
                    is_dir: true,
                }],
                HashSet::new(),
            )),
            None,
            window,
            cx,
        );
    });
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-folder-menu", cx));
    click("explorer-menu-pin", cx);
    assert!(drawn("explorer-pinned-0", cx));
    assert!(events.borrow().is_empty());
    // Pinned shortcuts are first in the shared keyboard shelf.
    cx.simulate_keystrokes("tab");
    assert_eq!(opens(&view, cx), [root.join("project")]);
    view.read_with(cx, |this, _| {
        assert_eq!(this.backend, expected);
        assert!(this.remote.is_none());
        assert_eq!(this.display_path(&root), PathBuf::from("/home/devel"));
    });
}

/// Remote paths have no durable namespace in workspace settings. They keep
/// their existing workspace action and must not acquire local pins/terminals.
#[gpui_kit::test]
fn remote_folder_menu_keeps_remote_opening_without_local_pins(cx: &mut TestAppContext) {
    init(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        ExplorerView::remote("test-machine".into(), "Remote".into(), None, window, cx)
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.show(
            PathBuf::from("/srv"),
            Ok((
                vec![gentle_core::explorer::Entry {
                    name: "project".into(),
                    is_dir: true,
                }],
                HashSet::new(),
            )),
            None,
            window,
            cx,
        );
    });
    let (events, _subscription) = opening_events(&view, cx);
    assert!(!drawn("explorer-pin-current", cx));
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-folder-menu", cx));
    assert!(!drawn("explorer-menu-pin", cx));
    assert!(!drawn("explorer-menu-unpin", cx));
    assert!(!drawn("explorer-menu-open-terminal", cx));
    click("explorer-menu-open-agent", cx);
    assert_eq!(
        events.take(),
        [("workspace", PathBuf::from("/srv").join("project"))]
    );
    cx.simulate_keystrokes("alt-enter");
    assert!(events.borrow().is_empty());
}

// T3: exercise the visible editor rather than future mutation methods. These
// selectors describe the toolbar/menu/editor controls the Sidebar requires.
fn folder_name(name: &str, cx: &mut VisualTestContext) {
    assert!(drawn("explorer-folder-name", cx));
    click("explorer-folder-name", cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    cx.simulate_keystrokes("backspace");
    cx.simulate_input(name);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

/// The toolbar creates in the displayed directory, not its selected child.
#[gpui_kit::test]
fn toolbar_new_folder_creates_in_the_current_directory(cx: &mut TestAppContext) {
    let root = temp("create-toolbar");
    std::fs::create_dir(root.0.join("selected")).unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    assert!(inside(
        bounds("explorer-new-folder", cx),
        bounds("explorer-input-row", cx)
    ));
    click("explorer-new-folder", cx);
    folder_name("created", cx);
    assert!(root.0.join("created").is_dir());
    assert!(!root.0.join("selected/created").exists());
    assert!(!drawn("explorer-folder-name", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    // The refreshed list selects the created folder, ready for Enter.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("created"));
}

/// New folder here in the menu means the selected folder, even though the
/// header still displays its parent and another row was initially selected.
#[gpui_kit::test]
fn context_new_folder_creates_inside_the_clicked_directory(cx: &mut TestAppContext) {
    let root = temp("create-menu");
    for name in ["a", "b"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    let at = bounds(row(1), cx).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    assert!(drawn("explorer-folder-menu", cx));
    click("explorer-menu-new-folder", cx);
    folder_name("created", cx);
    assert!(root.0.join("b/created").is_dir());
    assert!(!root.0.join("a/created").exists());
    assert!(!root.0.join("created").exists());
    assert!(!drawn("explorer-folder-name", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("b"));
    assert_eq!(shown(&view, cx), ["created/"]);
}

/// F2 renames exactly the selected folder, retaining its contents and its
/// browsable pin instead of leaving the shortcut pointing at the old path.
#[gpui_kit::test]
fn f2_renames_the_selected_folder_and_keeps_its_pin_browsable(cx: &mut TestAppContext) {
    let root = temp("rename-f2-pin");
    for name in ["a", "b"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    std::fs::write(root.0.join("b/keep.txt"), "original").unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_keystrokes("down shift-f10");
    click("explorer-menu-pin", cx);
    cx.simulate_keystrokes("f2");
    folder_name("renamed", cx);
    assert!(root.0.join("a").is_dir());
    assert!(!root.0.join("b").exists());
    assert_eq!(
        std::fs::read_to_string(root.0.join("renamed/keep.txt")).unwrap(),
        "original"
    );
    assert!(!drawn("explorer-folder-name", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    click("explorer-pinned-0", cx);
    let expected = dunce::canonicalize(root.0.join("renamed")).unwrap();
    assert_eq!(dir(&view, cx), expected);
    assert!(drawn("explorer-pin-current-active", cx));
    assert!(!drawn("explorer-pinned-1", cx));
    assert_eq!(shown(&view, cx), ["keep.txt"]);
    assert!(events.borrow().is_empty());
}

/// Renaming a directory link moves the link, not its independently pinned target.
#[cfg(any(unix, windows))]
#[gpui_kit::test]
fn renaming_a_directory_link_does_not_move_the_targets_pin(cx: &mut TestAppContext) {
    let root = temp("rename-link");
    let target = root.0.join("z-target");
    let link = root.0.join("a-link");
    std::fs::create_dir(&target).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    #[cfg(windows)]
    {
        let output = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
    }
    let (view, cx) = open(cx, root.0.clone());
    cx.simulate_keystrokes("down shift-f10");
    click("explorer-menu-pin", cx);
    cx.simulate_keystrokes("up f2");
    folder_name("renamed", cx);
    assert!(target.is_dir());
    assert!(!link.exists());
    assert!(root.0.join("renamed").is_dir());
    click("explorer-pinned-0", cx);
    let expected = dunce::canonicalize(target).unwrap();
    assert_eq!(dir(&view, cx), expected);
}

#[gpui_kit::test]
fn context_rename_uses_the_clicked_directory_not_the_previous_selection(cx: &mut TestAppContext) {
    let root = temp("rename-menu");
    for name in ["a", "b"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
        std::fs::write(root.0.join(name).join("keep.txt"), name).unwrap();
    }
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    let at = bounds(row(1), cx).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    assert!(drawn("explorer-folder-menu", cx));
    click("explorer-menu-rename", cx);
    folder_name("renamed", cx);
    assert_eq!(
        std::fs::read_to_string(root.0.join("a/keep.txt")).unwrap(),
        "a"
    );
    assert!(!root.0.join("b").exists());
    assert_eq!(
        std::fs::read_to_string(root.0.join("renamed/keep.txt")).unwrap(),
        "b"
    );
    assert!(!drawn("explorer-folder-name", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("renamed"));
}

#[gpui_kit::test]
fn backdrop_cannot_close_a_pending_folder_mutation(cx: &mut TestAppContext) {
    let root = temp("mutation-backdrop");
    std::fs::create_dir(root.0.join("source")).unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_keystrokes("f2");
    assert!(drawn("explorer-folder-name", cx));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    cx.simulate_input("renamed");
    cx.simulate_click(gpui_kit::point(px(1.), px(1.)), Modifiers::none());
    assert!(events.borrow().is_empty());
    assert!(drawn("explorer-folder-name", cx));
    // Dispatch the backdrop action in the same UI turn as submission: the
    // simulated click helper can otherwise run the background task first.
    view.update_in(cx, |this, window, cx| {
        this.submit_folder_edit(window, cx);
        this.dismiss_from_backdrop(cx);
    });
    assert!(events.borrow().is_empty());
    cx.run_until_parked();
    assert!(root.0.join("renamed").is_dir());
    assert!(!root.0.join("source").exists());
    assert!(events.borrow().is_empty());
}

/// Both operations must reject invalid names and existing files/directories.
/// Retry in the same still-visible input proves rejection did not dismiss it.
fn rejected_folder_names(rename: bool, cx: &mut TestAppContext) {
    let root = temp(if rename {
        "reject-rename"
    } else {
        "reject-create"
    });
    std::fs::create_dir(root.0.join("source")).unwrap();
    std::fs::write(root.0.join("source/keep.txt"), "source").unwrap();
    std::fs::create_dir(root.0.join("taken")).unwrap();
    std::fs::write(root.0.join("taken/keep.txt"), "destination").unwrap();
    std::fs::write(root.0.join("file.txt"), "file").unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    if rename {
        cx.simulate_keystrokes("f2");
    } else {
        cx.simulate_keystrokes("alt-n");
    }
    let mut names = vec!["", ".", "..", "bad/name", "bad\\name", "taken", "file.txt"];
    if cfg!(windows) {
        names.extend([
            "bad:name",
            "bad*name",
            "bad?name",
            "bad\"name",
            "bad<name",
            "bad>name",
            "bad|name",
        ]);
    }
    for name in names {
        folder_name(name, cx);
        assert!(
            drawn("explorer-folder-name", cx),
            "dismissed after {name:?}"
        );
        assert!(drawn("explorer-folder-error", cx), "no error for {name:?}");
        let mut children: Vec<_> = std::fs::read_dir(&root.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        children.sort();
        assert_eq!(
            children,
            ["file.txt", "source", "taken"],
            "changed by {name:?}"
        );
        assert_eq!(
            std::fs::read_to_string(root.0.join("source/keep.txt")).unwrap(),
            "source"
        );
        assert_eq!(
            std::fs::read_to_string(root.0.join("taken/keep.txt")).unwrap(),
            "destination"
        );
        assert_eq!(
            std::fs::read_to_string(root.0.join("file.txt")).unwrap(),
            "file"
        );
        assert_eq!(dir(&view, cx), root.0);
        assert!(events.borrow().is_empty());
    }
    folder_name("valid", cx);
    assert!(root.0.join("valid").is_dir());
    assert!(!drawn("explorer-folder-name", cx));
    assert!(!drawn("explorer-folder-error", cx));
    assert_eq!(root.0.join("source").exists(), !rename);
    if rename {
        assert_eq!(
            std::fs::read_to_string(root.0.join("valid/keep.txt")).unwrap(),
            "source"
        );
    }
    assert!(events.borrow().is_empty());
}

#[gpui_kit::test]
fn new_folder_rejects_invalid_names_and_collisions_without_dismissing(cx: &mut TestAppContext) {
    rejected_folder_names(false, cx);
}

#[gpui_kit::test]
fn rename_rejects_invalid_names_and_collisions_without_dismissing(cx: &mut TestAppContext) {
    rejected_folder_names(true, cx);
}

/// A remote listing deliberately shares a fixture's real local path. Any
/// accidental local mutation is observable without ever targeting user data.
#[gpui_kit::test]
fn remote_folders_never_offer_or_execute_local_mutations(cx: &mut TestAppContext) {
    let root = temp("remote-no-mutations");
    std::fs::create_dir(root.0.join("source")).unwrap();
    std::fs::write(root.0.join("source/keep.txt"), "untouched").unwrap();
    init(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        ExplorerView::remote("test-machine".into(), "Remote".into(), None, window, cx)
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.show(
            root.0.clone(),
            Ok((
                vec![gentle_core::explorer::Entry {
                    name: "source".into(),
                    is_dir: true,
                }],
                HashSet::new(),
            )),
            None,
            window,
            cx,
        );
    });
    let (events, _subscription) = opening_events(&view, cx);
    assert!(!drawn("explorer-new-folder", cx));
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-folder-menu", cx));
    assert!(!drawn("explorer-menu-new-folder", cx));
    assert!(!drawn("explorer-menu-rename", cx));
    cx.simulate_keystrokes("escape");
    for key in ["f2", "alt-n"] {
        cx.simulate_keystrokes(key);
        assert!(!drawn("explorer-folder-name", cx));
        assert!(events.borrow().is_empty());
    }
    let children: Vec<_> = std::fs::read_dir(&root.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(children, [std::ffi::OsString::from("source")]);
    assert_eq!(
        std::fs::read_to_string(root.0.join("source/keep.txt")).unwrap(),
        "untouched"
    );
    // Browse-only still includes the existing remote workspace action.
    cx.simulate_keystrokes("shift-f10");
    click("explorer-menu-open-agent", cx);
    assert_eq!(events.take(), [("workspace", root.0.join("source"))]);
}

/// S6: Escape unwinds the editor before the filter and picker.
#[gpui_kit::test]
fn escape_cancels_folder_edit_before_clearing_filter_or_closing(cx: &mut TestAppContext) {
    let root = temp("escape-editor");
    std::fs::create_dir(root.0.join("source")).unwrap();
    std::fs::write(root.0.join("source/keep.txt"), "untouched").unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    for key in ["alt-n", "f2"] {
        cx.simulate_input("so");
        cx.simulate_keystrokes(key);
        assert!(drawn("explorer-folder-name", cx));
        cx.simulate_input("cancelled");
        cx.simulate_keystrokes("escape");
        assert!(!drawn("explorer-folder-name", cx));
        assert!(drawn("explorer", cx));
        assert!(drawn("explorer-row-0", cx));
        assert!(events.borrow().is_empty());
        assert_eq!(dir(&view, cx), root.0);
        view.read_with(cx, |this, cx| {
            assert_eq!(this.filter.read(cx).value(), "so")
        });
        // Input reaches the filter again, not the cancelled editor.
        cx.simulate_input("u");
        view.read_with(cx, |this, cx| {
            assert_eq!(this.filter.read(cx).value(), "sou")
        });
        let children: Vec<_> = std::fs::read_dir(&root.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(children, [std::ffi::OsString::from("source")]);
        assert_eq!(
            std::fs::read_to_string(root.0.join("source/keep.txt")).unwrap(),
            "untouched"
        );
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |this, cx| assert_eq!(this.filter.read(cx).value(), ""));
        assert!(drawn("explorer", cx));
        assert!(events.borrow().is_empty());
        cx.simulate_keystrokes("escape");
        assert_eq!(events.take(), [("close", PathBuf::new())]);
    }
}

#[gpui_kit::test]
fn escape_closes_only_the_folder_context_menu(cx: &mut TestAppContext) {
    let root = temp("escape-menu");
    std::fs::create_dir(root.0.join("source")).unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_input("so");
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-folder-menu", cx));
    cx.simulate_keystrokes("escape");
    assert!(!drawn("explorer-folder-menu", cx));
    assert!(drawn("explorer", cx));
    assert!(drawn("explorer-row-0", cx));
    assert_eq!(dir(&view, cx), root.0);
    view.read_with(cx, |this, cx| {
        assert_eq!(this.filter.read(cx).value(), "so")
    });
    assert!(events.borrow().is_empty());
}

#[gpui_kit::test]
fn escape_closes_only_the_compact_shortcuts_drawer(cx: &mut TestAppContext) {
    let root = temp("escape-drawer");
    std::fs::create_dir(root.0.join("source")).unwrap();
    let elsewhere = temp("escape-drawer-recent");
    let (view, cx) = open_with(cx, root.0.clone(), vec![elsewhere.0.clone()]);
    let (events, _subscription) = opening_events(&view, cx);
    zoom(&view, 16., 560., cx);
    cx.simulate_input("so");
    cx.simulate_keystrokes("tab");
    assert!(drawn("explorer-shortcuts-drawer", cx));
    assert_eq!(opens(&view, cx), std::slice::from_ref(&elsewhere.0));
    assert_eq!(events.take(), [("workspace", elsewhere.0.clone())]);
    cx.simulate_keystrokes("escape");
    assert!(!drawn("explorer-shortcuts-drawer", cx));
    assert!(drawn("explorer", cx));
    assert!(drawn("explorer-row-0", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert_eq!(view.read_with(cx, |this, _| this.selected), 0);
    view.read_with(cx, |this, cx| {
        assert_eq!(this.filter.read(cx).value(), "so")
    });
    assert!(events.borrow().is_empty());
    assert_eq!(opens(&view, cx), [root.0.join("source")]);
}

#[gpui_kit::test]
fn folder_edit_draws_a_panel_scrim_over_the_still_drawn_listing(cx: &mut TestAppContext) {
    let root = temp("editor-scrim");
    std::fs::create_dir(root.0.join("source")).unwrap();
    let (_view, cx) = open(cx, root.0.clone());
    for key in ["alt-n", "f2"] {
        cx.simulate_keystrokes(key);
        assert!(drawn("explorer-folder-name", cx));
        assert!(drawn("explorer-row-0", cx));
        assert!(drawn("explorer-folder-scrim", cx));
        let panel = bounds("explorer", cx);
        let scrim = bounds("explorer-folder-scrim", cx);
        // The scrim fills the panel inside its 1px hairline border.
        assert!(inside(scrim, panel));
        assert!(scrim.size.width >= panel.size.width - px(2.));
        assert!(scrim.size.height >= panel.size.height - px(2.));
        assert!(inside(bounds("explorer-folder-name", cx), panel));
        cx.simulate_keystrokes("escape");
    }
}

/// S7: direct interaction already browses; the menu is for icon-led actions.
#[gpui_kit::test]
fn folder_menu_omits_browse_and_draws_an_icon_for_each_action(cx: &mut TestAppContext) {
    let root = temp("menu-icons");
    std::fs::create_dir(root.0.join("source")).unwrap();
    let (_view, cx) = open(cx, root.0.clone());
    cx.simulate_keystrokes("shift-f10");
    assert!(drawn("explorer-folder-menu", cx));
    assert!(!drawn("explorer-menu-browse", cx));
    for (action, icon) in [
        ("explorer-menu-open-agent", "explorer-menu-open-agent-icon"),
        (
            "explorer-menu-open-terminal",
            "explorer-menu-open-terminal-icon",
        ),
        ("explorer-menu-pin", "explorer-menu-pin-icon"),
        ("explorer-menu-new-folder", "explorer-menu-new-folder-icon"),
        ("explorer-menu-rename", "explorer-menu-rename-icon"),
    ] {
        assert!(drawn(action, cx));
        assert!(drawn(icon, cx), "missing icon for {action}");
    }
}

/// S8: horizontal focus changes neither browse nor displace the list cursor.
#[gpui_kit::test]
fn alt_arrows_move_between_recent_shortcuts_and_the_folder_selection(cx: &mut TestAppContext) {
    let root = temp("alt-focus");
    for name in ["a", "b", "recent"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    let recent = root.0.join("recent");
    let (view, cx) = open_with(cx, root.0.clone(), vec![recent.clone()]);
    cx.simulate_keystrokes("down");
    assert_eq!(opens(&view, cx), [root.0.join("b")]);
    cx.simulate_keystrokes("alt-left");
    assert!(drawn("explorer-recent-0", cx));
    assert_eq!(dir(&view, cx), root.0, "Alt+Left must not go to the parent");
    assert_eq!(opens(&view, cx), std::slice::from_ref(&recent));
    cx.simulate_keystrokes("alt-right");
    assert_eq!(
        dir(&view, cx),
        root.0,
        "Alt+Right must not browse the shortcut"
    );
    assert_eq!(opens(&view, cx), [root.0.join("b")]);
    cx.simulate_keystrokes("alt-left enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), recent);
}

#[gpui_kit::test]
fn shortcut_arrows_cross_pinned_and_recent_groups_and_enter_browses(cx: &mut TestAppContext) {
    let root = temp("shortcut-groups");
    for name in ["a", "b", "c", "d"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    let pinned_a = dunce::canonicalize(root.0.join("a")).unwrap();
    let pinned_b = dunce::canonicalize(root.0.join("b")).unwrap();
    let (view, cx) = open_with(cx, root.0.clone(), vec![root.0.join("c"), root.0.join("d")]);
    cx.simulate_keystrokes("shift-f10");
    click("explorer-menu-pin", cx);
    cx.simulate_keystrokes("down shift-f10");
    click("explorer-menu-pin", cx);
    cx.simulate_keystrokes("alt-left");
    assert!(drawn("explorer-pinned-0", cx));
    assert!(drawn("explorer-pinned-1", cx));
    assert!(drawn("explorer-recent-0", cx));
    assert!(drawn("explorer-recent-1", cx));
    assert_eq!(opens(&view, cx), std::slice::from_ref(&pinned_a));
    for folder in [pinned_b.clone(), root.0.join("c"), root.0.join("d")] {
        cx.simulate_keystrokes("down");
        assert_eq!(opens(&view, cx), [folder]);
        assert_eq!(dir(&view, cx), root.0);
    }
    for folder in [root.0.join("c"), pinned_b, pinned_a] {
        cx.simulate_keystrokes("up");
        assert_eq!(opens(&view, cx), [folder]);
        assert_eq!(dir(&view, cx), root.0);
    }
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    assert_eq!(dir(&view, cx), root.0.join("c"));
}

#[gpui_kit::test]
fn alt_arrows_are_ignored_while_a_folder_editor_is_open(cx: &mut TestAppContext) {
    let root = temp("editor-alt-focus");
    for name in ["a", "b", "recent"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    let (view, cx) = open_with(cx, root.0.clone(), vec![root.0.join("recent")]);
    cx.simulate_keystrokes("down");
    for editor in ["alt-n", "f2"] {
        cx.simulate_keystrokes(editor);
        for key in ["alt-left", "alt-right"] {
            cx.simulate_keystrokes(key);
            assert!(drawn("explorer-folder-name", cx));
            assert_eq!(dir(&view, cx), root.0);
            assert_eq!(opens(&view, cx), [root.0.join("b")]);
            view.read_with(cx, |this, _| assert!(!this.shortcuts_focused));
        }
        // Typing still reaches the editor, not the directory filter.
        cx.simulate_input("edited");
        view.read_with(cx, |this, cx| assert_eq!(this.filter.read(cx).value(), ""));
        cx.simulate_keystrokes("escape");
        assert!(!drawn("explorer-folder-name", cx));
        assert_eq!(opens(&view, cx), [root.0.join("b")]);
    }
}

/// S9: recent and pinned shortcuts use the same icon/title columns.
#[gpui_kit::test]
fn recent_shortcut_icons_and_titles_align_with_pinned_rows(cx: &mut TestAppContext) {
    let root = temp("recent-icons");
    for name in ["a", "b", "c"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    let (view, cx) = open_with(cx, root.0.clone(), vec![root.0.join("b"), root.0.join("c")]);
    cx.simulate_keystrokes("shift-f10");
    click("explorer-menu-pin", cx);
    for rem in [12.8, 16., 24.] {
        for width in [1920., 560.] {
            zoom(&view, rem, width, cx);
            if drawn("explorer-shortcuts-toggle", cx) {
                click("explorer-shortcuts-toggle", cx);
            }
            let pinned = bounds("explorer-pinned-0", cx);
            let icon = bounds("explorer-pinned-0-icon", cx);
            let title = bounds("explorer-pinned-0-title", cx);
            assert!(icon.size.width > px(0.) && icon.size.height > px(0.));
            assert!(inside(icon, pinned));
            assert!(inside(title, pinned));
            assert!(icon.right() <= title.left());
            for (row, recent_icon, recent_title) in [
                (
                    "explorer-recent-0",
                    "explorer-recent-0-icon",
                    "explorer-recent-0-title",
                ),
                (
                    "explorer-recent-1",
                    "explorer-recent-1-icon",
                    "explorer-recent-1-title",
                ),
            ] {
                let recent = bounds(row, cx);
                let recent_icon = bounds(recent_icon, cx);
                let recent_title = bounds(recent_title, cx);
                assert!(recent_icon.size.width > px(0.) && recent_icon.size.height > px(0.));
                assert!(inside(recent_icon, recent));
                assert!(inside(recent_title, recent));
                assert!(recent_icon.right() <= recent_title.left());
                assert_eq!(
                    recent_icon.left(),
                    icon.left(),
                    "icon at {rem} rem, {width} wide"
                );
                assert_eq!(
                    recent_title.left(),
                    title.left(),
                    "title at {rem} rem, {width} wide"
                );
            }
            if drawn("explorer-shortcuts-drawer", cx) {
                cx.simulate_keystrokes("escape");
            }
        }
    }
}

#[gpui_kit::test]
fn footer_groups_navigation_above_actions_and_keeps_escape_right_at_any_zoom(
    cx: &mut TestAppContext,
) {
    let root = temp("footer-two-rows");
    std::fs::create_dir(root.0.join("recent")).unwrap();
    let (view, cx) = open_with(cx, root.0.clone(), vec![root.0.join("recent")]);
    for (rem, width) in [
        (24., 1920.),
        (24., 800.),
        (16., 560.),
        (16., 1920.),
        (12.8, 1920.),
    ] {
        zoom(&view, rem, width, cx);
        let panel = bounds("explorer", cx);
        let navigation = bounds("explorer-hints-navigation", cx);
        let actions = bounds("explorer-hints-actions", cx);
        let close = bounds("explorer-close", cx);
        let at = format!("{rem} px rem, {width} px window");
        assert!(navigation.size.height > px(0.) && actions.size.height > px(0.));
        assert!(navigation.bottom() <= actions.top(), "rows overlap at {at}");
        assert!(inside(navigation, panel), "navigation clipped at {at}");
        assert!(inside(actions, panel), "actions clipped at {at}");
        assert!(
            inside(close, panel) && close.right() <= px(width),
            "Esc clipped at {at}"
        );
        assert!(
            close.right() >= navigation.right(),
            "Esc left of navigation at {at}"
        );
        assert!(
            close.right() >= actions.right(),
            "Esc left of actions at {at}"
        );
    }
}

/// At a wide layout every named shortcut belongs to its semantic row;
/// narrower layouts may drop secondary hints, but never Escape.
#[gpui_kit::test]
fn footer_places_navigation_keys_and_all_action_keys_in_their_rows(cx: &mut TestAppContext) {
    let root = temp("footer-hint-groups");
    std::fs::create_dir(root.0.join("recent")).unwrap();
    let (view, cx) = open_with(cx, root.0.clone(), vec![root.0.join("recent")]);
    zoom(&view, 16., 1920., cx);
    let navigation = bounds("explorer-hints-navigation", cx);
    let actions = bounds("explorer-hints-actions", cx);
    for key in [
        "explorer-hint-enter",
        "explorer-hint-parent",
        "explorer-hint-home",
        "explorer-hint-focus-panes",
    ] {
        assert!(
            inside(bounds(key, cx), navigation),
            "{key} outside navigation"
        );
    }
    for key in [
        "explorer-agent",
        "explorer-terminal",
        "explorer-hint-alt-n",
        "explorer-hint-alt-p",
        "explorer-hint-f2",
    ] {
        assert!(inside(bounds(key, cx), actions), "{key} outside actions");
    }
}

#[gpui_kit::test]
fn alt_p_toggles_the_selected_folder_pin_without_navigating_or_opening(cx: &mut TestAppContext) {
    let root = temp("alt-p-selected");
    for name in ["a", "b"] {
        std::fs::create_dir(root.0.join(name)).unwrap();
    }
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    cx.simulate_keystrokes("down alt-p");
    assert!(drawn("explorer-pinned-0", cx));
    assert!(!drawn("explorer-pinned-1", cx));
    assert!(!drawn("explorer-pin-current-active", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    // The shortcut targets the selected child, not the displayed parent or
    // the initially selected sibling. Probing emits only this explicit open.
    cx.simulate_keystrokes("alt-left");
    let pinned = dunce::canonicalize(root.0.join("b")).unwrap();
    assert_eq!(opens(&view, cx), std::slice::from_ref(&pinned));
    assert_eq!(events.take(), [("workspace", pinned)]);
    cx.simulate_keystrokes("alt-right alt-p");
    assert!(!drawn("explorer-pinned-0", cx));
    assert!(!drawn("explorer-pinned-header", cx));
    assert!(!drawn("explorer-pin-current-active", cx));
    assert_eq!(dir(&view, cx), root.0);
    assert!(events.borrow().is_empty());
    // Unpinning preserves the directory cursor as well.
    assert_eq!(opens(&view, cx), [root.0.join("b")]);
    assert_eq!(events.take(), [("workspace", root.0.join("b"))]);
}

#[gpui_kit::test]
fn alt_p_is_ignored_while_creating_or_renaming_a_folder(cx: &mut TestAppContext) {
    let root = temp("alt-p-editor");
    std::fs::create_dir(root.0.join("selected")).unwrap();
    let (view, cx) = open(cx, root.0.clone());
    let (events, _subscription) = opening_events(&view, cx);
    // Test both pin and unpin being suppressed without relying on Alt+P to
    // establish the precondition.
    for pinned in [false, true] {
        if pinned {
            cx.simulate_keystrokes("shift-f10");
            click("explorer-menu-pin", cx);
        }
        for editor in ["alt-n", "f2"] {
            cx.simulate_keystrokes(editor);
            assert!(drawn("explorer-folder-name", cx));
            cx.simulate_keystrokes("alt-p");
            assert!(drawn("explorer-folder-name", cx));
            assert_eq!(drawn("explorer-pinned-0", cx), pinned);
            assert!(!drawn("explorer-pin-current-active", cx));
            assert_eq!(dir(&view, cx), root.0);
            assert!(events.borrow().is_empty());
            cx.simulate_keystrokes("escape");
            assert!(!drawn("explorer-folder-name", cx));
            assert_eq!(drawn("explorer-pinned-0", cx), pinned);
            assert_eq!(opens(&view, cx), [root.0.join("selected")]);
            assert_eq!(events.take(), [("workspace", root.0.join("selected"))]);
        }
    }
}

#[gpui_kit::test]
fn alt_p_does_nothing_in_a_remote_explorer(cx: &mut TestAppContext) {
    let root = temp("alt-p-remote");
    std::fs::create_dir(root.0.join("selected")).unwrap();
    init(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        ExplorerView::remote("test-machine".into(), "Remote".into(), None, window, cx)
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.show(
            root.0.clone(),
            Ok((
                vec![gentle_core::explorer::Entry {
                    name: "selected".into(),
                    is_dir: true,
                }],
                HashSet::new(),
            )),
            None,
            window,
            cx,
        );
    });
    let (events, _subscription) = opening_events(&view, cx);
    for _ in 0..2 {
        cx.simulate_keystrokes("alt-p");
        assert!(!drawn("explorer-pinned-0", cx));
        assert!(!drawn("explorer-pinned-header", cx));
        assert!(!drawn("explorer-pin-current", cx));
        assert_eq!(dir(&view, cx), root.0);
        assert_eq!(shown(&view, cx), ["selected/"]);
        assert!(events.borrow().is_empty());
    }
    assert_eq!(opens(&view, cx), [root.0.join("selected")]);
    assert_eq!(events.take(), [("workspace", root.0.join("selected"))]);
}

/// How wide `text` draws in the crumbs' type at the window's zoom.
fn crumb_text_width(text: &str, cx: &mut VisualTestContext) -> Pixels {
    let text = text.to_string();
    cx.update(|window, _| {
        let size = rems(13. / 16.).to_pixels(window.rem_size());
        let run = window.text_style().to_run(text.len());
        window
            .text_system()
            .shape_line(text.into(), size, &[run], None)
            .width
    })
}

/// `explorer-crumb-{i}` for every depth a test path reaches, kept for the
/// whole run because `debug_bounds` looks selectors up by `&'static str`.
static CRUMB_SELECTORS: std::sync::LazyLock<Vec<String>> =
    std::sync::LazyLock::new(|| (0..64).map(|i| format!("explorer-crumb-{i}")).collect());

#[gpui_kit::test]
fn a_deep_path_shows_the_whole_current_folder_dropping_the_first_crumbs(cx: &mut TestAppContext) {
    let root = temp("deep");
    let mut deep = root.0.clone();
    for i in 0..8 {
        deep.push(format!("a-rather-long-folder-name-{i}"));
    }
    deep.push("the-current-folder");
    std::fs::create_dir_all(&deep).unwrap();
    // One crumb less than components on Windows: the drive prefix and the
    // root merge into a single `C:\` crumb.
    let last = gentle_core::explorer::local_crumbs(&deep).len() - 1;
    let current: &'static str = Box::leak(format!("explorer-crumb-{last}").into_boxed_str());
    let (view, cx) = open(cx, deep);

    for (rem, width) in [(12.8, 1920.), (16., 1920.), (24., 1920.), (24., 800.)] {
        zoom(&view, rem, width, cx);
        let crumbs = bounds("explorer-crumbs", cx);
        let shown = bounds(current, cx);
        let at = format!("{rem} px rem, {width} px window");
        assert!(inside(shown, crumbs), "current folder clipped at {at}");
        assert!(
            shown.right() <= bounds("explorer-open-agent", cx).left(),
            "current folder under the button at {at}"
        );
        assert!(
            shown.size.width >= crumb_text_width("the-current-folder", cx),
            "current folder truncated at {at}"
        );
        // The earliest crumbs are the ones that give way.
        assert!(
            !inside(bounds("explorer-crumb-0", cx), crumbs),
            "first crumb still shown at {at}"
        );
        // ...without leaving room empty: the first crumb still showing sits
        // at the left edge, cut or after its chevron, not further in.
        let first_shown = CRUMB_SELECTORS[..last]
            .iter()
            .map(|selector| bounds(selector, cx))
            .find(|b| b.right() > crumbs.left())
            .expect("a crumb before the current one shows");
        assert!(
            first_shown.left() <= crumbs.left() + px(1.5 * rem),
            "empty room before the crumbs at {at}"
        );
    }
}

#[gpui_kit::test]
fn the_footer_keeps_close_in_the_panel_at_any_zoom(cx: &mut TestAppContext) {
    let root = temp("footer");
    let (view, cx) = open(cx, root.0.clone());

    for (rem, width) in [
        (24., 1920.),
        (24., 800.),
        (16., 560.),
        (16., 1920.),
        (12.8, 1920.),
    ] {
        zoom(&view, rem, width, cx);
        let at = format!("{rem} px rem, {width} px window");
        let panel = bounds("explorer", cx);
        let close = bounds("explorer-close", cx);
        assert!(
            inside(close, panel) && close.right() <= px(width),
            "esc close clipped at {at}"
        );
        // Every other hint shows whole or not at all (dropped off the row).
        let hints = bounds("explorer-hints", cx);
        for key in ["explorer-agent", "explorer-terminal"] {
            let key_bounds = bounds(key, cx);
            assert!(
                inside(key_bounds, hints) || key_bounds.top() >= hints.bottom(),
                "{key} cut at {at}"
            );
        }
    }
}

/// With agents in a WSL distro the header gains the button that crosses
/// trees (the distro's from here, Windows' once in the distro, as on
/// Windows it starts there); the path yields to it, never Open here.
#[gpui_kit::test]
fn the_tree_switch_keeps_open_here_in_the_panel_at_any_zoom(cx: &mut TestAppContext) {
    let root = temp("distro");
    let (view, cx) = open_on(
        cx,
        root.0.clone(),
        Vec::new(),
        Backend::Wsl {
            distro: "Ubuntu-24.04".into(),
        },
    );

    for (rem, width) in [(24., 1920.), (24., 800.), (16., 560.), (12.8, 1920.)] {
        zoom(&view, rem, width, cx);
        let at = format!("{rem} px rem, {width} px window");
        let panel = bounds("explorer", cx);
        let switch = bounds("explorer-switch", cx);
        let open = bounds("explorer-open-agent", cx);
        assert!(inside(switch, panel), "tree switch clipped at {at}");
        assert!(
            inside(open, panel) && switch.right() <= open.left(),
            "Open here clipped at {at}"
        );
        assert!(bounds("explorer-crumbs", cx).right() <= switch.left());
    }
}
