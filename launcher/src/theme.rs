//! The launcher's view of Horizon's design tokens (`crates/horizon-theme`, described in
//! `docs/design-system.md`): the night look (`horizon_theme::night`, a night sky or a dawn with
//! Horizon's violet) in Bricolage Grotesque, with Geist Mono for paths and codes (all bundled, SIL
//! Open Font License). Screens not rebuilt yet draw the Blocks parts in the night's colours.
use gpui::{rgb, Hsla, WindowAppearance};
use horizon_launcher::backend::Appearance;
use horizon_launcher::themes::Accent;
use horizon_theme as tokens;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub use tokens::night::{self, Night};
pub use tokens::{Step, CAPTION, DISPLAY, HEADING, LABEL, MICRO, TITLE, UI, WORDMARK};
pub const FONT: &str = night::FONT;
pub const DISPLAY_FONT: &str = night::DISPLAY_FONT;
pub const MONO: &str = tokens::MONO;
/// The pixel face for headings, navigation and buttons (the concept's look): Pixelify Sans,
/// bundled and registered in `main`.
pub const PIXEL: &str = tokens::PIXEL;

/// The line height gpui gives text that sets none: the golden ratio, 1.618034, times its font
/// size (`phi()` in gpui's geometry; Home's Play label sets no line height, and its button's height has only about
/// 2.6 px to spare, p166). A site that snaps the font size with [`pixel_px`] passes this times
/// its UNSNAPPED size as its line height, so the box does not grow with the glyphs.
pub fn gpui_line() -> f32 {
    (1. + 5_f32.sqrt()) / 2.
}

/// The size the pixel face is drawn at for the large pixel-face sites (the dashboard
/// wordmark, the Home name, the page title and Home's Play label), for a layout size of 20 px or more: the nearest
/// multiple of 8 px, a tie going up (20 draws at 24). Pixelify Sans is built on a grid of about 1/8 em
/// (its stems measure 0.126 em), so only multiples of 8 px put its stems and 1 px gaps on whole
/// device pixels; at 21.8 px the "e" of "tech" closed up (run 46385216356). Sizes under 20 px
/// are returned unchanged. Other pixel-face labels do not call this at all, so at every window
/// size they keep exactly their scaled size (snapping them would resize every caption, a design
/// decision, not a glyph fix). Only the font size snaps: line heights and boxes keep
/// their scaled sizes, and the splash lettering (another face) is untouched.
pub fn pixel_px(size: f32) -> f32 {
    if size < 20. {
        size
    } else {
        (size / 8. + 0.5).floor() * 8.
    }
}

pub use tokens::{BLOCK_BEVEL as BEVEL, BLOCK_LIP as LIP};
/// Shapes and controls, shared with the game's menus and the website.
pub use tokens::{CONTROL_LARGE, DISABLED, FIELD, PRESSED, RISE, ROW, SEGMENT};

/// Blocks have square corners: these stay for the places that ask for a radius.
pub const RADIUS: f32 = 0.;
pub const RADIUS_PLATE: f32 = 0.;
/// Buttons are a little taller than the quiet look's, for their lip.
pub const CONTROL: f32 = 34.;
/// The top bar, and the sidebar of instances and servers.
pub const TOPBAR: f32 = 56.;
pub const SIDEBAR: f32 = 76.;
pub const PAGE_GUTTER: f32 = 32.;

/// One continuous UI scale from the window size: on a big monitor the fixed 14 px steps read
/// small, so type and chrome grow together. The driver is the smaller of the width and height
/// ratios against 1028x780, so a wide-but-short or tall-but-narrow window does not grow.
/// Exactly 1.0 at and below 1028x780 - every window the capture harness can reach stays
/// pixel-identical - rising linearly to 1.2 at 2560x1440 and clamped there. Continuous
/// everywhere; the only slope changes are at the clamps, like `shell::compact_v` and the
/// home stage's texel. Never scales below 1.0: small windows keep their exact layout.
pub fn ui_scale(viewport_w: f32, viewport_h: f32) -> f32 {
    /// The window the scale reaches 1.2 at.
    const MAX_W: f32 = 2560.;
    const MAX_H: f32 = 1440.;
    let d = (viewport_w / 1028.).min(viewport_h / 780.);
    let d_max = (MAX_W / 1028.).min(MAX_H / 780.);
    (1. + 0.2 * (d - 1.) / (d_max - 1.)).clamp(1., 1.2)
}

