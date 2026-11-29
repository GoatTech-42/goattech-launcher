//! New instance's kinds (docs/design-system.md, "Night"; plan R0, screen 4): Horizon, Vanilla
//! (Minecraft: Java Edition as Mojang ships it) and Modded (with Fabric or Quilt). A Java kind picks
//! its version from Mojang's public list (`minecraft_versions`), fetched once when the dialog first
//! needs it; the game itself comes with the first Play, for an account that owns it.
use super::*;
use crate::plate::alpha;
use crate::shell::{c, Action};
use horizon_launcher::loaders::{self, Kind as Loader};
use horizon_launcher::minecraft_versions::{Kind as VersionKind, Versions};
use servers_page::Field;
use theme::night;

/// Rows the version list shows at most: the search finds the others.
const ROWS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NewKind {
    Horizon,
    Vanilla,
    Modded,
}

/// What a new Java instance plays.
#[derive(Clone, Debug)]
pub(super) struct JavaChoice {
    pub(super) kind: NewKind,
    pub(super) loader: Loader,
    /// None: the newest release.
    pub(super) version: Option<String>,
    pub(super) snapshots: bool,
    pub(super) old: bool,
}

impl Default for JavaChoice {
    fn default() -> Self {
        JavaChoice {
            kind: NewKind::Vanilla,
            loader: Loader::Fabric,
            version: None,
            snapshots: false,
            old: false,
        }
    }
}

impl JavaChoice {
    /// The Minecraft version it makes: the chosen one, else the newest release.
    pub(super) fn minecraft(&self, versions: Option<&Versions>) -> Option<String> {
        self.version
            .clone()
            .or_else(|| versions.map(|v| v.latest_release.clone()))
    }

    /// The name it gets when none is typed: "Vanilla 1.21.4", "Fabric 1.21.4".
    pub(super) fn default_name(&self, minecraft: &str) -> String {
        match self.kind {
            NewKind::Modded => format!("{} {minecraft}", self.loader.name()),
            _ => format!("Vanilla {minecraft}"),
        }
    }
}

/// Mojang's list as the dialog has it.
#[derive(Default)]
pub(super) enum VersionList {
    #[default]
    NotAsked,
    Loading,
    Ready(Versions),
    Failed(String),
}

impl Launcher {
    fn java_choice(&mut self) -> Option<&mut JavaChoice> {
        self.instances.dialog.as_mut().map(|d| &mut d.java)
    }

    /// The name a new Java instance gets for what it plays now.
    fn default_name(&self) -> Option<String> {
        let j = &self.instances.dialog.as_ref()?.java;
        let versions = match &self.instances.versions {
            VersionList::Ready(v) => Some(v),
            _ => None,
        };
        (j.kind != NewKind::Horizon)
            .then(|| j.minecraft(versions))
            .flatten()
            .map(|mc| j.default_name(&mc))
    }

    /// Changes what the new instance plays. Its name follows while it is the one the dialog gave
    /// (or none), never one the player typed.
    fn change(&mut self, f: impl FnOnce(&mut JavaChoice)) {
        let before = self.default_name();
        if let Some(j) = self.java_choice() {
            f(j);
        }
        let typed = self.servers.value(Field::InstanceName).trim().to_string();
        if typed.is_empty() || Some(&typed) == before.as_ref() {
            let after = self.default_name().unwrap_or_default();
            self.servers.text(Field::InstanceName).set(after);
        }
    }

    /// Picks the dialog's kind; a Java one fetches Mojang's list the first time.
    pub(super) fn pick_kind(&mut self, kind: NewKind, cx: &mut Context<Self>) {
        self.change(|j| j.kind = kind);
        self.ensure_versions(cx);
    }

    /// Mojang's list is fetched once, when a Java kind needs it: the dialog opens on Vanilla.
    pub(super) fn ensure_versions(&mut self, cx: &mut Context<Self>) {
        let java = self
            .instances
            .dialog
            .as_ref()
            .is_some_and(|d| d.java.kind != NewKind::Horizon);
        if !java || !matches!(self.instances.versions, VersionList::NotAsked) {
            return;
        }
        self.instances.versions = VersionList::Loading;
        let task = cx
            .background_executor()
            .spawn(async { horizon_launcher::minecraft_versions::load() });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |this, cx| {
                let before = this.servers.value(Field::InstanceName).trim().is_empty();
                this.instances.versions = match list {
                    Ok(v) => VersionList::Ready(v),
                    Err(e) => VersionList::Failed(e),
                };
                // The newest release is known now: so is the name.
                if before {
                    this.change(|_| {});
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The tabs over a new instance's dialog: Vanilla, Modded, then Horizon's Rust engine.
    /// Vanilla is the dialog's own default: a Minecraft launcher never starts a player on
    /// another game without their pick.
    pub(super) fn kind_tabs(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let now = self.instances.dialog.as_ref().map(|d| d.java.kind);
        div().flex().gap(px(theme::chrome(4.))).children(
            [
                (NewKind::Vanilla, "vanilla", "vanilla"),
                (NewKind::Modded, "modded", "modded"),
                (NewKind::Horizon, "horizon", "horizon (rust)"),
            ]
            .map(|(kind, id, label)| {
                shell::tab(format!("new-kind-{id}"), tr(label), now == Some(kind), &t).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pick_kind(kind, cx);
                        cx.notify();
                    }),
                )
            }),
        )
    }

