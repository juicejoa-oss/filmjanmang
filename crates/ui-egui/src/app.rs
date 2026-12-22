use std::sync::mpsc::Receiver;

use super::audio::{AUDIO_RETRY_S, AUDIO_STALL_S};
use super::gpu::{gpu_compositor_unsupported, plan_side};
use super::*;

pub(crate) mod control;
mod files;
mod frame;
mod gpu;
mod input;
mod keys;
mod playback;
mod prefs;
mod textures;
mod window;

impl FilmcraftApp {
    /// Build the app around one shared `FrameServer`, falling back to the default language on an unparsable preference and loading workspaces from the prefs
    /// directory. The theme store opens from the copy of the suite choice the preferences saved.
    pub fn new(session: Session, ctx: &egui::Context) -> Self {
        let frames = Arc::new(FrameServer::new(session.media.clone(), session.services.clone(), session.previews.clone(), FrameServer::default_workers()));
        Self::with_frames(session, frames, ctx)
    }

    /// The app around `frames`, a frame server it shares: Help's private Source monitor shares the window's.
    pub(crate) fn with_frames(mut session: Session, frames: Arc<FrameServer>, ctx: &egui::Context) -> Self {
        session.shortcuts.register_external(menus::external_commands());
        session.shortcuts.register_fixed(crate::framework::fixed_overrides());
        let offer_recovery = !session.recovery_candidates().is_empty();
        let workspace_prefs =
            session.prefs_path.as_ref().and_then(|p| p.parent()).map(|d| dock::WorkspacePrefs::load(&d.join(dock::WORKSPACES_FILE))).unwrap_or_default();
        let remembered_layout = workspace_prefs.last.clone();
        let workspaces = workspace_prefs
            .into_set(&dock::builtin_set())
            .edits(craft::behavior::dock::WorkspaceEdits::UntilSaved)
            .order(craft::behavior::dock::WorkspaceOrder::ByName)
            .deletes(craft::behavior::dock::WorkspaceDeletes::Current);
        // a layout remembered for a workspace in use that names none is no edit of the set; it stays as written
        let unrestored_layout = remembered_layout.filter(|_| workspaces.current().is_none());
        // The code of the saved language (`system` resolved); `i18n::apply_language` installs its fonts, and
        // falls back to English when none cover it, on the first logic pass.
        let language = i18n::code(i18n::pref_lang(&session.prefs.general.interface_language, &HostHooks::default())).to_owned();
        // A session whose preferences are not persisted (tests, a run with no data folder) keeps its theme
        // selection to itself rather than sharing the suite folder with every suite app on the machine.
        let theme = appearance::open_store(&session.prefs.appearance.last_suite, ctx, session.prefs_path.is_none());
        Self {
            session,
            script_practice: None,
            fired: Vec::new(),
            fallback_suppress: (0, 0),
            edit_marks: Default::default(),
            key_moves: Default::default(),
            line_grabs: Default::default(),
            volumes_drag: None,
            corner_drag: None,
            holds: Default::default(),
            pending_relink: None,
            relink_pick: None,
            pending_import: Vec::new(),
            no_project: None,
            offer_recovery,
            control: None,
            resizes: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            control_listener: None,
            #[cfg(not(target_arch = "wasm32"))]
            file_panels: None,
            menu_bar: Default::default(),
            native_menu: None,
            intake: None,
            os_requests: None,
            os_files: Default::default(),
            quit_frame: None,
            color_panel: Default::default(),
            color_panel_slot: None,
            hosted_color_panel: Default::default(),
            save_prompt: None,
            history_prompt: None,
            forms: Default::default(),
            mask_pen: None,
            eyedropper: Default::default(),
            graphics_tools: Default::default(),
            theme,
            catalog_cache: None,
            command_states: craft::ui::contract::Tracked::new(Default::default()),
            template_watch: craft::platform::watch::FileWatch::new(craft::host::Wake::new({
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            })),
            ui: UiState { language, ..UiState::default() },
            clickchat: Default::default(),
            clickchat_mini: false,
            clickchat_mini_allowed: false,
            clickchat_mini_restore_size: None,
            clickchat_mini_restore_maximized: false,
            clickchat_mini_entered_at: 0.0,
            clickchat_web_open: false,
            clickchat_web_width: 0.0,
            clickchat_header_hover_since: None,
            clickchat_start_mini: false,
            clickchat_last_press: None,
            #[cfg(windows)]
            clickchat_webview: None,
            #[cfg(windows)]
            clickchat_webcontext: None,
            clickchat_webview_failed: false,
            clickchat_webview_dark: None,
            clickchat_webview_rect: None,
            clickchat_webview_visible: false,
            clickchat_header_height: 40.0,
            clickchat_status_height: 24.0,
            #[cfg(windows)]
            clickchat_tray: None,
            #[cfg(windows)]
            clickchat_tray_ids: None,
            clickchat_tray_failed: false,
            clickchat_quit_ask: false,
            // Kept for the readers listed at these fields in `FilmcraftApp`; remove when they migrate
            hooks: HostHooks::default(),
            auto: Default::default(),
            frames,
            scope_worker: scope_worker::ScopeWorker::new(),
            playback: Playback { speed: 1.0, ..Default::default() },
            source_playback: Default::default(),
            audio: None,
            scrub_out: None,
            scrub_rate: None,
            scrub_sequence: None,
            scrub: Default::default(),
            dialog: None,
            system_info: None,
            updates_rt: Default::default(),
            native_dialog: None,
            textures: HashMap::new(),
            thumb_used: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            agents: Default::default(),
            control_notice: None,
            control_status: None,
            dock_live: Arc::new(dock::Workspace::new(dock::Layout::default())),
            dock_specs: craft::ui::contract::Tracked::new(dock_ui::FilmSpecs::default()),
            dock_windows: Vec::new(),
            dock_id: None,
            dock_float_space: None,
            dock_focus: None,
            dock_focus_pass: None,
            dock_raise: None,
            dock_raise_pass: None,
            dock_key_focus: None,
            dock_frame_input: false,
            dock_last_frame_input: false,
            control_input_only: false,
            engine_call: false,
            native_window_focused: None,
            synthetic_pass: false,
            clock_start: web_time::Instant::now(),
            ui_clock: 0.0,
            ui_clock_offset: None,
            #[cfg(test)]
            test_now: None,
            loudness: None,
            status_seen: (String::new(), 0.0),
            monitor_inexact: false,
            monitor_asked: HashMap::new(),
            program_shown: None,
            ui_error: None,
            graphics_notice: None,
            notice: None,
            shortcuts_notice: None,
            panic_next_frame: false,
            quit_confirmed: false,
            fonts_ready: false,
            font_source: appearance::FontSource::default(),
            timeline_view_of: None,
            window_files: Vec::new(),
            timeline_view_last: None,
            timeline_setup: None,
            timeline_setup_unsaved: false,
            fps: 60.0,
            last_time: 0.0,
            tl: Default::default(),
            meters: Default::default(),
            media_search: Default::default(),
            transcript_cache: Default::default(),
            gpu: None,
            watched_render: None,
            steady_texts: Default::default(),
            applied_prefs: None,
            hindi_pref_save_error: None,
            applied_ui_scale: None,
            workspace_restored: false,
            unrestored_layout,
            workspaces,
        }
    }