/// The window the launcher opens with, from the display it opens on: 62% of the display's
/// width and 70% of its height, trimmed to 95%/90% of a small display, never below the
/// window's own minimum 960x600, and capped at 1600x1000 so it stays a window beside other
/// windows. A 1080p desktop gets 1190x760 - about ten pixels wider than the old fixed
/// 1180x760. The result is guaranteed for displays at or above the minimum 960x600. A
/// display that reports nothing usable (non-finite bounds, or a side smaller than the
/// minimum) keeps the old fixed 1180x760: the legacy behavior, out of scope here. Centered by the caller. The window's own [`ui_scale`] grows type and chrome from
/// its size, so a big monitor no longer opens at the 1028x780 base sizes.
pub fn initial_window_size(display_w: f32, display_h: f32) -> (f32, f32) {
    if !display_w.is_finite() || !display_h.is_finite() || display_w < 960. || display_h < 600. {
        return (1180., 760.);
    }
    let w = (0.62 * display_w)
        .clamp(1180., 1600.)
        .min(0.95 * display_w)
        .max(960.);
    let h = (0.70 * display_h)
        .clamp(760., 1000.)
        .min(0.90 * display_h)
        .max(600.);
    (w, h)
}

/// The scale for the frame being drawn, set once per render from the window size
/// (`set_ui_scale`). Ambient like the current language (`i18n`): text runs and chrome read
/// it through the accessors below instead of threading it through hundreds of call sites.
/// 1.0 until the first render sets it, so tests and any pre-render build see the base sizes.
static UI_SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Records the window's scale for the frame about to be drawn.
pub fn set_ui_scale(viewport_w: f32, viewport_h: f32) {
    UI_SCALE.store(
        ui_scale(viewport_w, viewport_h).to_bits(),
        Ordering::Relaxed,
    );
}

/// The current frame's scale: 1.0 at and below 1028x780, up to 1.2 at 2560x1440.
pub fn ui_scale_current() -> f32 {
    f32::from_bits(UI_SCALE.load(Ordering::Relaxed))
}

/// A type step's size for the current frame: its own size at and below 1028x780.
pub fn step_px(step: Step) -> f32 {
    step.px * ui_scale_current()
}

/// A type step's line height for the current frame: `(size * line).round()` at the scaled
/// size, identical to `Step::line_px` at scale 1.0.
pub fn step_line_px(step: Step) -> f32 {
    (step.px * ui_scale_current() * step.line).round()
}

/// The sidebar rail's width at the current frame's scale.
pub fn sidebar() -> f32 {
    SIDEBAR * ui_scale_current()
}

/// The page gutter at the current frame's scale. Horizontal margins that mirror the gutter
/// (the bleed pair in `render`) must read this same accessor so they stay equal.
pub fn page_gutter() -> f32 {
    PAGE_GUTTER * ui_scale_current()
}

/// A control's height at the current frame's scale.
pub fn control() -> f32 {
    CONTROL * ui_scale_current()
}

/// The top bar's height at the current frame's scale.
pub fn topbar() -> f32 {
    TOPBAR * ui_scale_current()
}

/// An index row's height at the current frame's scale.
pub fn row() -> f32 {
    ROW * ui_scale_current()
}

/// The large control's height at the current frame's scale.
pub fn control_large() -> f32 {
    tokens::CONTROL_LARGE * ui_scale_current()
}

/// A field's height at the current frame's scale.
pub fn field() -> f32 {
    tokens::FIELD * ui_scale_current()
}

/// A segment's height at the current frame's scale.
pub fn segment() -> f32 {
    SEGMENT * ui_scale_current()
}

/// The main action's height at the current frame's scale.
pub fn play() -> f32 {
    night::PLAY * ui_scale_current()
}

