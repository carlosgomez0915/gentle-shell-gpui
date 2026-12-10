//! Selected-folder actions using the same popup component as workspace menus.

use super::*;
use crate::shared::language;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

pub(super) struct FolderMenu {
    view: Entity<PopupMenu>,
    position: Point<Pixels>,
    _subscription: Subscription,
}

#[derive(Clone, Copy)]
enum FolderAction {
    Agent,
    Terminal,
    Pin,
    NewFolder,
    Rename,
}

impl ExplorerView {
    /// Anchor keyboard actions to the selected row, not the last pointer.
    pub(super) fn track_menu_anchor(&self) -> impl IntoElement + use<> {
        let position = self.menu_anchor.clone();
        canvas(
            move |bounds, _, _| position.set(point(bounds.left(), bounds.bottom())),
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    pub(super) fn close_folder_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.filter.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn open_folder_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Picking only chooses a folder; workspace actions do not belong here.
        if self.pick {
            return;
        }
        // A file must not silently offer actions on its parent directory.
        if !self.shortcuts_focused && self.selected_entry().is_some_and(|entry| !entry.is_dir) {
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        let remote = self.remote.is_some();
        let renameable = target.parent().is_some() && target.file_name().is_some();
        let pinned = self.is_pinned(&target);
        let weak = cx.entity().downgrade();
        let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
            let mut menu = menu.min_w(rems(220. / 16.).to_pixels(window.rem_size()));
            for (id, key, action, icon) in [
                (
                    "explorer-menu-open-agent",
                    "explorer.open_here",
                    FolderAction::Agent,
                    IconName::Bot,
                ),
                (
                    "explorer-menu-open-terminal",
                    "explorer.open_terminal_here",
                    FolderAction::Terminal,
                    IconName::Terminal,
                ),
                (
                    if pinned {
                        "explorer-menu-unpin"
                    } else {
                        "explorer-menu-pin"
                    },
                    if pinned {
                        "explorer.unpin_folder"
                    } else {
                        "explorer.pin_folder"
                    },
                    FolderAction::Pin,
                    if pinned {
                        IconName::PinOff
                    } else {
                        IconName::Pin
                    },
                ),
                (
                    "explorer-menu-new-folder",
                    "explorer.new_folder_here",
                    FolderAction::NewFolder,
                    IconName::FolderPlus,
                ),
                (
                    "explorer-menu-rename",
                    "explorer.rename_folder",
                    FolderAction::Rename,
                    IconName::Pencil,
                ),
            ] {
                if (remote
                    && matches!(
                        action,
                        FolderAction::Terminal
                            | FolderAction::Pin
                            | FolderAction::NewFolder
                            | FolderAction::Rename
                    ))
                    || (!renameable && matches!(action, FolderAction::Rename))
                {
                    continue;
                }
                let label = language::text(cx, key);
                let weak = weak.clone();
                let target = target.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex()
                            .debug_selector(move || id.into())
                            .w_full()
                            .gap_2()
                            .child(
                                div()
                                    .debug_selector(move || format!("{id}-icon"))
                                    .flex_none()
                                    .child(Icon::new(icon).small().text_color(ui::muted())),
                            )
                            .child(label.clone())
                    })
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.close_folder_menu(window, cx);
                            match action {
                                FolderAction::Agent => {
                                    cx.emit(ExplorerEvent::OpenAgent(target.clone()))
                                }
                                FolderAction::Terminal => {
                                    cx.emit(ExplorerEvent::OpenTerminal(target.clone()))
                                }
                                FolderAction::Pin => this.toggle_pin(target.clone(), cx),
                                FolderAction::NewFolder => {
                                    this.edit_folder(target.clone(), false, window, cx)
                                }
                                FolderAction::Rename => {
                                    this.edit_folder(target.clone(), true, window, cx)
                                }
                            }
                        });
                    }),
                );
            }
            menu
        });
        menu.focus_handle(cx).focus(window, cx);
        let subscription =
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
                this.close_folder_menu(window, cx)
            });
        self.menu = Some(FolderMenu {
            view: menu,
            position,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn render_folder_menu(&self) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .id("explorer-folder-menu")
                            .debug_selector(|| "explorer-folder-menu".into())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(menu.view.clone()),
                    ),
            )
            .into_any_element(),
        )
    }
}
