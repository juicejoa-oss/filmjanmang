//! The header bar (Premiere 26 layout): Home and Import / Edit / Export on the left, the document
//! title centred, the workspace name and quick actions on the right. The menus follow the mode
//! tabs; on macOS the native menu bar carries them as well.

use std::cell::RefCell;

use craft::behavior::{DisplayOrder, IconId, ItemSource, SelectionChange};
use craft::menu::MenuBarUi;
use craft::theme::variant::Tone;
use craft::theme::{CustomVariant, Emphasis, RadiusStep, Tokens, VariantLook};
use craft::ui::buttons::button::ButtonStyleKey;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{BodyCx, CollectionEvent, Props as _, Show as _, ShowCollection as _, ShowContainer as _, Sizing, clicked};
use craft::ui::patterns::dock::{SwitcherActions, SwitcherKind, WorkspaceSwitcher};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::env::with_env;
use craft::ui::shell::{Title, TitleBar, TitleCentre};
use craft::ui::style::{GlyphRole, TypeRole, Variant};
use craft::ui::tabs::{Tab, TabKind, TabStrip, TextTabLook};

use crate::FilmcraftApp;
use crate::state::Mode;

/// The modes in tab order; a tab's key is its index here. Home is the house before them.
const MODES: [Mode; 3] = [Mode::Import, Mode::Edit, Mode::Export];

/// The mode tabs' source: every mode, in order, keyed by its place in [`MODES`]. With no project open the tabs show,
/// disabled: each page is an open project's.
struct ModeTabs {
    project_open: bool,
}

impl DisplayOrder<usize> for ModeTabs {
    fn len(&self) -> usize {
        MODES.len()
    }

    fn key(&self, at: usize) -> usize {
        at
    }

    fn enabled(&self, _: usize) -> bool {
        self.project_open
    }
}

impl ItemSource<usize> for ModeTabs {}

/// The workspace commands of the switcher's list, after the workspaces themselves. The ids are the
/// automation keys' tails as well (`header.workspaces.<action>`).
const WORKSPACE_ACTIONS: [&str; 4] = ["reset", "saveChanges", "saveAs", "edit"];

/// The mode a tab names, as its automation key's tail.
fn mode_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Home => "home",
        Mode::Import => "import",
        Mode::Edit => "edit",
        Mode::Export => "export",
    }
}

/// The Export button: the solid accent face as a full pill, apart from the app's squarer buttons,
/// so the one action every edit ends with is a labelled button, not an icon to guess at.
const EXPORT_PILL: CustomVariant = CustomVariant::new::<ButtonStyleKey>("clickchat.export-pill", export_pill);

fn export_pill(tokens: &Tokens) -> VariantLook {
    VariantLook::of(Emphasis::Solid, Tone::Accent, tokens).radius(RadiusStep::Full)
}