    /// A Java kind's part of the dialog: the version (search, kinds, list), the loader for
    /// Modded, and where the game comes from.
    pub(super) fn java_choice_rows(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let n = t.night;
        let Some(choice) = self.instances.dialog.as_ref().map(|d| d.java.clone()) else {
            return div();
        };
        let heading = |s: &str| {
            shell::text(night::CAPTION, c(n.muted))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(s).to_string())
        };
        let toggle = |id: &'static str, label: &'static str, on: bool| {
            shell::spaced_action(id, if on { Action::Raised } else { Action::Quiet }, &t)
                .h(px(26.))
                .px(px(theme::chrome(10.)))
                .child(shell::label(tr(label).to_string()))
        };
        let search = self
            .servers
            .value(Field::InstanceVersion)
            .trim()
            .to_lowercase();
        let chosen = choice.minecraft(match &self.instances.versions {
            VersionList::Ready(v) => Some(v),
            _ => None,
        });
        let list: AnyElement = match &self.instances.versions {
            VersionList::NotAsked | VersionList::Loading => shell::text(night::UI, c(n.muted))
                .child(tr("asking mojang for its versions…").to_string())
                .into_any_element(),
            VersionList::Failed(e) => {
                // The versions/patch notes pattern: one plain line carries the state, a try
                // again restarts the fetch, and the raw error sits behind details.
                let detail = self.new_version_error_detail;
                let raw = e.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(8.)))
                    .child(
                        shell::text(night::UI, c(n.danger)).child(
                            tr("mojang's version list could not be fetched. check the connection and try again in a few minutes.")
                                .to_string(),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(theme::chrome(8.)))
                            .child(
                                button("retry-mc-versions", "try again", Kind::Secondary, &t)
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _, cx| {
                                            this.instances.versions = VersionList::NotAsked;
                                            this.new_version_error_detail = false;
                                            this.ensure_versions(cx);
                                            cx.notify();
                                        },
                                    )),
                            )
                            .child(
                                button(
                                    "mc-versions-error-detail",
                                    if detail { "hide details" } else { "details" },
                                    Kind::Ghost,
                                    &t,
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.new_version_error_detail =
                                        !this.new_version_error_detail;
                                    cx.notify();
                                })),
                            ),
                    )
                    .when(detail, |d| {
                        d.child(
                            div()
                                .max_w(px(560.))
                                .p(px(theme::chrome(12.)))
                                .bg(t.well)
                                .font_family(theme::MONO)
                                .text_size(px(theme::chrome(12.)))
                                .text_color(t.muted)
                                .child(raw),
                        )
                    })
                    .into_any_element()
            }
            VersionList::Ready(versions) => {
                let rows: Vec<_> = versions
                    .of(choice.snapshots, choice.old)
                    .filter(|v| search.is_empty() || v.id.to_lowercase().contains(&search))
                    .take(ROWS)
                    .map(|v| {
                        let selected = chosen.as_deref() == Some(v.id.as_str());
                        let id = v.id.clone();
                        let kind = match v.kind {
                            VersionKind::Release => "release",
                            VersionKind::Snapshot => "snapshot",
                            VersionKind::OldBeta => "beta",
                            VersionKind::OldAlpha => "alpha",
                        };
                        shell::row(format!("mc-{}", v.id), selected, &t)
                            .flex_none()
                            .h(px(32.))
                            .px(px(theme::chrome(12.)))
                            .child(
                                shell::text(night::UI, c(n.ink))
                                    .relative()
                                    .w(px(120.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(v.id.clone()),
                            )
                            .child(shell::text(night::CAPTION, c(n.muted)).relative().child(
                                format!("{} · {}", tr(kind), v.released.get(..10).unwrap_or("")),
                            ))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.change(|j| j.version = Some(id.clone()));
                                cx.notify();
                            }))
                    })
                    .collect();
                if rows.is_empty() {
                    shell::text(night::UI, c(n.muted))
                        .child(tr("no version matches.").to_string())
                        .into_any_element()
                } else {
                    div()
                        .id("mc-versions")
                        .flex()
                        .flex_col()
                        .h(px(6. * 32. + 8.))
                        .p(px(theme::chrome(4.)))
                        .overflow_y_scroll()
                        .rounded(px(night::RADIUS_CONTROL))
                        .border_1()
                        .border_color(alpha(n.stroke, n.stroke_alpha))
                        .children(rows)
                        .into_any_element()
                }
            }
        };
        let filters = div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(self.field(Field::InstanceVersion, tr("search versions"), 240., cx))
            .child(
                toggle("mc-snapshots", "snapshots", choice.snapshots).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.change(|j| j.snapshots = !j.snapshots);
                        cx.notify();
                    },
                )),
            )
            .child(toggle("mc-old", "old", choice.old).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.change(|j| j.old = !j.old);
                    cx.notify();
                },
            )));
        let mut rows = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(10.)))
            .child(heading("minecraft version"))
            .child(filters)
            .child(list);
        if choice.kind == NewKind::Modded {
            let scale = self.scale;
            let scaled_tiles = theme::ui_scale_current() > 1.;
            let logos = [Loader::Fabric, Loader::Quilt].map(|l| (l, self.loader_logo(l.id(), 24.)));
            let card = |loader: Loader| {
                let logo = logos
                    .iter()
                    .find(|(l, _)| *l == loader)
                    .and_then(|(_, i)| i.clone());
                let on = choice.loader == loader;
                shell::spaced_action(
                    SharedString::from(format!("loader-{}", loader.id())),
                    Action::Raised,
                    &t,
                )
                .h(px(48.))
                .w(px(180.))
                // Preserve s=1; larger tiles contain wrapped subtitles and can grow taller.
                .when(scaled_tiles, |d| {
                    d.w(px(theme::chrome(180.)))
                        .h_auto()
                        .min_h(px(theme::chrome(48.)))
                })
                .justify_start()
                .when(on, |d| d.border_2().border_color(c(n.accent_hi)))
                .gap(px(theme::chrome(10.)))
                .children(logo.map(|logo| instance_icons::centred(logo, 24., scale).relative()))
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .when(scaled_tiles, |d| d.flex_1().min_w_0())
                        .child(loader.name())
                        .child(
                            shell::text(night::CAPTION, c(n.muted))
                                .when(scaled_tiles, |d| d.whitespace_normal())
                                .child(tr("newest stable version").to_string()),
                        ),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change(|j| j.loader = loader);
                    cx.notify();
                }))
            };
            // All four loaders install (Forge and NeoForge through the verified installer
            // driver); their cards carry no service logo, as only Fabric and Quilt have one.
            rows = rows.child(heading("loader")).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(theme::chrome(10.)))
                    .child(card(Loader::Fabric))
                    .child(card(Loader::Quilt))
                    .child(card(Loader::Forge))
                    .child(card(Loader::NeoForge)),
            );
        }
        rows.child(shell::text(night::CAPTION, c(n.muted)).child(
            tr("play downloads the game from mojang for your account the first time, with the java it needs.")
                .to_string(),
        ))
    }
}

