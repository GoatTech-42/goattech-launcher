//! Export… on Home's Instance row: the selected instance as a `.mrpack` or a `.zip`, with the
//! worlds the player switches on, written to the launcher's `exports/` folder
//! (`horizon_launcher::export`).
use super::*;
use horizon_launcher::export::{self, Format};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) struct ExportPanel {
    /// A reopened panel, even for the same instance, must not inherit an old export result.
    identity: Arc<()>,
    /// The instance it is for: picking another closes it.
    instance: String,
    format: Format,
    /// The instance's worlds (folder, name) and whether each goes in.
    worlds: Vec<(String, String, bool)>,
    busy: bool,
    /// The file written, or why not.
    done: Option<Result<(String, PathBuf), String>>,
}

impl ExportPanel {
    fn finish(&mut self, identity: &Arc<()>, done: Result<(String, PathBuf), String>) {
        if self.busy && Arc::ptr_eq(&self.identity, identity) {
            self.busy = false;
            self.done = Some(done);
        }
    }
}

impl Launcher {
    pub(super) fn toggle_export(&mut self) {
        if self.export.take().is_some() {
            return;
        }
        let Some(i) = self.selected_instance() else {
            return;
        };
        let worlds = horizon_launcher::worlds::list_without_icons(&i.home)
            .into_iter()
            .map(|w| (w.folder, w.name, false))
            .collect();
        self.export = Some(ExportPanel {
            identity: Arc::new(()),
            instance: i.id.clone(),
            format: Format::Mrpack,
            worlds,
            busy: false,
            done: None,
        });
    }

