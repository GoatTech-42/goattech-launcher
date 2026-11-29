//! The selected instance's resource packs and shader packs on Home (`horizon_launcher::packs`):
//! each turned on or off with one click, Remove (to the trash, after a confirmation), and
//! Add (a file picker) or a .zip or .hshader dropped anywhere on the section.
use super::*;
use gpui::{ExternalPaths, Image, ImageFormat};
use horizon_launcher::packs::{self, Kind as PackKind, Pack};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Packs {
    /// Switching away and back creates a different state, even for the same game folder.
    identity: Arc<()>,
    /// Bumped by every invalidation: a read that started before it carries an old snapshot.
    generation: u64,
    home: Option<PathBuf>,
    resource: Vec<(Pack, Option<Arc<Image>>)>,
    shader: Vec<Pack>,
    fresh: bool,
    reading: bool,
    /// The pack waiting for its removal to be confirmed: its kind and file.
    pub(super) confirm_remove: Option<(PackKind, String)>,
    /// What the last action did, or why it failed.
    note: Option<Result<String, String>>,
}

impl Packs {
    /// A picker result belongs to its original folder, not a newly selected instance.
    fn finish_add(&mut self, home: &std::path::Path, result: Result<String, String>) {
        if self.home.as_deref() == Some(home) {
            self.note = Some(result);
            self.confirm_remove = None;
            self.stale();
        }
    }

    pub(super) fn stale(&mut self) {
        self.fresh = false;
        self.generation += 1;
    }

    /// A background read lands only on the state that asked for it, each picture built once.
    /// A change that landed while it read (a newer generation) discards it: the next frame
    /// reads again, so an action taken during the read is never lost.
    fn finish_read(
        &mut self,
        identity: &Arc<()>,
        generation: u64,
        resource: Vec<Pack>,
        shader: Vec<Pack>,
    ) {
        if !self.reading || !Arc::ptr_eq(&self.identity, identity) {
            return;
        }
        self.reading = false;
        if generation != self.generation {
            return;
        }
        self.resource = resource
            .into_iter()
            .map(|p| {
                let icon = p
                    .icon
                    .clone()
                    .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                (p, icon)
            })
            .collect();
        self.shader = shader;
        self.fresh = true;
    }
}

/// Stop at the first failure, but report the packs already copied to the original folder.
fn add_pack_files(
    home: &std::path::Path,
    files: &[PathBuf],
    mut add: impl FnMut(&std::path::Path, &std::path::Path) -> Result<String, String>,
) -> Result<String, String> {
    let mut added = Vec::new();
    for file in files {
        match add(home, file) {
            Ok(title) => added.push(title),
            Err(error) => {
                return Err(format!(
                    "Pack import into {} stopped at {}: {}. Added before it stopped: {}.",
                    home.display(),
                    file.display(),
                    error,
                    if added.is_empty() {
                        "none".into()
                    } else {
                        added.join(", ")
                    },
                ));
            }
        }
    }
    Ok(format!(
        "Added {} to {}. Turn them on in that instance's Packs tab.",
        added.join(", "),
        home.display(),
    ))
}

