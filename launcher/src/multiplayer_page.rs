//! The selected instance's server list on Home (`horizon_launcher::server_list`, the game's own
//! `servers.dat`): each server with the picture the game last saw, Join (the game starts straight
//! into it), Remove after a confirmation, and a line to add one. The official server is put on top
//! once, as the game does, at the address links.json gives (`server_list::add_official`).
use super::*;
use gpui::{Image, ImageFormat};
use horizon_launcher::server_list::{self, Server};
use servers_page::Field;
use std::path::PathBuf;
use std::sync::Arc;

/// servers.dat has two writers: a foreground edit and the background read's `add_official`.
/// One lock around each read-modify-write, so neither can lose the other's write. The guard
/// protects no data of its own, so a poisoned lock (a panic while it was held) still
/// serializes: take it instead of panicking.
static SERVER_LIST_IO: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The lock, even poisoned: what it serializes carries no state the poison could corrupt.
fn server_list_io() -> std::sync::MutexGuard<'static, ()> {
    SERVER_LIST_IO.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub(super) struct Multiplayer {
    /// Switching away and back creates a different state, even for the same game folder.
    identity: Arc<()>,
    /// Bumped by every invalidation: a read that started before it carries an old snapshot.
    generation: u64,
    /// The game folder the list is of, and the list as last read with each picture decoded:
    /// kept on screen while it is read again, so the page doesn't jump.
    home: Option<PathBuf>,
    list: Vec<(Server, Option<Arc<Image>>)>,
    fresh: bool,
    reading: bool,
    adding: bool,
    pub(super) confirm_remove: Option<usize>,
    error: Option<String>,
}

impl Multiplayer {
    /// Read again on the next frame: the game may have changed its list. Bumping the
    /// generation discards a read still in flight: what it carries is older than the change.
    pub(super) fn stale(&mut self) {
        self.fresh = false;
        self.generation += 1;
    }

    /// A background read lands only on the state that asked for it, each picture built once.
    /// A change that landed while it read (a newer generation) discards it: the next frame
    /// reads again, so an edit made during the read is never lost.
    fn finish_read(&mut self, identity: &Arc<()>, generation: u64, servers: Vec<Server>) {
        if !self.reading || !Arc::ptr_eq(&self.identity, identity) {
            return;
        }
        self.reading = false;
        if generation != self.generation {
            return;
        }
        self.list = servers
            .into_iter()
            .map(|s| {
                let icon = s
                    .icon
                    .clone()
                    .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                (s, icon)
            })
            .collect();
        self.fresh = true;
    }
}

impl Launcher {
    /// Reads the selected instance's server list in the background when it is missing or of
    /// another instance: servers.dat grows with every server the game saves, so it no longer
    /// reads while drawing (upstream horizon #20354).
    fn load_servers(&mut self, home: PathBuf, cx: &mut Context<Self>) {
        if self.multiplayer.home.as_ref() != Some(&home) {
            self.multiplayer = Multiplayer {
                home: Some(home.clone()),
                ..Multiplayer::default()
            };
        }
        if self.multiplayer.fresh || self.multiplayer.reading {
            return;
        }
        let identity = self.multiplayer.identity.clone();
        let generation = self.multiplayer.generation;
        self.multiplayer.reading = true;
        let read = home.clone();
        let official = self.links.official_server.clone();
        let previous = self.links.official_server_previous.clone();
        let task = cx.background_executor().spawn(async move {
            // No .await while the lock is held, so the guard never crosses a suspension point
            // and this future stays Send. Foreground edits take the same lock: a background
            // add_official and an edit can't lose each other's write.
            let _guard = server_list_io();
            // A list that can't be read is the game's to report: the page shows it empty.
            let _ = server_list::add_official(&read, &official, &previous);
            server_list::List::load(&read).servers()
        });
        cx.spawn(async move |this, cx| {
            let servers = task.await;
            let _ = this.update(cx, |this, cx| {
                this.multiplayer.finish_read(&identity, generation, servers);
                cx.notify();
            });
        })
        .detach();
    }

    fn edit_servers(&mut self, edit: impl FnOnce(&mut server_list::List) -> Result<(), String>) {
        let Some(home) = self.multiplayer.home.clone() else {
            return;
        };
        self.multiplayer.error = {
            // The background read's add_official takes the same lock: neither this edit nor
            // that read-modify-write can lose the other's write.
            let _guard = server_list_io();
            server_list::List::load_for_edit(&home)
                .and_then(|mut list| edit(&mut list).and_then(|()| list.save(&home)))
                .err()
        };
        self.multiplayer.confirm_remove = None;
        self.multiplayer.stale();
    }

    /// Enter in the address field, or Add.
    pub(super) fn add_server(&mut self) {
        let name = self.servers.value(Field::ServerName).to_string();
        let address = self.servers.value(Field::ServerAddress).to_string();
        self.edit_servers(|list| list.add(&name, &address));
        if self.multiplayer.error.is_none() {
            self.servers.text(Field::ServerName).set(String::new());
            self.servers.text(Field::ServerAddress).set(String::new());
            self.multiplayer.adding = false;
        }
    }