    /// Shows Home with no project open: the session's project is the empty one it holds in a project's place until New
    /// Project, Open, the demo or media added to it opens one.
    pub fn show_home_without_project(&mut self) {
        self.no_project = Some(self.session.document_epoch);
        self.ui.mode = state::Mode::Home;
    }

    /// Whether a project is open: false while the session holds only the empty project of the launch screen or of a
    /// closed project, unchanged. Any change to it (media, a bin, a sequence) makes it a project.
    pub fn project_open(&self) -> bool {
        self.no_project.is_none_or(|epoch| {
            epoch != self.session.document_epoch || !self.session.project.items.is_empty() || self.session.is_dirty() || self.session.path.is_some()
        })
    }

    /// Whether a background job (an export, a render, a media job) is still running.
    pub(crate) fn background_job_running(&self) -> bool {
        self.session.jobs.iter().any(|job| !job.progress.finished.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Notes a project that opened since the last pass while none was open, however it opened (a Home card, a menu,
    /// a dropped file, the automation interface): from Home, the editor shows it.
    pub(crate) fn settle_project_open(&mut self) {
        if self.no_project.is_some() && self.project_open() {
            self.no_project = None;
            if self.ui.mode == state::Mode::Home {
                self.ui.mode = state::Mode::Edit;
            }
        }
    }

    /// The relink command and params of the relink pick that is open, waiting for its answer.
    pub fn pending_relink(&self) -> Option<&(String, serde_json::Value)> {
        self.pending_relink.as_ref()
    }

    /// The relink command and params of the web Locate pick that the browser file with handle `key` answered (taken
    /// once); `None` for any other file, such as one dropped while the pick was open.
    pub fn take_relink_pick(&mut self, key: u64) -> Option<(String, serde_json::Value)> {
        let (_, command, params) = self.relink_pick.take_if(|(picked, _, _)| *picked == key)?;
        Some((command, params))
    }

    /// The bin File ▸ Import's picker asked for when the browser file with handle `key` came from it (taken once);
    /// `None` for a dropped file.
    pub fn take_pending_import(&mut self, key: u64) -> Option<filmcraft_project::BinId> {
        let at = self.pending_import.iter().position(|(picked, _)| *picked == key)?;
        Some(self.pending_import.remove(at).1)
    }

    /// Install the interface fonts from `source` instead of this build's and system's faces.
    pub fn with_font_source(mut self, source: appearance::FontSource) -> Self {
        self.font_source = source;
        self
    }

    /// Forward browser picks and drops to the window's file intake.
    pub fn with_intake(mut self, sender: craft::platform::open::IntakeSender) -> Self {
        self.intake = Some(sender);
        self
    }

    /// Act on what the OS asks of the app from outside: files to open and Quit.
    pub fn with_os_requests(mut self, intake: std::rc::Rc<craft::platform::open::FileIntake>) -> Self {
        self.os_requests = Some(intake);
        self
    }

    /// Serve the automation interface from `rx`.
    pub fn with_control(mut self, rx: Receiver<craft::automation::ControlRequest>) -> Self {
        self.control = Some(craft::automation::ControlChannel::new(rx));
        self
    }

    /// Keep the control server running for as long as the app lives.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_control_listener(mut self, listening: craft::automation::server::Listening) -> Self {
        self.control_listener = Some(listening);
        self
    }

    /// The file panels the frame pumps with the main window as their parent.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_file_panels(mut self, panels: craft::dialogs::service::FilePanels) -> Self {
        self.file_panels = Some(panels);
        self
    }

    /// Whether the startup recovery offer is shown (`--no-recover` turns it off).
    pub fn with_offer_recovery(mut self, offer: bool) -> Self {
        self.offer_recovery = offer;
        self
    }

    /// Isolate an automation-owned app from native keyboard, pointer, drop and menu input.
    /// Window close/quit and screenshot delivery remain available.
    pub fn with_control_input_only(mut self, rx: Receiver<craft::automation::ControlRequest>) -> Self {
        self.control_input_only = true;
        self.with_control(rx)
    }

    /// `--control` was given but the control server is not serving: keep the reason available to
    /// the status bar (drawn whenever it is idle), where a user or an agent can see it (#3436).
    pub fn with_control_notice(mut self, notice: crate::ControlNotice) -> Self {
        self.control_notice = Some(notice);
        self
    }

    pub fn services(&self) -> Arc<dyn Services> {
        self.session.services.clone()
    }

    /// Time used by logic-only ticks, playback and deadlines.
    ///
    /// The host clock is authoritative (egui's `InputState::time` is stale during
    /// `Context::run_logic`), but an egui pass's reported time can be ahead of it: deterministic
    /// harnesses step a simulated clock without sleeping. Taking the later value keeps those
    /// runs deterministic while a hidden tick still moves on the monotonic host clock.
    pub(crate) fn now(&self) -> f64 {
        #[cfg(test)]
        if let Some(now) = self.test_now {
            return now;
        }
        let host = self.clock_start.elapsed().as_secs_f64();
        let host = self.ui_clock_offset.map_or(host, |offset| host + offset);
        host.max(self.ui_clock)
    }

    /// Override `now()` with a deterministic value for tests; compiled only under `cfg(test)`.
    #[cfg(test)]
    pub(crate) fn set_now_for_test(&mut self, now: f64) {
        self.test_now = Some(now);
    }

    /// Rebuild the frame server if the session's media pool was replaced (e.g. project opened).
    fn sync_pool(&mut self) {
        if !Arc::ptr_eq(&self.frames.pool, &self.session.media) || !Arc::ptr_eq(&self.frames.previews, &self.session.previews) {
            self.frames = Arc::new(FrameServer::new(
                self.session.media.clone(),
                self.session.services.clone(),
                self.session.previews.clone(),
                FrameServer::default_workers(),
            ));
            // a new server starts with raw 16-bit planes off: keep what the live compositor takes
            self.frames.set_raw_16bit(self.gpu.as_ref().is_some_and(|g| g.compositor.uploads_raw_16bit()));
            self.textures.clear();
            self.thumb_used.clear();
            self.tl.reset_media_caches();
            // the new frame server needs the Memory settings
            self.applied_prefs = None;
        }
    }

    pub fn status(&mut self, s: impl Into<String>) {
        self.ui.status = s.into();
    }

    /// Allow ClickChat mini mode (the desktop host allows it for a
    /// person's launch; tests and agent launches do not).
    pub fn set_clickchat_mini_allowed(&mut self, on: bool) {
        self.clickchat_mini_allowed = on;
    }

    /// Start in the mini window (`--clickchat-mini`): the agent
    /// launched the app to work by chat while it was not running.
    pub fn set_clickchat_start_mini(&mut self, on: bool) {
        self.clickchat_start_mini = on;
        if on {
            self.clickchat_mini_allowed = true;
        }
    }

    /// Minimize the full window into the mini window: the same window
    /// shrinks to an always-on-top progress-only view (which agent,
    /// queue progress, how much work). Nothing else of the panel shows.
    pub fn enter_clickchat_mini(&mut self, ctx: &egui::Context) {
        if self.clickchat_mini || !self.clickchat_mini_allowed || self.control_input_only {
            return;
        }
        let (inner_rect, maximized) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().maximized));
        if let Some(rect) = inner_rect
            && rect.width() > 500.0
        {
            self.clickchat_mini_restore_size = Some(rect.size());
        }
        self.clickchat_mini_restore_maximized = maximized.unwrap_or(false);
        self.clickchat_mini = true;
        self.clickchat_mini_entered_at = ctx.input(|i| i.time);
        // The web page belongs to the full window only.
        self.hide_clickchat_webview();
        for command in [
            egui::ViewportCommand::Fullscreen(false),
            egui::ViewportCommand::Maximized(false),
            egui::ViewportCommand::Minimized(false),
            egui::ViewportCommand::WindowLevel(egui::viewport::WindowLevel::AlwaysOnTop),
            egui::ViewportCommand::InnerSize(egui::vec2(400.0, 340.0)),
            egui::ViewportCommand::Focus,
        ] {
            ctx.send_viewport_cmd(command);
        }
        ctx.request_repaint();
    }

    /// Keep the mini window at its fixed size. Sending fullscreen-off,
    /// maximized-off and the inner size in one batch is not enough on
    /// Windows: while the window is still maximized (or restoring from
    /// minimized) the size command is dropped, leaving a screen-wide
    /// mini window whose right-hand window-switch buttons sit off
    /// screen. So re-check every pass and apply one step at a time —
    /// leave fullscreen, then un-maximize, then set the size — until
    /// the window really is 400x340. A mini window the user minimized
    /// to the taskbar is left alone.
    fn enforce_clickchat_mini_geometry(&self, ctx: &egui::Context) {
        if !self.clickchat_mini {
            return;
        }
        // Only while the window settles after entering mini mode.
        // Enforcing forever would fight the user's own dragging and
        // resizing, and a size the OS reports slightly differently
        // (DPI rounding) would re-send the command every frame.
        if ctx.input(|i| i.time) - self.clickchat_mini_entered_at > 10.0 {
            return;
        }
        let (inner_rect, maximized, fullscreen, minimized) =
            ctx.input(|i| (i.viewport().inner_rect, i.viewport().maximized, i.viewport().fullscreen, i.viewport().minimized));
        if minimized == Some(true) {
            return;
        }
        if fullscreen == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            ctx.request_repaint();
            return;
        }
        if maximized == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.request_repaint();
            return;
        }
        let target = egui::vec2(400.0, 340.0);
        let size_ok = inner_rect.is_some_and(|rect| (rect.width() - target.x).abs() <= 8.0 && (rect.height() - target.y).abs() <= 8.0);
        if !size_ok {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::viewport::WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
            ctx.request_repaint();
        }
    }

    /// Go from the mini window back to the full editor window.
    pub fn exit_clickchat_mini(&mut self, ctx: &egui::Context) {
        if !self.clickchat_mini {
            return;
        }
        self.clickchat_mini = false;
        let size = self.clickchat_mini_restore_size.take().unwrap_or_else(|| egui::vec2(1280.0, 800.0));
        for command in [
            egui::ViewportCommand::WindowLevel(egui::viewport::WindowLevel::Normal),
            egui::ViewportCommand::Resizable(true),
            egui::ViewportCommand::Minimized(false),
            egui::ViewportCommand::InnerSize(size),
            egui::ViewportCommand::Focus,
        ] {
            ctx.send_viewport_cmd(command);
        }
        if self.clickchat_mini_restore_maximized {
            self.clickchat_mini_restore_maximized = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        ctx.request_repaint();
    }

    /// Give the keyboard back to the editor. The Muse page is a child
    /// WebView2 window: once it has keyboard focus, Delete/Space go to
    /// the chat input even after clicking a clip (the mouse still
    /// lands in the editor, which makes it look like the keys are
    /// broken). `ViewportCommand::Focus` only foregrounds the
    /// top-level window, which is already foreground, so it does not
    /// move keyboard focus off the child view — wry's `focus_parent`
    /// is the call that does.
    fn focus_editor_keyboard(&self, ctx: &egui::Context) {
        #[cfg(windows)]
        if let Some(webview) = &self.clickchat_webview {
            let _ = webview.focus_parent();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Hide the Muse web page (mini mode, or closed in the full window).
    /// Only on the visible→hidden transition: touching the child view
    /// every frame steals keyboard focus from the editor.
    fn hide_clickchat_webview(&mut self) {
        if !self.clickchat_webview_visible {
            return;
        }
        self.clickchat_webview_visible = false;
        #[cfg(windows)]
        if let Some(webview) = &self.clickchat_webview {
            // Hand the keyboard to the parent before hiding, or the
            // hidden child keeps it and the editor stays key-deaf.
            let _ = webview.focus_parent();
            let _ = webview.set_visible(false);
        }
    }

    /// Keep the full window's right-hand Muse web page in place:
    /// create the child WebView2 view on first use (login persists in
    /// its own data folder), then track the reserved right-hand strip.
    /// Never called in mini mode.
    #[cfg(windows)]
    fn ensure_clickchat_webview(&mut self, frame: &eframe::Frame, rect: egui::Rect) {
        if self.clickchat_webview_failed {
            return;
        }
        let bounds = wry::Rect {
            position: wry::dpi::LogicalPosition::new(rect.min.x as f64, rect.min.y as f64).into(),
            size: wry::dpi::LogicalSize::new(rect.width().max(50.0) as f64, rect.height().max(50.0) as f64).into(),
        };
        // The page follows the editor's appearance: a dark editor gets a
        // dark page background (no white slab beside the panels), a light
        // editor a light one. Text starts at 90% so more of the chat fits
        // the narrow strip; Ctrl +/- in the page still adjusts it.
        let dark = self.theme.shown().mode != Some(craft::theme::ModeChoice::Light);
        let background = if dark { (24, 24, 24, 255) } else { (245, 245, 245, 255) };
        let theme = if dark { wry::Theme::Dark } else { wry::Theme::Light };
        if let Some(webview) = &self.clickchat_webview {
            // Only real changes: set_bounds/set_visible every frame lets
            // the child WebView2 keep taking keyboard focus back, so keys
            // (Delete above all) never reach the editor after a click.
            let rect_changed = self.clickchat_webview_rect.is_none_or(|old| {
                (old.min.x - rect.min.x).abs() > 0.5
                    || (old.min.y - rect.min.y).abs() > 0.5
                    || (old.width() - rect.width()).abs() > 0.5
                    || (old.height() - rect.height()).abs() > 0.5
            });
            if rect_changed {
                let _ = webview.set_bounds(bounds);
                self.clickchat_webview_rect = Some(rect);
            }
            if !self.clickchat_webview_visible {
                let _ = webview.set_visible(true);
                self.clickchat_webview_visible = true;
            }
            if self.clickchat_webview_dark != Some(dark) {
                use wry::WebViewExtWindows;
                let _ = webview.set_background_color(background);
                let _ = webview.set_theme(theme);
                self.clickchat_webview_dark = Some(dark);
            }
            return;
        }
        if self.clickchat_webcontext.is_none() {
            let data_dir = std::env::var_os("LOCALAPPDATA")
                .map(|base| std::path::PathBuf::from(base).join("ClickChatVideo").join("webview2"));
            self.clickchat_webcontext = Some(wry::WebContext::new(data_dir));
        }
        let Some(context) = &mut self.clickchat_webcontext else { return };
        use wry::WebViewBuilderExtWindows;
        match wry::WebViewBuilder::new_with_web_context(context)
            .with_url("https://muse.ai/")
            .with_bounds(bounds)
            .with_background_color(background)
            .with_theme(theme)
            .with_hotkeys_zoom(true)
            .build_as_child(frame)
        {
            Ok(webview) => {
                let _ = webview.zoom(0.9);
                self.clickchat_webview_dark = Some(dark);
                self.clickchat_webview_rect = Some(rect);
                self.clickchat_webview_visible = true;
                self.clickchat_webview = Some(webview);
            }
            Err(e) => {
                log::warn!("ClickChat web page failed: {e}");
                self.clickchat_webview_failed = true;
            }
        }
    }

    #[cfg(not(windows))]
    fn ensure_clickchat_webview(&mut self, _frame: &eframe::Frame, _rect: egui::Rect) {}

    /// Create the Windows tray icon once: click it for the full
    /// window, or use its menu for full / mini / Muse web page / quit.
    #[cfg(windows)]
    fn ensure_clickchat_tray(&mut self) {
        if self.clickchat_tray.is_some() || self.clickchat_tray_failed {
            return;
        }
        use tray_icon::menu::{Menu, MenuItem};
        let show = MenuItem::new(tl!("Show full window"), true, None);
        let mini = MenuItem::new(tl!("Mini window"), true, None);
        let web = MenuItem::new(tl!("Muse web page"), true, None);
        let quit = MenuItem::new(tl!("Quit"), true, None);
        let ids = [show.id().clone(), mini.id().clone(), web.id().clone(), quit.id().clone()];
        let menu = Menu::new();
        if menu.append_items(&[&show, &mini, &web, &quit]).is_err() {
            self.clickchat_tray_failed = true;
            return;
        }
        let icon = image::load_from_memory(include_bytes!("../../../assets/app-icon/clickchat-256.png"))
            .map(|img| img.resize(64, 64, image::imageops::FilterType::Triangle).to_rgba8())
            .ok()
            .and_then(|rgba| {
                let (w, h) = rgba.dimensions();
                tray_icon::Icon::from_rgba(rgba.into_raw(), w, h).ok()
            });
        let mut builder = tray_icon::TrayIconBuilder::new().with_tooltip("FilmJanMang").with_menu(Box::new(menu));
        if let Some(icon) = icon {
            builder = builder.with_icon(icon);
        }
        match builder.build() {
            Ok(tray) => {
                self.clickchat_tray = Some(tray);
                self.clickchat_tray_ids = Some(ids);
            }
            Err(e) => {
                log::warn!("ClickChat tray icon failed: {e}");
                self.clickchat_tray_failed = true;
            }
        }
    }

    #[cfg(not(windows))]
    fn ensure_clickchat_tray(&mut self) {}

    /// Act on tray icon clicks and menu picks. Runs on logic passes
    /// too, so the tray still works while the window is hidden.
    #[cfg(windows)]
    fn poll_clickchat_tray(&mut self, ctx: &egui::Context) {
        use tray_icon::menu::MenuEvent;
        let mut show_full = false;
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            if let tray_icon::TrayIconEvent::Click { button: tray_icon::MouseButton::Left, button_state: tray_icon::MouseButtonState::Up, .. } = event {
                show_full = true;
            }
        }
        let mut action = None;
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(ids) = &self.clickchat_tray_ids
                && let Some(at) = ids.iter().position(|id| *id == event.id)
            {
                action = Some(at);
            }
        }
        if show_full || action == Some(0) {
            if self.clickchat_mini {
                self.exit_clickchat_mini(ctx);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        } else if action == Some(1) {
            if self.ui.mode == state::Mode::Edit {
                self.enter_clickchat_mini(ctx);
            }
        } else if action == Some(2) {
            // The web page lives in the full window only.
            if self.clickchat_mini {
                self.exit_clickchat_mini(ctx);
                self.clickchat_web_open = true;
            } else {
                self.clickchat_web_open = !self.clickchat_web_open;
            }
            ctx.request_repaint();
        } else if action == Some(3) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    #[cfg(not(windows))]
    fn poll_clickchat_tray(&mut self, _ctx: &egui::Context) {}
}

impl FilmcraftApp {
    /// Applies the saved interface language once: `apply_language` installs its fonts and falls
    /// back to English when none cover it. The UI pass waits for it.
    fn logic_theme(&mut self, ctx: &egui::Context) {
        if self.fonts_ready {
            return;
        }
        let code = self.session.prefs.general.interface_language.clone();
        i18n::apply_language(self, ctx, &code);
        self.fonts_ready = true;
        ctx.request_repaint();
    }

    /// Advance the monotonic host clock and the smoothed frame rate, returning the pass time and
    /// the seconds since the previous call (0 when that is not a positive finite number).
    /// Hidden playback is marked so a hidden window's skipped frames are not counted as drops.
    fn logic_clock(&mut self, ctx: &egui::Context) -> (f64, f32) {
        // Monotonic host time. Native and web both call logic once per layout pass and through
        // `run_logic` while hidden; `ctx.input(i.time)` is stale in that second case.
        let now = self.now();
        let dt = (now - self.last_time) as f32;
        let dt = if dt > 0.0 && dt.is_finite() { dt } else { 0.0 };
        if dt > 0.0 {
            self.fps = self.fps * 0.9 + (1.0 / dt).min(480.0) * 0.1;
        }
        self.last_time = now;
        if self.playback.playing && ctx.input(|i| i.viewport().visible()) == Some(false) {
            // Nothing is shown while the window is hidden: not a dropped frame.
            self.playback.hidden = true;
        }
        (now, dt)
    }

    /// Background queues and idempotent deadlines that are safe on every logic call.
    fn logic_background(&mut self, ctx: &egui::Context, now: f64) {
        self.frames.set_context(ctx);
        self.frames.pump(std::time::Duration::from_millis(if self.playback.playing { 24 } else { 40 }));
        self.session.poll_persistence();
        panels::trim_monitor::advance_at(self, now);
        if self.session.trim_play.active() {
            ctx.request_repaint();
        }
        if self.session.persistence.is_some() && self.session.is_dirty() {
            // Keep polling the auto-save worker (status, "also save the project" results) while hidden.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        self.sync_pool();
        // a frame server rebuilt by sync_pool (another project opened) gets its wake-up now: no
        // poll asks for the next frame, so its finished frames would wait for the mouse (#2438 review)
        self.frames.set_context(ctx);
        updates_ui::tick(self, ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_media_refresh(ctx, now);
    }

    /// Apply engine events that change the active sequence/view, toast or project.
    fn logic_session_events(&mut self) {
        for ev in self.session.drain_events() {
            match ev {
                filmcraft_engine::Event::OpenSequence(_) => {
                    // show the sequence with its own view (or fitted, the first time)
                    self.timeline_view_of = None;
                    self.ui.dock.restore_timeline();
                    let _ = self.apply_dock(craft::behavior::dock::Action::activate(PanelKind::Timeline));
                }
                filmcraft_engine::Event::OpenSource(_) | filmcraft_engine::Event::CueSource(_) => {
                    // a project clip in Source replaces Help's example
                    panels::script::close_example(self);
                    let cue = matches!(ev, filmcraft_engine::Event::CueSource(_));
                    let focused = self.ui.focused;
                    // a closed Source panel reopens, and another panel's maximize would hide it
                    if !cue && self.ui.keys.maximized.is_some_and(|p| p != PanelKind::Source) {
                        self.ui.keys.maximized = None;
                    }
                    self.show_panel(PanelKind::Source);
                    // an opened clip takes the keys too, so Space plays it (#3669): key focus moves
                    // into Source's group for one pass; a cue leaves it where it was
                    if cue {
                        let _ = self.apply_dock(craft::behavior::dock::Action::activate(focused));
                        self.ui.focused = focused;
                    } else {
                        self.dock_focus = Some(PanelKind::Source);
                    }
                }
                filmcraft_engine::Event::RevealInProject(item) => self.reveal_in_project(item),
                filmcraft_engine::Event::Toast { message, .. } => self.status(message),
                filmcraft_engine::Event::ProjectChanged { .. } => {}
            }
        }
    }

    /// Run one logic pass in order: retain the later UI clock, poll the native dialog, apply the
    /// logic subsystems (meters and voice-over, the control channel, the commands the framework
    /// fired), advance playback and poll jobs. Safe on hidden logic-only callbacks.
    pub fn logic_inner(&mut self, ctx: &egui::Context) {
        if self.clickchat_mini_allowed && !self.control_input_only {
            self.poll_clickchat_tray(ctx);
        }
        // The mini window shows in exactly two cases: the user turned
        // mini mode on themselves (header button, tray), or the app
        // was launched with `--clickchat-mini` because an agent
        // started work by chat while it was not running. A running
        // full window never converts on its own — not while the user
        // watches it, and not when they switch to another app with
        // the full window behind it; the panel shows the result when
        // they come back. The window's minimize button is a plain
        // Windows minimize to the taskbar, so the two are never
        // confused. Keep a slow tick so queue results are noticed
        // (and auto-applied) even while the window is hidden.
        if self.clickchat_mini_allowed && !self.control_input_only && self.ui.mode == state::Mode::Edit {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            // Poll even when the ClickChat panel is closed, so a
            // chat-created job's result is applied without the panel.
            panels::clickchat::poll_bridge(self, ctx);
            self.enforce_clickchat_mini_geometry(ctx);
        }
        if self.clickchat_start_mini && !self.control_input_only {
            self.clickchat_start_mini = false;
            self.enter_clickchat_mini(ctx);
        }
        // Remember the pass's clock before anything reads `now()`. A hidden logic-only tick keeps
        // the last UI time (which is stale there), so `now()` never runs behind the host clock.
        self.ui_clock = self.ui_clock.max(ctx.input(|i| i.time));
        // a native file dialog's answer first, so the panels draw what it chose (#260)
        self.poll_native_dialog(ctx);
        // A monitor sets its scrub flag only while it paints a picture. Drop it once the drag has
        // ended, so a monitor that stopped painting (hidden, no picture) cannot hold thumbnails back.
        if !ctx.input(|i| i.pointer.primary_down()) {
            for monitor in &mut self.ui.monitors {
                monitor.editing_picture = false;
            }
        }
        self.logic_theme(ctx);
        let (now, dt) = self.logic_clock(ctx);
        panels::meters::step(self, ctx, dt);
        panels::voiceover::step(self);
        self.theme.sync();
        appearance::save_accepted(self);
        self.drain_control(ctx);
        self.handle_shortcuts(ctx);
        self.logic_background(ctx, now);
        self.logic_session_events();
        self.logic_os_requests(ctx);
        self.advance_playback(ctx);
        // Help's example plays in its private monitor while that shows in Source.
        if panels::script::with_example_monitor(self, |preview| preview.advance_source_playback(ctx)).is_none() {
            self.advance_source_playback(ctx);
        }
        self.poll_jobs(ctx);
    }

    /// Draw one real UI pass. Establish the UI clock offset once, run first-pass input handling
    /// and draw panels under a panic guard.
    fn ui_inner(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.ui_clock_offset.is_none() {
            let egui_time = ui.ctx().input(|input| input.time);
            if egui_time.is_finite() {
                let host = self.clock_start.elapsed().as_secs_f64();
                // Never move host time backwards when a harness clock starts behind it; the host
                // clock stays authoritative in that case.
                self.ui_clock_offset = Some((egui_time - host).max(0.0));
            }
        }
        if !self.fonts_ready {
            ui.ctx().request_repaint();
            return;
        }
        if self.clickchat_mini_allowed && !self.control_input_only {
            self.ensure_clickchat_tray();
        }
        if self.clickchat_quit_ask {
            // Quit confirmation (window close or tray Quit, clean
            // project). Confirming disconnects the agent on exit.
            let ctx = ui.ctx().clone();
            let mut answer = None;
            egui::Window::new(tl!("Quit FilmJanMang?"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(&ctx, |ui| {
                    ui.label(tl!("The agent connection will be disconnected."));
                    ui.horizontal(|ui| {
                        if ui.button(tl!("Quit")).clicked() {
                            answer = Some(true);
                        }
                        if ui.button(tl!("Cancel")).clicked() {
                            answer = Some(false);
                        }
                    });
                });
            if let Some(quit) = answer {
                self.clickchat_quit_ask = false;
                if quit {
                    self.quit_confirmed = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.clickchat_mini {
            // Progress only; no web page in the mini window, and the
            // full editor is not drawn at all.
            self.hide_clickchat_webview();
            // The mini window's top row mirrors the full window's
            // top-right window-switch buttons: mini (selected),
            // full screen, minimize, restore, close.
            let ctx = ui.ctx().clone();
            self.enforce_clickchat_mini_geometry(&ctx);
            match panels::clickchat::show_mini(self, ui) {
                panels::clickchat::MiniAction::None => {}
                // The mini window has no native title bar to grab, so
                // its top bar drags the window itself.
                panels::clickchat::MiniAction::Drag => ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag),
                panels::clickchat::MiniAction::FullWindow => self.exit_clickchat_mini(&ctx),
                panels::clickchat::MiniAction::Fullscreen => {
                    self.exit_clickchat_mini(&ctx);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                }
                // Stay in mini mode while minimized to the taskbar;
                // restoring brings the mini window back.
                panels::clickchat::MiniAction::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                panels::clickchat::MiniAction::Close => {
                    // Leave mini first so the quit confirmation shows
                    // in the full window.
                    self.exit_clickchat_mini(&ctx);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            self.control_after_pass(&ctx);
            return;
        }
        let tag = i18n::bcp47(i18n::lang());
        frame.set_ui_language(Some(tag.as_str()));
        let ctx = ui.ctx().clone();
        if ctx.current_pass_index() == 0 {
            // Whether this frame's input carries a control client's injected input (or the window takes control input
            // only): what it clicks or types is an agent's or a script's. Later passes of the same frame get no new
            // input, so they keep the first pass's answer.
            self.synthetic_pass = self.control_input_only || craft::ui::runtime::windows::WindowHost::of(&ctx).injected_pass();
            // Setup and fresh-input handling happen where `RawInput::events` are available. Pass 1+
            // has no new events and must not re-run a click, shortcut or drop.
            self.apply_prefs(&ctx);
            self.keep_timeline_setup(ctx.input(|i| i.pointer.any_down()), false);
            self.sync_timeline_view();
            self.ui.script.sync_project(&self.session.project_instance, &self.session.state.script_tabs);
            self.ui.project_panel.sync_project(&self.session.project_instance);
            panels::metadata::follow_selection(self, &ctx);
            self.handle_drops(&ctx);
            menu_model::sync(self, &ctx);
            self.scrub_audio(&ctx);
        }
        // The Muse web page lives only here, in the full / resizable
        // window: when open it takes a strip on the right and the
        // editor lays out in what remains.
        let web_rect = if self.clickchat_web_open && self.clickchat_mini_allowed && !self.control_input_only {
            let full = ui.max_rect();
            let width = (full.width() * 0.28).clamp(340.0, 460.0).min((full.width() - 640.0).max(0.0));
            // The strip starts below the header and ends above the
            // status bar: the header spans the whole window width, so
            // the centred document title and the caption buttons at
            // the right edge stay put whether the page is open or not.
            let top = full.min.y + self.clickchat_header_height;
            let bottom = if self.ui.show_status_bar { full.max.y - self.clickchat_status_height } else { full.max.y };
            (width >= 200.0 && bottom > top).then(|| {
                egui::Rect::from_min_max(egui::pos2(full.max.x - width, top), egui::pos2(full.max.x, bottom))
            })
        } else {
            None
        };
        // A press on the editor side takes the keyboard back from the
        // child web page: mouse clicks land here either way, but without
        // this the page keeps key focus and Delete/Space go to the chat.
        // It also drops egui widget focus (a text field like the
        // Project search box or the instruction input, a button, a
        // slider): clicking a clip is not typing, and a field or
        // control that keeps focus eats Space/Delete. This runs
        // before the frame draws, so a press that lands in a text
        // field or on a control still focuses it in the same pass.
        if ctx.current_pass_index() == 0
            && ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
            && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
        {
            self.clickchat_last_press = Some(pos);
        }
        if ctx.current_pass_index() == 0
            && ctx.input(|i| {
                (i.pointer.button_pressed(egui::PointerButton::Primary) || i.pointer.button_pressed(egui::PointerButton::Secondary))
                    && i.pointer.interact_pos().is_some_and(|pos| web_rect.is_none_or(|rect| !rect.contains(pos)))
            })
        {
            if let Some(focused) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(focused));
            }
            self.focus_editor_keyboard(&ctx);
        }
        // The child web page is a native window above everything egui
        // draws, so a popup that opens under its strip is clipped
        // behind it and looks dead. The header icons stay at the
        // window's right edge, and the frame below runs with a popup
        // region of the editor area left of the strip, so the
        // workspace list, Quick Export and dock panel menus open
        // leftwards inside the editor and the page stays put. What
        // the region cannot keep out of the strip still makes the
        // page step aside until it closes: dialogs and egui popups
        // (no placement to limit), and a header icon's tooltip,
        // which opens under the strip — after the pointer dwells on
        // the header's end controls, the page steps aside so the
        // tooltip can be read, and returns when the pointer leaves.
        self.clickchat_web_width = web_rect.map_or(0.0, |rect| rect.width());
        let tooltip_hold = match web_rect {
            Some(rect) => {
                let now = ctx.input(|i| i.time);
                let in_zone = ctx.input(|i| {
                    i.pointer
                        .hover_pos()
                        .is_some_and(|pos| pos.y < self.clickchat_header_height && pos.x > rect.min.x - 760.0)
                });
                if in_zone {
                    let since = *self.clickchat_header_hover_since.get_or_insert(now);
                    if now - since < 0.4 {
                        ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    }
                    now - since >= 0.4
                } else {
                    self.clickchat_header_hover_since = None;
                    false
                }
            }
            None => {
                self.clickchat_header_hover_since = None;
                false
            }
        };
        let popup_open = tooltip_hold
            || egui::Popup::is_any_open(&ctx)
            || craft::ui::contract::overlay::any_open(&ctx, craft::ui::contract::overlay::OpenFilter::Modal)
            || self.dialog.is_some();
        match web_rect.filter(|_| !popup_open) {
            Some(rect) => {
                self.ensure_clickchat_webview(frame, rect);
                if self.clickchat_webview_failed || !cfg!(windows) {
                    // No child web view here: say so in the strip instead
                    // of leaving it blank.
                    let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)).id_salt("clickchat-web-fallback"));
                    strip.strong("Muse");
                    strip.label(tl!("Log in and chat with your agent here."));
                    if strip.button(tl!("Open muse.ai in the browser")).clicked() {
                        crate::links::open(self, &ctx, "https://muse.ai/");
                    }
                }
            }
            None => {
                // Closing the page hands the keyboard back to the editor.
                let was_visible = self.clickchat_webview_visible;
                self.hide_clickchat_webview();
                if was_visible {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
        }
        // A panic in one panel must not close the app (losing unsaved work) or leave a blank
        // window: catch it, keep the session, and say what happened.
        // The frame always lays out over the whole window (header and
        // status bar included); only its body gives up the web strip's
        // width, so opening the page never moves the header.
        let web_width = web_rect.map_or(0.0, |rect| rect.width());
        // Keep popups inside the editor area left of the Muse strip:
        // they open leftwards from the header's right-edge controls
        // instead of under the child page. The title and the icons
        // themselves never move.
        let popup_region = web_rect.map(|rect| {
            let full = ui.max_rect();
            egui::Rect::from_min_max(full.min, egui::pos2(rect.min.x, full.max.y))
        });
        let frame_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match popup_region {
            Some(region) => craft::ui::runtime::env::with_env(
                ui,
                |overrides| {
                    overrides.values.set(craft::ui::contract::overlay::PopupRegion::new(Some(region)));
                },
                |ui| self.frame(ui, web_width),
            ),
            None => self.frame(ui, web_width),
        }));
        if let Err(payload) = frame_result {
            // the hook's record of a panic, else the payload of an unwind that did not panic (`injected_fault`)
            let raised = payload.downcast_ref::<String>().cloned();
            self.ui_error = Some(craft::platform::logs::crash::take_last().or(raised).unwrap_or_else(|| "unknown error".into()));
            self.playback.playing = false;
        }
        // Leaving Lined Script leaves Help's practice; its session goes once no example shows in Source either.
        if !ctx.will_discard() {
            if !self.ui.script.shown_in(ctx.cumulative_pass_nr()) {
                self.ui.script.leave_practice();
            }
            if !self.ui.script.is_practicing() && panels::script::example_monitor(self).is_none() {
                self.script_practice = None;
            }
        }
        // Files the window took in this pass (no panel's own target did) import now, not a frame
        // later: a drop is reported once and nothing may be waiting to wake the next frame.
        self.handle_drops(&ctx);
        self.error_window(ui);
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notices::show(self, ui.ctx()))).is_err() {
            log::warn!("the notice window panicked");
        }
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| graphics_notice::show(self, ui.ctx()))).is_err() {
            // a broken notice must not take the session down: drop it
            self.graphics_notice = None;
        }
        // Only the web renders queued frames in the UI pass (`pump`): poll for them there. Native
        // workers wake the UI when a frame is done, so a backlog (thumbnails after launch, slow
        // effects) doesn't run empty passes at 60 Hz beside them (#1142, #1606).
        if cfg!(target_arch = "wasm32")
            && let Some(delay) = self.frames.pump_delay()
        {
            ctx.request_repaint_after(delay);
        }
        panels::clickchat::show_camera_window_if_open(self, ui);
        panels::clickchat::show_video_edit_window_if_open(self, ui);
        // Answers the input waiters and issues the screenshots of the pass.
        self.control_after_pass(&ctx);
    }
}

impl eframe::App for FilmcraftApp {
    /// Before each frame: hand the runtime the app's input (`framework::before_input`), note the
    /// root window's focus and record the facts of the frame's raw events the app reads later.
    /// Under `--control-input-only` the runtime drops the window system's input
    /// (`WindowInput::Dropped`).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        crate::framework::before_input(ctx, self);
        self.native_window_focused = Some(raw_input.focused);
        crate::framework::restore_dropped_paste_press(ctx, raw_input);
        crate::framework::note_press_suffix(ctx, &raw_input.events);
        crate::framework::note_escape(ctx, &raw_input.events);
    }

    /// Eframe's hidden logic callback: run the logic pass. The root window's close path runs last.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic_inner(ctx);
        crate::framework::close_path(ctx, self);
    }

    /// Shut the session down so its recovery journal is flushed or removed, and start an
    /// update that waits for the exit.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Closing the program (including tray Quit) disconnects the
        // agent in the bridge; it may reconnect on the next launch.
        if self.clickchat_mini_allowed && !self.control_input_only {
            panels::clickchat::release_agent_on_exit();
        }
        self.cancel_control();
        self.remember_layout();
        self.keep_timeline_setup(false, true);
        // Flush the recovery journal and stop the auto-save worker; a session with nothing unsaved
        // removes its journal, one with unsaved changes keeps it for the next launch.
        self.session.shutdown();
        // An update waiting for the exit starts its install helper now.
        crate::updates_ui::exiting(self);
        // The one path macOS has: its quit ends the process after this, before `run_native`
        // returns, so the Nightly session record is finished here (and once, everywhere else).
        crate::exit_hook::run_once();
    }

    /// Eframe's UI entry: hand the runtime the root's native window, draw `ui_inner`, then show the file panels the
    /// pass asked for.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        crate::framework::before_ui(&ui.ctx().clone(), frame);
        self.ui_inner(ui, frame);
        #[cfg(not(target_arch = "wasm32"))]
        self.pump_file_panels(ui.ctx(), frame);
    }
}