/// The page title's pixel-face size at the current frame's scale.
pub fn page_title() -> f32 {
    36. * ui_scale_current()
}

/// A chrome size without its own constant (shell-kit internals, the dialog's max width) at
/// the current frame's scale. Card banners scale with their cards. Picker art (36px instance
/// icons and the 160px banner preview) and the home stage keep their own sizing.
pub fn chrome(v: f32) -> f32 {
    v * ui_scale_current()
}

/// Motion: short and eased out, never bouncy.
pub const QUICK: Duration = tokens::QUICK.duration();
pub const MOVE: Duration = tokens::MOVE.duration();
pub const ENTER: Duration = tokens::ENTER.duration();
pub const STAGGER: Duration = tokens::STAGGER;

#[derive(Clone, Copy)]
pub struct Theme {
    /// The page behind everything the sky doesn't cover.
    pub page: Hsla,
    /// Hover plates, fields and the console: the raised panel colour.
    pub plate_soft: Hsla,
    /// Pressed plates, a switch that is off: the button colour.
    pub plate: Hsla,
    /// Dialogs and menus above the page: the panel colour.
    pub surface: Hsla,
    pub rule: Hsla,
    pub ink: Hsla,
    pub ink_soft: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    pub warn: Hsla,
    /// The blocky parts (`horizon_theme::Blocks`).
    pub side: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub button: Hsla,
    pub button_bevel: Hsla,
    pub well: Hsla,
    pub bevel: Hsla,
    pub lip: Hsla,
    pub outline: Hsla,
    pub face: Hsla,
    pub face_bevel: Hsla,
    pub face_lip: Hsla,
    pub on_face: Hsla,
    /// The night look's own tokens (the sky, plates with their opacity), for rebuilt screens.
    pub night: Night,
    pub dark: bool,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Whether the launcher is pinned dark (`Some(true)`) or light, or follows the system (`None`):
/// `HORIZON_LAUNCHER_APPEARANCE=light` or `dark` (for screenshots and tests), else the player's
/// choice in Settings.
pub fn pinned_dark(choice: Appearance) -> Option<bool> {
    match std::env::var("HORIZON_LAUNCHER_APPEARANCE").as_deref() {
        Ok("light") => Some(false),
        Ok("dark") => Some(true),
        _ => match choice {
            Appearance::Dark => Some(true),
            Appearance::Light => Some(false),
            Appearance::System => None,
        },
    }
}

impl Theme {
    /// The pinned look (`pinned_dark`: dark unless the player picked another), the system's when
    /// they asked to follow it, in the player's accent.
    pub fn for_appearance(choice: Appearance, accent: Accent, system: WindowAppearance) -> Self {
        let system_dark = !matches!(
            system,
            WindowAppearance::Light | WindowAppearance::VibrantLight
        );
        let dark = pinned_dark(choice).unwrap_or(system_dark);
        // GoatTech: the Mono accent takes the true-neutral night with it.
        let night = if dark {
            if matches!(accent, Accent::MONO) {
                night::NIGHT_MONO
            } else {
                night::NIGHT
            }
        } else {
            night::DAWN
        };
        Self::from(accent.apply(night.blocks()), night)
    }

    fn from(p: tokens::Blocks, night: Night) -> Self {
        Self {
            page: c(p.page),
            plate_soft: c(p.raised),
            plate: c(p.button),
            surface: c(p.panel),
            rule: c(p.rule),
            ink: c(p.ink),
            ink_soft: c(p.ink_soft),
            muted: c(p.muted),
            accent: c(p.accent),
            on_accent: c(p.on_face),
            danger: c(p.danger),
            success: c(p.success),
            warn: c(p.warn),
            side: c(p.side),
            panel: c(p.panel),
            raised: c(p.raised),
            button: c(p.button),
            button_bevel: c(p.button_bevel),
            well: c(p.well),
            bevel: c(p.bevel),
            lip: c(p.lip),
            outline: c(p.outline),
            face: c(p.face),
            face_bevel: c(p.face_bevel),
            face_lip: c(p.face_lip),
            on_face: c(p.on_face),
            night,
            dark: p.dark,
        }
    }
}

/// How strongly a selected suggestion in a text field is tinted with the accent.
pub const SELECTION: f32 = 0.22;

#[cfg(test)]
mod tests {
    use super::{tokens, SELECTION};