    /// How many servers the selected instance's list has; None while it is read.
    pub(super) fn servers_count(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let home = self.selected_instance()?.home.clone();
        self.load_servers(home, cx);
        self.multiplayer
            .fresh
            .then_some(self.multiplayer.list.len())
    }

    /// Home's Multiplayer tab, for the selected instance: its button (beside the tabs) and its
    /// list.
    pub(super) fn multiplayer_section(&mut self, cx: &mut Context<Self>) -> Option<(Div, Div)> {
        let t = self.theme;
        let home = self.selected_instance()?.home.clone();
        self.load_servers(home, cx);
        let actions = div().child(tab_action("server-add", "add server", &t).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.multiplayer.adding = !this.multiplayer.adding;
                this.multiplayer.error = None;
                if this.multiplayer.adding {
                    this.servers.focus_soon = Some(Field::ServerAddress);
                }
                cx.notify();
            }),
        ));
        let mut section = div().flex().flex_col().gap(px(8.));
        if let Some(e) = self.multiplayer.error.clone() {
            section = section.child(notice(e, &t));
        }
        if self.multiplayer.adding {
            section = section.child(
                plate(&t)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(10.))
                    .child(self.field(Field::ServerName, tr("Minecraft Server"), 220., cx))
                    .child(self.field(Field::ServerAddress, "play.example.com", 300., cx))
                    .child(button("server-save", "add", Kind::Secondary, &t).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.add_server();
                            cx.notify();
                        }),
                    )),
            );
        }
        let list = self.multiplayer.list.clone();
        if list.is_empty() && !self.multiplayer.adding {
            section = section.child(text(theme::CAPTION).text_color(t.muted).child(tr(
                "no servers yet: add one here or in the game's multiplayer screen.",
            )));
        }
        for (i, (server, icon)) in list.into_iter().enumerate() {
            section = section.child(self.server_row(i, server, icon, cx));
        }
        Some((actions, section))
    }

    fn server_row(
        &mut self,
        i: usize,
        server: Server,
        icon: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let picture = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(48.))
            .border_2()
            .border_color(t.outline)
            .bg(t.well);
        let picture = match icon {
            Some(image) => picture.child(gpui::img(image).size(px(44.))),
            None => picture.child(blocks::icon("server", 22., t.muted)),
        };
        let mut actions = div().flex().items_center().gap(px(6.));
        if self.multiplayer.confirm_remove == Some(i) {
            actions = actions
                .child(
                    text(theme::CAPTION)
                        .text_color(t.danger)
                        .child(tr("remove it from the list?")),
                )
                .child(
                    button(
                        SharedString::from(format!("server-keep-{i}")),
                        "keep",
                        Kind::Ghost,
                        &t,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.multiplayer.confirm_remove = None;
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        SharedString::from(format!("server-remove-{i}")),
                        "remove",
                        Kind::Secondary,
                        &t,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.edit_servers(|list| list.remove(i).map(|_| ()));
                            cx.notify();
                        },
                    )),
                );
        } else {
            let ip = server.ip.clone();
            let busy = !self.can_join_selected();
            let join = button(
                SharedString::from(format!("server-join-{i}")),
                "join",
                Kind::Secondary,
                &t,
            );
            let join = if busy { disabled(join) } else { join };
            actions = actions
                .child(
                    join.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.quick_play("--server", ip.clone());
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        SharedString::from(format!("server-delete-{i}")),
                        "remove",
                        Kind::Ghost,
                        &t,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.multiplayer.confirm_remove = Some(i);
                            cx.notify();
                        },
                    )),
                );
        }
        plate(&t)
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(14.))
            .py(px(10.))
            .child(picture)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        blocks::pixel(theme::chrome(15.), FontWeight::MEDIUM)
                            .text_color(t.ink)
                            .truncate()
                            .child(server.name.clone()),
                    )
                    .child(
                        text(theme::CAPTION)
                            .text_color(t.muted)
                            .truncate()
                            .child(server.ip.clone()),
                    ),
            )
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change that lands while a read is in flight is never lost: the old snapshot is
    /// discarded and the next frame reads again (QA1's p153 race).
    #[test]
    fn a_change_during_a_read_discards_the_old_snapshot_and_reads_again() {
        let mut state = Multiplayer {
            reading: true,
            fresh: true,
            ..Multiplayer::default()
        };
        let identity = state.identity.clone();
        let generation = state.generation;
        state.stale();
        state.finish_read(&identity, generation, Vec::new());
        assert!(!state.fresh, "the stale snapshot is discarded");
        assert!(!state.reading, "the next frame reads again");
        let generation = state.generation;
        state.reading = true;
        state.finish_read(&identity, generation, Vec::new());
        assert!(state.fresh, "the follow-up read settles the page");
        assert!(!state.reading);
    }
}