/// Makes a Java instance: `name`, playing `minecraft`, with the newest stable loader for Modded
/// (asked of its service now, so a version it doesn't support says so here).
pub(super) fn create_java(
    choice: &JavaChoice,
    name: &str,
    minecraft: &str,
) -> Result<instances::Instance, String> {
    let loader = (choice.kind == NewKind::Modded)
        .then(|| loaders::choose(choice.loader.id(), minecraft, None))
        .transpose()?;
    let made = instances::create_java(name, minecraft)?;
    match loader {
        Some(loader) => instances::edit(&made.id, |m| {
            m.java.get_or_insert_with(Default::default).loader = Some(loader)
        }),
        None => Ok(made),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_java_instance_is_named_after_what_it_plays() {
        let mut choice = JavaChoice {
            kind: NewKind::Vanilla,
            ..Default::default()
        };
        assert_eq!(choice.default_name("1.21.4"), "Vanilla 1.21.4");
        choice.kind = NewKind::Modded;
        choice.loader = Loader::Quilt;
        assert_eq!(choice.default_name("1.21.4"), "Quilt 1.21.4");
        assert_eq!(choice.minecraft(None), None);
        choice.version = Some("1.20.1".into());
        assert_eq!(choice.minecraft(None).as_deref(), Some("1.20.1"));
    }
}