    /// `top` at `alpha` over `under`, as the GPU blends them.
    fn blend(top: u32, under: u32, alpha: f32) -> u32 {
        let channel = |shift: u32| {
            let (a, b) = ((top >> shift & 0xff) as f32, (under >> shift & 0xff) as f32);
            ((a * alpha + b * (1. - alpha)).round() as u32) << shift
        };
        channel(16) | channel(8) | channel(0)
    }

    /// What the Servers page draws besides text (whose colours horizon-theme's own test holds to
    /// WCAG AA on every background): the keyboard focus ring, the borders of a focused or refused
    /// field (WCAG 1.4.11 asks 3:1 for those), and text over a selected suggestion.
    #[test]
    fn marks_and_selections_read_clearly() {
        for p in [tokens::night::DAWN.blocks(), tokens::night::NIGHT.blocks()] {
            let theme = if p.dark { "dark" } else { "light" };
            for (name, bg) in [
                ("page", p.page),
                ("raised", p.raised),
                ("button", p.button),
                ("panel", p.panel),
                ("well", p.well),
            ] {
                let ring = tokens::contrast(p.accent, bg);
                assert!(ring >= 3.0, "{theme} focus ring on {name}: {ring:.2}");
                let refused = tokens::contrast(p.danger, bg);
                assert!(
                    refused >= 3.0,
                    "{theme} refused field on {name}: {refused:.2}"
                );
            }
            let selection = blend(p.accent, p.panel, SELECTION);
            let ratio = tokens::contrast(p.ink, selection);
            assert!(ratio >= 4.5, "{theme} text on a selection: {ratio:.2}");
        }
    }
}

#[cfg(test)]
mod scale_tests {
    use super::*;

    /// The boundary table the design was reviewed against.
    #[test]
    fn ui_scale_boundary_table() {
        let cases = [
            (960., 600., 1.0),  // the minimum window: unchanged
            (1028., 780., 1.0), // the largest capturable window: unchanged
            (1027., 780., 1.0),
            (1028., 779., 1.0),
            (1000., 1000., 1.0),
            (1440., 900., 1.0363636),
            (1920., 1080., 1.0909091),
            (2560., 1440., 1.2),      // the design's top end
            (3840., 2160., 1.2),      // clamped
            (2560., 800., 1.0060606), // wide but short: the height ratio binds
            (1028., 1440., 1.0),      // tall but narrow: the width ratio binds
            (2560., 780., 1.0),       // wide but short, height exactly at the base
        ];
        for (w, h, want) in cases {
            let got = ui_scale(w, h);
            assert!((got - want).abs() < 1e-4, "{w}x{h}: got {got}, want {want}");
        }
    }

    /// The pixel face snaps to multiples of 8 px from 20 px up, a tie going up, and leaves the
    /// 12 to 19 px labels alone. The six window sizes of run 46385216356 give the dashboard
    /// wordmark 20.00, 20.18, 20.73, 21.82, 22.78 and 24.00 px: all draw at 24.
    #[test]
    fn pixel_face_sizes_snap_to_multiples_of_eight_from_twenty() {
        for small in [12., 12.5, 13., 14., 14.4, 15., 16., 16.8, 18., 19., 19.99] {
            assert_eq!(pixel_px(small), small, "{small} stays");
        }
        for wordmark in [20., 20.18, 20.73, 21.82, 22.78, 24.] {
            assert_eq!(pixel_px(wordmark), 24., "{wordmark} draws at 24");
        }
        assert_eq!(pixel_px(20.), 24., "20 is a tie (2.5 units) and goes up");
        assert_eq!(pixel_px(27.99), 24.);
        assert_eq!(pixel_px(28.), 32., "28 is a tie and goes up");
        assert_eq!(pixel_px(26.), 24.);
        assert_eq!(pixel_px(36.), 40., "36 is a tie and goes up");
        assert_eq!(pixel_px(43.2), 40.);
        // Idempotent and never decreasing in the size.
        let mut last = 0.;
        let mut size = 8.;
        while size < 80. {
            let snapped = pixel_px(size);
            assert_eq!(pixel_px(snapped), snapped);
            assert!(snapped >= last, "{size}");
            last = snapped;
            size += 0.1;
        }
    }