/// Draws the header in the title slot: Home, the mode tabs and the menus at the start, the
/// document title in the gap, then ClickChat, the workspace switcher with its commands (Reset to
/// Saved Layout, Save Changes to this Workspace, Save as New Workspace…, Edit Workspaces…) and the
/// quick actions at the end. A move band and the window's caption buttons are the title bar's.
///
/// With no project open (the launch screen) the bar keeps every control, Progress only while a job runs: ClickChat,
/// switching workspaces (their Reset, Save and Edit commands act on a project's layout), Appearance Mode and Full
/// screen work, and the mode tabs, Quick Export, which acts on a project, show disabled with a
/// tooltip that says to open or create one. On Home no mode tab is the shown one.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
    let title = Title::new(app.document_title());
    let project_open = app.project_open();
    let home = app.ui.mode == Mode::Home;
    // The real menus (File/Edit/… with Preferences inside) show
    // whenever the bar is wide enough for them; below that they would
    // crowd the mode tabs and the centred title into each other, so
    // the narrower rules below shed controls instead of overlapping.
    // The mode tabs are screen switches, not menus, and the settings
    // gear at the end is always there either way.
    let bar_width = ui.max_rect().width();
    let show_menu_bar = app.ui.show_menu_bar || bar_width >= 1750.0;
    let show_workspace = bar_width >= 1400.0;
    let show_appearance = bar_width >= 1200.0;
    // The start and the end of the bar run one after the other inside one bar pass, never nested,
    // and both edit the app.
    let app = RefCell::new(app);
    // The project title shows under a native window frame too, as production's header always
    // showed it.
    // The title sits on the window's own centre, whatever the menus
    // and end controls weigh: centring it in the gap between them
    // left it visibly left of centre (the end controls are wider).
    // Its popups (the workspace list, Quick Export) open under the bar, as production's hung from the bar's bottom edge.
    let bar = TitleBar::new().title_when_native().title_centre(TitleCentre::Window).popups_below().show_titled(
        ui,
        title,
        |ui, _| {
            let mut guard = app.borrow_mut();
            let app: &mut FilmcraftApp = &mut guard;
            // Home at the header's icon size, as the quick actions at the end (production's 14-point house), on while
            // its page shows.
            let house = IconButton::new(IconId::new("home"))
                .label(tl!("Home").to_string())
                .tooltip(tl!("Home").to_string())
                .selected(home)
                .glyphs(GlyphRole::Header)
                .automation_key("header.home")
                .show(ui);
            if clicked(&house) {
                app.ui.mode = Mode::Home;
            }
            let current = MODES.iter().position(|mode| *mode == app.ui.mode);
            // The mode tabs are as wide as their titles, so the menus follow them and the title
            // keeps the rest of the bar. They stand apart as large tabs, in the large regular type,
            // above the menus beside them.
            let mut strip = TabStrip::new(tl!("Mode").to_string()).kind(TabKind::Text).large().sizing(Sizing::Content);
            // On Home no tab is the shown one.
            if let Some(current) = current {
                strip = strip.shown(current);
            }
            // The other modes' labels a step dimmer than the shown one's, lit under the pointer, as production's.
            let tabs = with_env(
                ui,
                |overrides| {
                    overrides.values.set(TextTabLook::Faint);
                },
                |ui| {
                    strip.show_items(ui, &ModeTabs { project_open }, &mut |at, _| {
                        let mode = MODES[*at];
                        let label = match mode {
                            Mode::Home => tl!("Home"),
                            Mode::Import => tl!("Import"),
                            Mode::Edit => tl!("Edit"),
                            Mode::Export => tl!("Export"),
                        };
                        let tab = Tab::new(label.to_string()).text_role(TypeRole::BodyLarge).automation_key(format!("header.mode.{}", mode_key(mode)));
                        if project_open { tab } else { tab.enabled(false).tooltip(needs_project(label)) }
                    })
                },
            );
            for event in tabs.response.events {
                if let CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } = event
                    && project_open
                    && let Some(at) = keys.into_iter().last()
                {
                    // `set_mode` stops the transports before Export, which only previews
                    app.set_mode(MODES[at.min(MODES.len() - 1)]);
                }
            }
            if show_menu_bar {
                MenuBarUi::new(&app.menu_bar).show(ui);
            }
            // Small camera-look button right of Help: freeze the
            // playhead frame and compare looks in a wide window.
            // Our own buttons follow the ClickChat panel language,
            // not the menu (interface) language.
            let panel = crate::panels::clickchat::panel_lang(app);
            let (camera_label, camera_tip, video_edit_label, video_edit_tip) = crate::i18n::in_lang(panel, || {
                (
                    tl!("Camera presets").to_string(),
                    tl!("Compare looks on the current frame, then apply to the range.").to_string(),
                    tl!("Muse video edit").to_string(),
                    tl!("Replace a person, background, or part, or regenerate wrong motion with FLF.").to_string(),
                )
            });
            let camera = Button::new(camera_label)
                .tooltip(camera_tip)
                .enabled(project_open)
                .automation_key("header.cameraPresets")
                .show(ui);
            if clicked(&camera) && project_open {
                app.set_mode(Mode::Edit);
                crate::panels::clickchat::open_camera_window(app);
            }
            // Muse video edit, right beside Camera presets: replace
            // a person/background/part, or regenerate a wrong-motion
            // range with FLF between the neighbouring clips' frames.
            let video_edit = Button::new(video_edit_label)
                .tooltip(video_edit_tip)
                .enabled(project_open)
                .automation_key("header.museVideoEdit")
                .show(ui);
            if clicked(&video_edit) && project_open {
                app.set_mode(Mode::Edit);
                crate::panels::clickchat::open_video_edit_window(app);
            }
        },
        |ui, _| {
            let mut guard = app.borrow_mut();
            let app: &mut FilmcraftApp = &mut guard;
            let ctx = ui.ctx().clone();
            // Support / channel links (user decision 2026-12-18): blue
            // Ko-fi button and red YouTube button replace the old
            // ClickChat header button. Their tooltips are ours, so
            // they follow the ClickChat panel language too.
            let panel = crate::panels::clickchat::panel_lang(app);
            let (kofi_tip, youtube_tip, muse_open_tip, muse_close_tip) = crate::i18n::in_lang(panel, || {
                (
                    tl!("Support on Ko-fi").to_string(),
                    tl!("Janmang Muse Lab on YouTube").to_string(),
                    tl!("Open the Muse web page beside the editor").to_string(),
                    tl!("Close the Muse web page").to_string(),
                )
            });
            let kofi = Button::new("Ko-fi")
                .variant(Variant::PRIMARY)
                .tooltip(kofi_tip)
                .automation_key("header.kofi")
                .show(ui);
            if clicked(&kofi) {
                crate::links::open(app, &ctx, "https://ko-fi.com/janmangmuse");
            }
            let youtube = Button::new("YouTube")
                .variant(Variant::DANGER)
                .tooltip(youtube_tip)
                .automation_key("header.youtube")
                .show(ui);
            if clicked(&youtube) {
                crate::links::open(app, &ctx, "https://www.youtube.com/@janmangmuse");
            }
            // Muse web page: a strip on the right of this full /
            // resizable window only (never in the mini window), so the
            // user can log in and chat beside the editor.
            if app.clickchat_mini_allowed {
                let tip = if app.clickchat_web_open { muse_close_tip } else { muse_open_tip };
                let muse = Button::new("Muse").tooltip(tip).automation_key("header.clickchatWeb").show(ui);
                if clicked(&muse) {
                    app.clickchat_web_open = !app.clickchat_web_open;
                }
            }
            let rows: Vec<CommandRef> = WORKSPACE_ACTIONS.iter().map(|action| CommandRef::new(format!("window.workspace.{action}"))).collect();
            if show_workspace {
            // The workspace lays out the editor's panels; picked on Home, it is the layout the editor opens in.
            let switched = WorkspaceSwitcher::new(&app.workspaces)
                // The name with the workspaces glyph after it, one face that opens the list.
                .kind(SwitcherKind::CapsMark)
                // The header's list shows Reset, Save Changes, Save as New and Edit under the names.
                .actions(SwitcherActions::Inline)
                .commands(rows)
                .automation_keys("header.workspaceName", "header.workspaces")
                .show(ui)
                .switched;
            if let Some(name) = switched {
                app.set_workspace(&name);
            }
            }
            if show_appearance {
            // Appearance Mode: click for the next one (Auto, Light, Dark); the icon shows the current one.
            // The mode the theme selection shows, which a theme picked from any surface sets, not the saved preference.
            let (icon, mode) = match app.theme.shown().mode {
                Some(craft::theme::ModeChoice::System) => ("monitor", tl!("Sync with system")),
                Some(craft::theme::ModeChoice::Light) => ("sun", tl!("Light")),
                _ => ("moon", tl!("Dark")),
            };
            let tip = format!("{}: {mode}", tl!("Appearance Mode"));
            let appearance =
                IconButton::new(IconId::new(icon)).label(tip.clone()).tooltip(tip).glyphs(GlyphRole::Header).automation_key("header.appearance").show(ui);
            let _ =
                craft::ui::menu::Menu::context(tl!("Appearance Mode"), &appearance).show(ui, |ui, _| crate::panels::settings::appearance_context_menu(app, ui));
            if clicked(&appearance) {
                crate::panels::settings::cycle_appearance(app, &ctx);
            }
            }
            quick_actions(app, ui, project_open);
            // Mini window: progress only, always on top, until "Go to
            // full window" there. Sits between Progress (bell) and Full
            // screen. This button alone goes to the mini window; the
            // window's minimize button is a plain taskbar minimize.
            if app.clickchat_mini_allowed {
                let mini = IconButton::new(IconId::new("monitor"))
                    .label(tl!("Mini window").to_string())
                    .tooltip(tl!("Mini window").to_string())
                    .glyphs(GlyphRole::Header)
                    .automation_key("header.clickchatMini")
                    .show(ui);
                if clicked(&mini) && project_open {
                    app.set_mode(Mode::Edit);
                    app.enter_clickchat_mini(&ctx);
                }
            }
            // Settings, always one visible click away: the simple
            // layout hides the menu bar, and AI Integrations consent
            // must never be unreachable.
            let settings = IconButton::new(IconId::new("settings"))
                .label(tl!("Settings").to_string())
                .tooltip(tl!("Settings").to_string())
                .glyphs(GlyphRole::Header)
                .automation_key("header.settings")
                .show(ui);
            if clicked(&settings) {
                let _ = crate::panels::settings::open(app, "general");
            }
            // The end controls stay at the window's right edge
            // whether the Muse page strip is open or not, Full
            // screen with the minimize/maximize/close group it
            // belongs to. Shifting the whole group left of the strip
            // (0.4.3) left Full screen alone a strip's width from
            // its group and squeezed the centred title at 1920 wide;
            // instead the popups these controls open are kept inside
            // the editor area by the popup region (app.rs), and the
            // page steps aside only for what cannot be kept there.
            let full = IconButton::new(IconId::new("maximize_2"))
                .label(tl!("Full screen").to_string())
                .tooltip(tl!("Full screen").to_string())
                .glyphs(GlyphRole::Header)
                .automation_key("header.fullscreen")
                .show(ui);
            if clicked(&full) {
                let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            }
        },
    );
    // The bar only reports its Close button. The close goes the way of File ▸ Exit, so unsaved changes ask first (#5683).
    if bar.close_requested {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// The tooltip of a control that acts on a project while none is open.
fn needs_project(name: &str) -> String {
    tlf!("{name}: open or create a project first", name = name)
}

/// The quick actions: the labelled Export button and Progress. With no project open, Export
/// shows disabled and says why, and Progress shows only while a job runs.
fn quick_actions(app: &mut FilmcraftApp, ui: &mut egui::Ui, project_open: bool) {
    let tip = |name: &str| if project_open { name.to_string() } else { needs_project(name) };
    // The button shows the on look while its popover is open.
    let _quick_open = app.ui.export.quick_open && project_open;
    let quick = Button::new(tl!("Export").to_string())
        .icon(IconId::new("export"))
        .variant(Variant::Custom(EXPORT_PILL))
        .tooltip(tip(tl!("Quick Export")))
        .enabled(project_open)
        .automation_key("header.quickExport")
        .show(ui);
    if project_open {
        crate::panels::export_mode::quick_export(app, ui, &quick.response);
    }
    if project_open || app.background_job_running() {
        progress_button(app, ui);
    }
}

/// Progress: the Export page, where the queue's jobs show.
fn progress_button(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let progress = IconButton::new(IconId::new("bell"))
        .label(tl!("Progress").to_string())
        .tooltip(tl!("Progress").to_string())
        .glyphs(GlyphRole::Header)
        .automation_key("header.notifications")
        .show(ui);
    if clicked(&progress) {
        app.set_mode(Mode::Export);
    }
}