    fn run_export(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.selected_instance().cloned() else {
            return;
        };
        let Some(panel) = self.export.as_mut().filter(|p| !p.busy) else {
            return;
        };
        let identity = panel.identity.clone();
        panel.busy = true;
        panel.done = None;
        let format = panel.format;
        let worlds: Vec<String> = panel
            .worlds
            .iter()
            .filter(|w| w.2)
            .map(|w| w.0.clone())
            .collect();
        let task = cx.background_executor().spawn(async move {
            let linked = match format {
                Format::Mrpack => export::linkable(&i.home, &export::from_modrinth),
                Format::Zip => Vec::new(),
            };
            let out = export::free_path(&backend::data_dir().join("exports"), &i.name, format);
            export::export(&i.home, &i.name, format, &worlds, &linked, &out).map(|done| {
                let linked = match done.linked {
                    0 => String::new(),
                    n => trf(
                        ", {count} listed by their modrinth download",
                        &[("count", &n.to_string())],
                    ),
                };
                let file = done.path.file_name().unwrap_or_default().to_string_lossy();
                (
                    trf(
                        "exported {file}: {count} files{linked}.",
                        &[
                            ("file", &file),
                            ("count", &done.copied.to_string()),
                            ("linked", &linked),
                        ],
                    ),
                    done.path,
                )
            })
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(panel) = &mut this.export {
                    panel.finish(&identity, done);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The panel under the Instance row, while it is open.
    pub(super) fn export_panel(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let selected = self.selected_instance()?.id.clone();
        if self.export.as_ref()?.instance != selected {
            self.export = None;
            return None;
        }
        let panel = self.export.as_ref()?;
        let formats = [(Format::Mrpack, ".mrpack"), (Format::Zip, ".zip")];
        let mut pick = div().flex().items_center().gap(px(theme::chrome(6.)));
        for (format, label) in formats {
            let on = panel.format == format;
            pick = pick.child(
                scaled_button(
                    SharedString::from(format!("export-{}", format.extension())),
                    label,
                    if on { Kind::Secondary } else { Kind::Ghost },
                    &t,
                )
                .when(on, |b| b.border_color(t.accent))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(p) = &mut this.export {
                        p.format = format;
                    }
                    cx.notify();
                })),
            );
        }
        let about = match panel.format {
            Format::Mrpack => tr(
                "modrinth's modpack format: resource packs from modrinth are listed by their download, the rest is carried in it.",
            ),
            Format::Zip => tr("the game folder's own layout, zipped."),
        };
        let mut worlds = div().flex().flex_col().gap(px(theme::chrome(6.)));
        if panel.worlds.is_empty() {
            worlds = worlds.child(
                text(theme::CAPTION)
                    .text_color(t.muted)
                    .child(tr("no worlds to put in.")),
            );
        }
        for (n, (_, name, on)) in panel.worlds.iter().enumerate() {
            worlds = worlds.child(
                div()
                    .id(SharedString::from(format!("export-world-{n}")))
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(10.)))
                    .cursor_pointer()
                    .child(scaled_switch(
                        SharedString::from(format!("export-world-switch-{n}")),
                        *on,
                        &t,
                    ))
                    .child(
                        text(theme::LABEL)
                            .text_color(t.ink_soft)
                            .child(name.clone()),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(w) = this.export.as_mut().and_then(|p| p.worlds.get_mut(n)) {
                            w.2 = !w.2;
                        }
                        cx.notify();
                    })),
            );
        }
        let go = scaled_button("export-run", "export", Kind::Secondary, &t);
        let go = match panel.busy {
            true => disabled(go),
            false => go.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.run_export(cx);
                cx.notify();
            })),
        };
        let result = match &panel.done {
            Some(Ok((said, path))) => {
                let path = path.clone();
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::chrome(10.)))
                        .child(text(theme::CAPTION).text_color(t.muted).child(said.clone()))
                        .child(
                            scaled_button("export-show", "show in folder", Kind::Ghost, &t)
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        ),
                )
            }
            Some(Err(e)) => Some(div().child(notice(e.clone(), &t))),
            None => None,
        };
        Some(
            plate(&t)
                .flex()
                .flex_col()
                .gap(px(theme::chrome(12.)))
                .px(px(theme::chrome(14.)))
                .py(px(theme::chrome(12.)))
                .ml(px(40.))
                .child(micro(tr("export to share")).text_color(t.muted))
                .child(pick)
                .child(text(theme::CAPTION).text_color(t.muted).child(about))
                .child(micro(tr("worlds")).text_color(t.muted))
                .child(worlds)
                .child(text(theme::CAPTION).text_color(t.muted).child(tr(
                    "settings, packs and horizon mods go in; logs, screenshots, backups and your account never do. worlds go without their per-player files.",
                )))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::chrome(10.)))
                        .child(go)
                        .when(panel.busy, |d| {
                            d.child(
                                text(theme::CAPTION)
                                    .text_color(t.muted)
                                    .child(tr("exporting…")),
                            )
                        }),
                )
                .children(result),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(instance: &str) -> ExportPanel {
        ExportPanel {
            identity: Arc::new(()),
            instance: instance.into(),
            format: Format::Mrpack,
            worlds: Vec::new(),
            busy: true,
            done: None,
        }
    }

    #[test]
    fn export_completion_updates_its_own_panel_once() {
        let mut current = panel("first");
        let identity = current.identity.clone();
        let result = ("exported".into(), PathBuf::from("first.mrpack"));
        current.finish(&identity, Ok(result.clone()));
        assert!(!current.busy);
        assert_eq!(current.done, Some(Ok(result)));
        current.finish(&identity, Err("duplicate completion".into()));
        assert!(matches!(current.done, Some(Ok(_))));
    }

    #[test]
    fn stale_export_cannot_touch_a_replaced_or_reopened_panel() {
        let original = panel("first");
        for instance in ["second", "first"] {
            let mut current = panel(instance);
            current.finish(
                &original.identity,
                Ok(("old result".into(), "old.zip".into())),
            );
            assert!(current.busy);
            assert!(current.done.is_none());
            current.finish(&original.identity, Err("old failure".into()));
            assert!(current.busy);
            assert!(current.done.is_none());
        }
    }
}