    /// The heading step and the main button's label keep their boxes: the heading's line
    /// box comes from the unsnapped size (text() sets it first), and the label sits in a fixed
    /// 56 px (at scale 1) button, so a 24 px face with gpui's default 1.618 line height
    /// (38.8 px) still fits at every scale.
    #[test]
    fn snapped_heading_and_main_label_fit_their_boxes() {
        // TITLE (28 px, line 1.05) and DISPLAY (44 px, line 1.05) are why only HEADING snaps:
        // their snapped glyphs (32, 48) would exceed their line boxes (29, 46).
        assert!(pixel_px(28.) > (28. * 1.05_f32).round());
        assert!(pixel_px(44.) > (44. * 1.05_f32).round());
        for k in [1.0_f32, 1.009, 1.036, 1.091, 1.139, 1.2] {
            let label = pixel_px(20. * k);
            assert!(
                label * gpui_line() <= 56. * k,
                "{k}: main label line inside the button"
            );
            assert!(
                label <= (20. * k * 1.3).round(),
                "{k}: heading glyphs fit their line box"
            );
        }
    }

    /// The hero Play button's content (label line, the 3 px gap, the 18 px detail line) fits
    /// the button at every scale because the label's line box comes from the unsnapped size,
    /// and the snapped glyphs fit inside that box.
    #[test]
    fn play_label_snap_keeps_the_button_content_inside_its_height() {
        for k in [1.0_f32, 1.009, 1.036, 1.091, 1.139, 1.2] {
            let line = 20. * k * gpui_line();
            assert!(pixel_px(20. * k) <= line, "{k}: glyph box inside its line");
            assert!(
                line + 3. + 18. * k <= 56. * k,
                "{k}: content inside the button"
            );
        }
        // The size that would have been the line box had the font size set it (why the fix
        // sets the line height): at 1.0 it overflows by about 3 px.
        assert!(pixel_px(20.) * gpui_line() + 3. + 18. > 56.);
    }

    /// The snap is by site class, not by scaled size: only the dashboard wordmark, the Home
    /// name, the page title, Home's Play label, the main button's default label (Action::Main)
    /// and the heading step (HEADING only, not TITLE or DISPLAY) of main.rs `text()` go through
    /// pixel_px (source pins; they
    /// prove the call is there, not behaviour). Every other pixel-face label keeps its scaled
    /// size exactly.
    #[test]
    fn pixel_face_snap_is_applied_to_the_listed_sites_only() {
        let home = include_str!("home.rs");
        assert!(home.contains("theme::pixel_px(theme::chrome(26.))"));
        assert!(home.contains("theme::pixel_px(theme::chrome(20.))"));
        assert!(include_str!("main.rs")
            .contains(".text_size(px(theme::pixel_px(theme::page_title())))"));
        // Home's three Play buttons (busy, first pick, hero) snap the label and keep its line box.
        assert_eq!(
            home.matches("theme::pixel_px(theme::chrome(20.))").count(),
            4
        );
        assert_eq!(
            home.matches(".line_height(px(theme::chrome(20.) * theme::gpui_line()))")
                .count(),
            3
        );
        assert_eq!(include_str!("blocks.rs").matches("pixel_px").count(), 0);
        assert_eq!(include_str!("shell.rs").matches("pixel_px").count(), 1);
        assert!(include_str!("shell.rs")
            .contains(".text_size(px(theme::pixel_px(theme::step_px(night::TITLE))))"));
        assert!(include_str!("main.rs")
            .contains(".text_size(px(theme::pixel_px(theme::step_px(step))))"));
        assert!(include_str!("main.rs").contains("if step.px == theme::HEADING.px {"));
    }