impl Launcher {
    /// Reads the selected instance's pack lists in the background when they are missing or of
    /// another instance: each pack's icon.png is read and re-encoded, so they no longer read
    /// while drawing (upstream horizon #20354).
    fn load_packs_list(&mut self, home: PathBuf, cx: &mut Context<Self>) {
        if self.game_packs.home.as_ref() != Some(&home) {
            self.game_packs = Packs {
                home: Some(home.clone()),
                ..Packs::default()
            };
        }
        if self.game_packs.fresh || self.game_packs.reading {
            return;
        }
        let identity = self.game_packs.identity.clone();
        let generation = self.game_packs.generation;
        self.game_packs.reading = true;
        let read = home.clone();
        let task = cx.background_executor().spawn(async move {
            let resource = packs::list(&read, PackKind::Resource);
            let shader = packs::list(&read, PackKind::Shader);
            (resource, shader)
        });
        cx.spawn(async move |this, cx| {
            let (resource, shader) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.game_packs
                    .finish_read(&identity, generation, resource, shader);
                cx.notify();
            });
        })
        .detach();
    }

    fn pack_action(&mut self, act: impl FnOnce(&std::path::Path) -> Result<String, String>) {
        let Some(home) = self.game_packs.home.clone() else {
            return;
        };
        self.game_packs.note = Some(act(&home));
        self.game_packs.confirm_remove = None;
        self.game_packs.stale();
    }

    /// Copies dropped files into the displayed instance's pack folders.
    fn add_packs(&mut self, files: Vec<PathBuf>) {
        let Some(home) = self.game_packs.home.clone() else {
            return;
        };
        self.add_packs_to(home, files);
    }

    /// Picked files retain the destination chosen before the picker opened.
    fn add_packs_to(&mut self, home: PathBuf, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let result = add_pack_files(&home, &files, |home, file| {
            packs::add(home, file).map(|pack| pack.title)
        });
        self.importing.pack_note(result.clone());
        self.game_packs.finish_add(&home, result);
    }

    fn choose_packs(&mut self, cx: &mut Context<Self>) {
        let Some(home) = self.game_packs.home.clone() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("add").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| {
                    this.add_packs_to(home, paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// How many resource and shader packs the selected instance has; None while they are read.
    pub(super) fn packs_count(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let home = self.selected_instance()?.home.clone();
        self.load_packs_list(home, cx);
        self.game_packs
            .fresh
            .then_some(self.game_packs.resource.len() + self.game_packs.shader.len())
    }

    /// Home's Packs tab, for the selected instance: its buttons (beside the tabs) and its list.
    pub(super) fn packs_section(&mut self, cx: &mut Context<Self>) -> Option<(Div, Stateful<Div>)> {
        let t = self.theme;
        let home = self.selected_instance()?.home.clone();
        self.load_packs_list(home.clone(), cx);
        let actions = div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(
                tab_action("packs-add", "add pack…", &t).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.choose_packs(cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                tab_action("packs-folder", "open folder", &t).on_click(move |_, _, cx| {
                    let dir = home.join(PackKind::Resource.folder());
                    let _ = std::fs::create_dir_all(&dir);
                    cx.open_with_system(&dir);
                }),
            );
        let mut section = div()
            .id("packs")
            .flex()
            .flex_col()
            .gap(px(theme::chrome(8.)))
            // The drop outline sits just outside the rows, which line up with the other sections.
            .p(px(2.))
            .mx(px(-4.))
            .border_2()
            .border_color(gpui::transparent_black())
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(t.accent).bg(t.well))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_packs(paths.paths().to_vec());
                // Not the window's import as well.
                cx.stop_propagation();
                cx.notify();
            }));
        match &self.game_packs.note {
            Some(Ok(m)) => section = section.child(quiet_note(m.clone(), &t)),
            Some(Err(e)) => section = section.child(notice(e.clone(), &t)),
            None => {}
        }
        if self.client.is_some() {
            section = section.child(quiet_note(
                tr("the game is running: change packs in its own menus, or here once it is closed."),
                &t,
            ));
        }
        let resource = self.game_packs.resource.clone();
        // Each group's title and its empty line share a plate, like the rows below them.
        let mut head = plate(&t)
            .flex()
            .flex_col()
            .gap(px(theme::chrome(4.)))
            .px(px(theme::chrome(12.)))
            .py(px(theme::chrome(8.)))
            .mt(px(theme::chrome(4.)))
            .child(micro(tr("resource packs")).text_color(t.muted));
        if resource.is_empty() {
            head = head.child(text(theme::CAPTION).text_color(t.muted).child(tr(
                "none yet: drop a .zip here, or find some on the mods page.",
            )));
        }
        section = section.child(head);
        for (i, (pack, icon)) in resource.into_iter().enumerate() {
            section = section.child(self.pack_row(i, pack, icon, cx));
        }
        let shader = self.game_packs.shader.clone();
        let mut head = plate(&t)
            .flex()
            .flex_col()
            .gap(px(theme::chrome(4.)))
            .px(px(theme::chrome(12.)))
            .py(px(theme::chrome(8.)))
            .mt(px(theme::chrome(8.)))
            .child(micro(tr("shader packs")).text_color(t.muted));
        if shader.is_empty() {
            head = head.child(
                text(theme::CAPTION)
                    .text_color(t.muted)
                    .child(tr("none yet: drop a .hshader or a shader pack .zip here.")),
            );
        }
        section = section.child(head);
        for (i, pack) in shader.into_iter().enumerate() {
            section = section.child(self.pack_row(i, pack, None, cx));
        }
        Some((actions, section))
    }

    fn pack_row(
        &mut self,
        i: usize,
        pack: Pack,
        icon: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let id = |what: &str| {
            SharedString::from(format!("pack-{what}-{:?}-{i}", pack.kind).to_lowercase())
        };
        let picture = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(40.))
            .border_2()
            .border_color(t.outline)
            .bg(t.well);
        let picture = match icon {
            Some(image) => picture.child(gpui::img(image).size(px(36.))),
            None => picture.child(blocks::icon(
                if pack.kind == PackKind::Shader {
                    "zap"
                } else {
                    "package"
                },
                18.,
                t.muted,
            )),
        };
        let running = self.client.is_some();
        let mut actions = div().flex().items_center().gap(px(theme::chrome(6.)));
        let key = (pack.kind, pack.file.clone());
        if self.game_packs.confirm_remove.as_ref() == Some(&key) {
            let gone = pack.clone();
            actions =
                actions
                    .child(
                        text(theme::CAPTION)
                            .text_color(t.danger)
                            .child(tr("move it to the trash?")),
                    )
                    .child(scaled_button(id("keep"), "keep", Kind::Ghost, &t).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.game_packs.confirm_remove = None;
                            cx.notify();
                        }),
                    ))
                    .child(
                        scaled_button(id("trash"), "move to trash", Kind::Secondary, &t).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let gone = gone.clone();
                                this.pack_action(move |home| {
                                    packs::remove(home, &gone).map(|()| {
                                        trf("{name} moved to the trash.", &[("name", &gone.title)])
                                    })
                                });
                                cx.notify();
                            }),
                        ),
                    );
        } else {
            let toggle = scaled_switch(id("toggle"), pack.enabled, &t);
            let flip = pack.clone();
            let toggle = if running {
                disabled(toggle)
            } else {
                toggle.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let flip = flip.clone();
                    this.pack_action(move |home| {
                        packs::set_enabled(home, &flip, !flip.enabled).map(|()| {
                            match flip.enabled {
                                true => trf("{name} is off.", &[("name", &flip.title)]),
                                false => trf("{name} is on.", &[("name", &flip.title)]),
                            }
                        })
                    });
                    cx.notify();
                }))
            };
            let remove = scaled_button(id("remove"), "remove", Kind::Ghost, &t);
            let remove = if running {
                disabled(remove)
            } else {
                remove.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.game_packs.confirm_remove = Some(key.clone());
                    cx.notify();
                }))
            };
            actions = actions.child(toggle).child(remove);
        }
        let facts = match pack.description.is_empty() {
            true => pack.file.clone(),
            false if pack.title == pack.file => pack.description.clone(),
            false => format!("{} · {}", pack.description, pack.file),
        };
        plate(&t)
            .flex()
            .items_center()
            .gap(px(theme::chrome(14.)))
            .px(px(theme::chrome(14.)))
            .py(px(theme::chrome(8.)))
            .child(picture)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        blocks::pixel(theme::chrome(14.), FontWeight::MEDIUM)
                            .text_color(if pack.enabled { t.ink } else { t.muted })
                            .truncate()
                            .child(pack.title.clone()),
                    )
                    .child(
                        text(theme::CAPTION)
                            .text_color(t.muted)
                            .truncate()
                            .child(facts),
                    ),
            )
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_report_keeps_original_destination_and_partial_success() {
        let home = std::path::Path::new("original-instance");
        let files = vec!["good.zip".into(), "bad.zip".into(), "unreached.zip".into()];
        let mut calls = 0;
        let result = add_pack_files(home, &files, |target, _| {
            assert_eq!(target, home);
            calls += 1;
            if calls == 1 {
                Ok("Good pack".into())
            } else {
                Err("invalid pack".into())
            }
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        for detail in ["original-instance", "bad.zip", "Good pack", "invalid pack"] {
            assert!(result.contains(detail));
        }
        let success = add_pack_files(home, &files[..1], |_, _| Ok("Good pack".into())).unwrap();
        assert!(success.contains("original-instance"));
        assert!(success.contains("Good pack"));
        let failure = add_pack_files(home, &files[..1], |_, _| Err("invalid".into())).unwrap_err();
        assert!(failure.contains("none"));
    }

    #[test]
    fn add_result_refreshes_only_its_original_pack_folder() {
        let mut current = Packs {
            home: Some("first".into()),
            fresh: true,
            confirm_remove: Some((PackKind::Resource, "keep.zip".into())),
            ..Packs::default()
        };
        current.finish_add(std::path::Path::new("first"), Ok("added".into()));
        assert_eq!(current.note, Some(Ok("added".into())));
        assert!(!current.fresh);
        assert!(current.confirm_remove.is_none());
    }

    #[test]
    fn delayed_picker_result_does_not_change_another_instances_pack_state() {
        let mut current = Packs {
            home: Some("second".into()),
            fresh: true,
            note: Some(Ok("current note".into())),
            confirm_remove: Some((PackKind::Resource, "keep.zip".into())),
            ..Packs::default()
        };
        for result in [Ok("old success".into()), Err("old error".into())] {
            current.finish_add(std::path::Path::new("first"), result);
            assert_eq!(current.note, Some(Ok("current note".into())));
            assert!(current.fresh);
            assert!(current.confirm_remove.is_some());
        }
    }
    /// A change that lands while a read is in flight is never lost: the old snapshot is
    /// discarded and the next frame reads again (QA1's p153 race).
    #[test]
    fn a_change_during_a_read_discards_the_old_snapshot_and_reads_again() {
        let mut state = Packs {
            reading: true,
            fresh: true,
            ..Packs::default()
        };
        let identity = state.identity.clone();
        let generation = state.generation;
        state.stale();
        state.finish_read(&identity, generation, Vec::new(), Vec::new());
        assert!(!state.fresh, "the stale snapshot is discarded");
        assert!(!state.reading, "the next frame reads again");
        let generation = state.generation;
        state.reading = true;
        state.finish_read(&identity, generation, Vec::new(), Vec::new());
        assert!(state.fresh, "the follow-up read settles the page");
        assert!(!state.reading);
    }
}