    /// f32-exact 1.0 at and below 1028x780: every window the capture harness can reach is
    /// pixel-identical (multiplication by exactly 1.0 is the identity).
    #[test]
    fn ui_scale_is_exactly_one_at_and_below_the_capture_sizes() {
        for w in [640., 800., 960., 1000., 1028.] {
            for h in [480., 600., 720., 779., 780.] {
                assert_eq!(ui_scale(w, h), 1.0, "{w}x{h}");
            }
        }
        assert_eq!(ui_scale(1028., 780.), 1.0);
    }

    /// Continuous and monotone on a square-window sweep through both clamp points: each 1 px
    /// step moves the scale by no more than the linear slope allows, and it never decreases.
    #[test]
    fn ui_scale_is_continuous_and_monotone() {
        let slope = 0.2 / ((2560f32 / 1028.).min(1440. / 780.) - 1.);
        let mut prev = ui_scale(600., 600.);
        for i in 1..=1600 {
            let x = 600. + i as f32; // 601..=2200, sweeping 1.0 -> linear -> 1.2
            let s = ui_scale(x, x);
            assert!(s >= prev, "decrease at {x}: {prev} -> {s}");
            assert!(
                s - prev <= slope / 780. + 1e-6,
                "jump at {x}: {prev} -> {s}"
            );
            prev = s;
        }
        assert_eq!(prev, 1.2);
    }

    /// The opening window tracks the display inside its caps: near the long-standing
    /// 1180x760 on a 1080p desktop (1190x760, about ten pixels wider), wider and taller on a
    /// 27" 1440p (so ui_scale opens above 1.0 there), capped on 4K, trimmed to fit a small
    /// display but never below the window's minimum, and the old fixed size for a display
    /// that reports nothing usable.
    #[test]
    fn initial_window_size_tracks_the_display_inside_its_caps() {
        let (w, h) = initial_window_size(1920., 1080.);
        assert!((w - 1180.).abs() <= 12. && h == 760., "1080p: {w}x{h}");
        let (w, h) = initial_window_size(2560., 1440.);
        assert!((w - 1587.2).abs() < 0.1 && h == 1000., "1440p: {w}x{h}");
        assert!(
            ui_scale(w, h) > 1.05,
            "1440p opens scaled: {}",
            ui_scale(w, h)
        );
        assert_eq!(initial_window_size(3840., 2160.), (1600., 1000.));
        let (w, h) = initial_window_size(1366., 768.);
        assert!(
            w == 1180. && h <= 768. * 0.9 + 1e-3,
            "small laptop: {w}x{h}"
        );
        // The floor is the window's own minimum: on a display at or above it, bounds and
        // min size both hold.
        assert_eq!(initial_window_size(960., 600.), (960., 600.));
        let (w, h) = initial_window_size(1011., 667.);
        assert!(w >= 960. && h >= 600., "near-minimum display: {w}x{h}");
        // Below the minimum or non-finite: the old fixed size, the legacy behavior this
        // change does not qualify.
        for (disp_w, disp_h) in [
            (800., 600.),
            (640., 480.),
            (0., 0.),
            (f32::NAN, 1440.),
            (f32::INFINITY, 1440.),
            (2560., f32::NAN),
        ] {
            assert_eq!(
                initial_window_size(disp_w, disp_h),
                (1180., 760.),
                "fallback for {disp_w}x{disp_h}"
            );
        }
        for (disp_w, disp_h) in [
            (960., 600.),
            (1024., 768.),
            (1280., 800.),
            (1366., 768.),
            (1600., 900.),
            (1920., 1080.),
            (2560., 1440.),
            (3840., 2160.),
        ] {
            let (w, h) = initial_window_size(disp_w, disp_h);
            assert!(
                w <= (0.95 * disp_w).max(960.) + 1e-3,
                "width {w} overflows {disp_w}"
            );
            assert!(
                h <= (0.90 * disp_h).max(600.) + 1e-3,
                "height {h} overflows {disp_h}"
            );
            assert!((960. - 1e-3..=1600. + 1e-3).contains(&w), "width {w}");
            assert!((600. - 1e-3..=1000. + 1e-3).contains(&h), "height {h}");
        }
    }
}
