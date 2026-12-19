//! The one drain of the commands the framework fired: every command a key, a menu row, the palette or the automation
//! interface runs reaches `menus::invoke_with_paste` from here, once per frame. The rules a key press adds on top
//! apply to `FireSource::Key` only.

use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
use serde_json::{Value, json};

use super::{FilmcraftApp, PanelKind, menus};

impl FilmcraftApp {
    /// Runs the commands fired since the last frame, in order. Called on the first logic pass only: that pass owns the
    /// frame's input, and a later pass of the same frame finds `fired` empty, so nothing runs twice.
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Esc exits cinema mode unconditionally, even when a dialog or text field has focus.
        if self.ui.fullscreen_program && crate::framework::take_window_cancel(ctx) {
            self.ui.fullscreen_program = false;
            let restore = self.ui.cinema_was_fullscreen;
            if let Some(prev) = self.ui.cinema_prev_focus.take() {
                self.ui.focused = prev;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(restore));
        }
        // Esc cancels a dynamic trim in progress.
        if self.session.trim_play.dynamic.is_some() && crate::framework::take_window_cancel(ctx) {
            let _ = self.session.execute("trim.cancelDynamic", json!({}));
        }
        // The framework's output for a key press arrives one frame after the raw event, so a
        // Space/Delete press the raw-key fallback acted on last frame shows up here as a key-fired
        // Play/Stop or Clear for that same press. Drop exactly those, once: running them would
        // toggle playback (or clear) a second time and net to nothing. Taking the counts here
        // expires them when the framework declined the press instead of firing it.
        let (mut suppress_toggle, mut suppress_clear) = std::mem::take(&mut self.fallback_suppress);
        for fired in std::mem::take(&mut self.fired) {
            if fired.source == FireSource::Key && fired.phase == FirePhase::Press {
                match fired.command.id.as_str() {
                    "playback.toggle" | "source.playback.toggle" if suppress_toggle > 0 => {
                        suppress_toggle -= 1;
                        continue;
                    }
                    "project.delete" | "edit.clear" | "edit.delete" if suppress_clear > 0 => {
                        suppress_clear -= 1;
                        continue;
                    }
                    _ => {}
                }
            }
            self.run_fired(ctx, fired);
        }
        self.fallback_transport_delete_keys(ctx);
        crate::panels::multicam::after_input(self, ctx);
    }

    /// App-level fallback for Space and Delete/Backspace. These two
    /// keys must work whenever the user is not typing, whatever panel
    /// has focus: Space is Play/Stop, Delete clears the selection of
    /// the panel last clicked (the selections are mutually exclusive,
    /// so there is one target). The framework's panel-scoped shortcut
    /// routing can drop them — a command resolved for the other panel
    /// looks disabled, a focused control claims Space — and a hidden
    /// child web view can keep the OS keyboard focus after it closes,
    /// so this reads the raw key events of the frame and acts on them
    /// itself. Text input keeps both keys.
    ///
    /// The framework also fires these keys as commands, but its
    /// output for a press only reaches `handle_shortcuts` on the
    /// next frame (`fired` holds the last frame's commands), while
    /// this reads the current frame's raw events. Comparing the two
    /// to avoid acting twice compares different presses: the
    /// fallback toggled on the press and the framework's toggle
    /// landed a frame later, toggling straight back ("Playing in
    /// time" flashed and nothing played; with the focus gate that
    /// used to limit this fallback, Space worked only while a
    /// control held focus and the framework acted alone). So the
    /// fallback owns the press and records a one-frame suppression
    /// for the framework's copy of it. Outside a text field Space
    /// is transport, full stop: toggle once here, surrender widget
    /// focus so the release cannot activate a control, and let the
    /// suppression drop the framework's toggle when it arrives.
    fn fallback_transport_delete_keys(&mut self, ctx: &egui::Context) {
        if self.clickchat_mini || self.clickchat_quit_ask || self.control_input_only || self.dialog_holds_input() || ctx.text_edit_focused() {
            return;
        }
        let keys: Vec<egui::Key> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                        if !modifiers.command && !modifiers.ctrl && !modifiers.alt && !modifiers.shift =>
                    {
                        Some(*key)
                    }
                    _ => None,
                })
                .collect()
        });
        for key in keys {
            match key {
                egui::Key::Space => {
                    if let Some(focused) = ctx.memory(|m| m.focused()) {
                        ctx.memory_mut(|m| m.surrender_focus(focused));
                    }
                    self.fallback_suppress.0 += 1;
                    if let Err(e) = menus::invoke(self, ctx, "playback.toggle", json!({})) {
                        self.ui.status = e;
                    }
                }
                egui::Key::Delete | egui::Key::Backspace => {
                    self.fallback_suppress.1 += 1;
                    // Through run_fired, so the panel-context routing
                    // and the History/Effect Controls rules still apply.
                    let fired = Fired::new(craft::keymap::CommandRef::new("edit.clear"), FireSource::Key, FirePhase::Press, 0.0);
                    self.run_fired(ctx, fired);
                }
                _ => {}
            }
        }
    }

    /// Runs one fired command through the route chain, after the rules of its source.
    fn run_fired(&mut self, ctx: &egui::Context, mut fired: Fired) {
        // The framework's Edit ▸ Delete (bound to Delete and Backspace) is the app's Clear; the engine has no
        // `edit.delete`. Its Select All (`edit.select_all`, Cmd+A when a focused component takes no edit) is the app's
        // `edit.selectAll`, which the panel in focus routes (`menus::invoke`).
        let id = match fired.command.id.as_str() {
            "edit.delete" => "edit.clear".to_string(),
            "edit.select_all" => "edit.selectAll".to_string(),
            other => other.to_string(),
        };
        // The canvas's number keys (`toolOpacity.opacity_<digit>`, registered by the framework on the digits) set a
        // tool's opacity; FilmCraft's tools have none, so a bare digit is the engine's own number-key command: pick
        // camera N (multicam.selectCameraN).
        let mut id = match id.strip_prefix("toolOpacity.opacity_").and_then(digit_of) {
            Some(n) if (1..=9).contains(&n) && fired.source == FireSource::Key => format!("multicam.selectCamera{n}"),
            _ => id,
        };
        let pasted = fired.pasted.take();
        let mut params = if fired.command.params.is_null() { json!({}) } else { fired.command.params.clone() };
        if fired.source == FireSource::Key && self.apply_key_rules(ctx, &mut id, fired.phase, &mut params) {
            return;
        }
        // The Text panel toolbar's Extract and Lift clear the transcript
        // selection once they ran, as production's toolbar did; a shortcut, the palette and automation leave it.
        let from_toolbar = matches!(fired.source, FireSource::Pointer | FireSource::Access);
        match menus::invoke_with_paste(self, ctx, &id, params, pasted) {
            Ok(_) if from_toolbar && matches!(id.as_str(), "transcript.extract" | "transcript.lift") => self.ui.transcript_sel = None,
            Ok(_) => {}
            Err(e) => self.ui.status = e,
        }
    }

    /// The rules of a key press. Returns true when the press is consumed here and the command must not run.
    fn apply_key_rules(&mut self, ctx: &egui::Context, id: &mut String, phase: FirePhase, params: &mut Value) -> bool {
        match phase {
            // No FilmCraft command is momentary: the release of a key runs nothing.
            FirePhase::Release => return true,
            // Transport commands start, stop or toggle playback, so the OS repeats of a held Space would flip
            // Play/Stop many times a second; they run once per press. Stepping, nudging and the rest keep repeating.
            FirePhase::Repeat if is_transport(id) => return true,
            // A held Ctrl+V pastes once: a repeat would paste the same clips again.
            FirePhase::Repeat if id.starts_with("edit.paste") => return true,
            _ => {}
        }
        // Delete/Backspace resolve to Project Clear or Timeline Clear by
        // panel context, but panel focus and the selection the user just
        // made often disagree: selecting a project clip starts its
        // preview (focus drifts to Program/Source/ClickChat), and a
        // timeline clip click can leave focus in the Project panel. The
        // key then fired the other panel's command, which looked
        // disabled and deleted nothing. Route by focused panel first,
        // then by which selection actually exists. History, Effect
        // Controls and Script keep their own Delete rules below; a text
        // field keeps the key for itself.
        if matches!(id.as_str(), "project.delete" | "edit.clear") {
            if ctx.text_edit_focused() {
                return true;
            }
            if !matches!(self.ui.focused, PanelKind::History | PanelKind::EffectControls | PanelKind::Script) {
                let timeline_sel = !self.session.state.selection.is_empty()
                    || !self.session.state.caption_selection.is_empty()
                    || !self.session.state.transition_selection.is_empty()
                    || self.session.state.gap_selection.is_some();
                let project_sel = !self.session.state.project_selection.is_empty();
                let target = match self.ui.focused {
                    PanelKind::Project | PanelKind::Bin(_) => {
                        if project_sel || self.ui.project_panel.selected_bin.is_some() || !timeline_sel {
                            "project.delete"
                        } else {
                            "edit.clear"
                        }
                    }
                    PanelKind::Timeline => {
                        if timeline_sel || !project_sel {
                            "edit.clear"
                        } else {
                            "project.delete"
                        }
                    }
                    // Panels that show the timeline clip: with both
                    // selections present the clip is what Delete means.
                    PanelKind::ClickChat | PanelKind::Properties | PanelKind::Program | PanelKind::Effects | PanelKind::EssentialGraphics
                    | PanelKind::EssentialSound | PanelKind::LumetriColor | PanelKind::Text => {
                        if timeline_sel {
                            "edit.clear"
                        } else {
                            "project.delete"
                        }
                    }
                    _ => {
                        if project_sel {
                            "project.delete"
                        } else {
                            "edit.clear"
                        }
                    }
                };
                *id = target.to_string();
            }
        }
        // Backspace in the History panel is its Delete Redoable Actions (it asks first), not the timeline's Clear.
        if self.ui.focused == PanelKind::History && id.as_str() == "edit.clear" {
            if let Err(e) = menus::invoke(self, ctx, "history.deleteRedoable", json!({})) {
                self.ui.status = e;
            }
            return true;
        }
        // Clear in the Project panel removes the selected bin when no item is selected (#587).
        if self.ui.focused == PanelKind::Project && id.as_str() == "project.delete" {
            self.ui.project_panel.rename = None;
            if let Some(p) = crate::panels::project_views::clear_params(&self.session.state.project_selection, self.ui.project_panel.selected_bin) {
                *params = p;
            }
        }
        // Clear and Ripple Delete in Effect Controls never reach the clip (#1354). They remove the selected effect,
        // or the selected mask when no effect is selected; Motion and the other fixed effects cannot be removed. A
        // selection made on a clip the panel no longer shows is stale and removes nothing (#1400 review). With nothing
        // removable selected the key is consumed and does nothing, so a repeated Backspace cannot fall through to
        // `edit.clear` and delete the timeline clip. A transition shown in the panel is the exception: `edit.clear`
        // removes it, as it does from the Timeline, and Ripple Delete is consumed.
        if self.ui.focused == PanelKind::EffectControls && matches!(id.as_str(), "edit.clear" | "edit.rippleDelete") {
            // the clips the panel shows: the selected video clip and its linked audio clip
            let shown = crate::panels::effect_controls::selected_clips(self);
            let remove = match (&self.session.state.selected_effect, &self.session.state.selected_mask) {
                (Some(e), _) if shown.iter().any(|(c, _, _)| *c == e.clip) => self.session.active_sequence().and_then(|s| {
                    let (_, it) = s.find_item(e.clip)?;
                    let idx = e.index(&it.effects)?;
                    if it.effects.get(idx)?.def().is_some_and(|d| d.intrinsic) {
                        None
                    } else {
                        Some(("effects.remove", json!({"clip": e.clip.0, "index": idx})))
                    }
                }),
                (None, Some(m)) if shown.iter().any(|(c, _, _)| *c == m.clip) => {
                    Some(("masks.remove", json!({"clip": m.clip.0, "effect": m.effect, "mask": m.mask})))
                }
                _ => None,
            };
            let remove = remove.or_else(|| {
                (id.as_str() == "edit.clear" && shown.is_empty() && crate::panels::transition_controls::selected(self).is_some()).then(|| ("edit.clear", json!({})))
            });
            if let Some((cmd, params)) = remove
                && let Err(e) = menus::invoke(self, ctx, cmd, params)
            {
                self.ui.status = e;
            }
            return true;
        }
        // Mark In/Out and the split marks go to the Source monitor when it has focus.
        if self.ui.focused == PanelKind::Source
            && (matches!(id.as_str(), "markers.markIn" | "markers.markOut" | "markers.clearInOut")
                || id.starts_with("markers.markSplit")
                || id.starts_with("markers.goToSplit"))
        {
            *params = json!({"target": "source"});
        }
        false
    }
}

/// The digit a `toolOpacity.opacity_<name>` command types: `one` to `nine`, `zero`.
fn digit_of(name: &str) -> Option<u8> {
    ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"].iter().position(|n| *n == name).map(|n| n as u8)
}

/// Whether `id` is a transport command.
fn is_transport(id: &str) -> bool {
    id.starts_with("playback.") || id.starts_with("source.playback.")
}

#[cfg(test)]
mod tests {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    use serde_json::json;

    use super::PanelKind;
    use crate::FilmcraftApp;

    fn press(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, phase: FirePhase) {
        app.fired.push(Fired::new(CommandRef::new(id), FireSource::Key, phase, 0.0));
        // Inside a frame with no raw events, as the real drain runs:
        // outside one, ctx.input still holds the previous frame's raw
        // key events and the fallback would act on them again.
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| app.handle_shortcuts(ui.ctx()));
    }

    fn demo_app() -> FilmcraftApp {
        let mut session = filmcraft_engine::Session::default();
        session.execute("file.openDemoProject", json!({})).unwrap();
        FilmcraftApp::new(session, &egui::Context::default())
    }

    /// Holding Space sends one press and then OS key repeats: Play/Stop runs once, not once per repeat, or playback
    /// flickers between playing and paused. Frame stepping is meant to be held: its repeats keep running.
    #[test]
    fn held_space_toggles_playback_once() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        let before = app.playback.playing;
        press(&mut app, &ctx, "playback.toggle", FirePhase::Press);
        let started = app.playback.playing;
        assert_ne!(started, before, "the press toggles playback");
        press(&mut app, &ctx, "playback.toggle", FirePhase::Repeat);
        assert_eq!(app.playback.playing, started, "the first repeat toggles nothing");
        press(&mut app, &ctx, "playback.toggle", FirePhase::Repeat);
        assert_eq!(app.playback.playing, started, "repeats toggle nothing");

        let start = app.session.playhead();
        press(&mut app, &ctx, "playhead.stepForward", FirePhase::Press);
        let first = app.session.playhead();
        assert!(first > start, "the press steps");
        press(&mut app, &ctx, "playhead.stepForward", FirePhase::Repeat);
        assert!(app.session.playhead() > first, "a repeat steps again");
    }

    /// Delete fires as application-wide Project Clear; with a timeline
    /// clip selected and focus in the ClickChat panel it must clear the
    /// clip, not the project item.
    #[test]
    fn delete_with_clickchat_focus_clears_the_selected_timeline_clip() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        let clip = app.session.active_sequence().and_then(|q| q.video_tracks.iter().flat_map(|t| t.items.iter()).next().map(|i| i.id)).expect("demo clip");
        app.session.execute("timeline.select", json!({"clips": [clip.0]})).unwrap();
        app.ui.focused = PanelKind::ClickChat;
        press(&mut app, &ctx, "project.delete", FirePhase::Press);
        assert!(app.session.active_sequence().is_some_and(|q| q.find_item(clip).is_none()), "the selected clip is deleted");
    }

    /// The mirror image: project items selected (12 of 12, say) while
    /// focus sits in Program after the selection preview. Delete fires
    /// as Timeline Clear there, but must remove the project items.
    #[test]
    fn delete_with_program_focus_clears_the_selected_project_items() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        let item = *app.session.project.items.keys().next().expect("demo item");
        // All items, as in the report: a lone media item used by a
        // sequence would only go offline instead of being removed.
        let all: Vec<u64> = app.session.project.items.keys().map(|i| i.0).collect();
        app.session.execute("project.select", json!({"items": all})).unwrap();
        app.ui.focused = PanelKind::Program;
        press(&mut app, &ctx, "edit.clear", FirePhase::Press);
        assert!(app.session.project.item(item).is_none(), "the selected project item is deleted");
    }

    /// The app-level fallback: a raw Delete/Space key event the
    /// framework never fired as a command still deletes the selected
    /// clip and toggles playback.
    #[test]
    fn raw_delete_and_space_keys_work_without_a_fired_command() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        let clip = app.session.active_sequence().and_then(|q| q.video_tracks.iter().flat_map(|t| t.items.iter()).next().map(|i| i.id)).expect("demo clip");
        app.session.execute("timeline.select", json!({"clips": [clip.0]})).unwrap();
        app.ui.focused = PanelKind::ClickChat;
        let key = |key| egui::RawInput {
            events: vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
            ..Default::default()
        };
        let _ = ctx.run_ui(key(egui::Key::Space), |ui| app.handle_shortcuts(ui.ctx()));
        assert!(app.playback.playing, "raw Space starts playback");
        let _ = ctx.run_ui(key(egui::Key::Delete), |ui| app.handle_shortcuts(ui.ctx()));
        assert!(app.session.active_sequence().is_some_and(|q| q.find_item(clip).is_none()), "raw Delete clears the selected clip");
        // The framework's copy of that Delete arrives next frame; dropped, it clears nothing else.
        let remaining = app.session.active_sequence().map(|q| q.video_tracks.iter().map(|t| t.items.len()).sum::<usize>());
        press(&mut app, &ctx, "edit.clear", FirePhase::Press);
        assert_eq!(
            app.session.active_sequence().map(|q| q.video_tracks.iter().map(|t| t.items.len()).sum::<usize>()),
            remaining,
            "the framework's late Clear for the same press is dropped"
        );
    }

    /// Space after scrubbing: moving the playhead while playing
    /// stops the clock and leaves egui focus on a timeline control.
    /// The next Space must still toggle playback exactly once, and
    /// surrender that focus so the key release cannot activate the
    /// control and toggle straight back.
    #[test]
    fn raw_space_toggles_even_with_widget_focus_after_scrub() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        // Playing, then the user drags the playhead: scrub stops it.
        press(&mut app, &ctx, "playback.toggle", FirePhase::Press);
        assert!(app.playback.playing, "playing before the scrub");
        app.stop_for_scrub();
        assert!(!app.playback.playing, "scrubbing stops the clock");
        // The drag leaves keyboard focus on a timeline control.
        let control = egui::Id::new("timeline-ruler-control");
        ctx.memory_mut(|m| m.request_focus(control));
        let space = egui::RawInput {
            events: vec![egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
            ..Default::default()
        };
        let _ = ctx.run_ui(space, |ui| app.handle_shortcuts(ui.ctx()));
        assert!(app.playback.playing, "raw Space restarts playback despite widget focus");
        assert!(ctx.memory(|m| m.focused()).is_none(), "widget focus surrendered so the release cannot re-toggle");
        // The framework's copy of that same press arrives next frame as a key-fired toggle; it
        // must be dropped, not toggle straight back. This is the frame sequence real input takes:
        // raw event first, framework output a frame later.
        press(&mut app, &ctx, "playback.toggle", FirePhase::Press);
        assert!(app.playback.playing, "the framework's late toggle for the same press is dropped");
    }

    /// One Space press through the real frame sequence: the raw event toggles in its own frame,
    /// the framework's key-fired toggle for that press arrives the next frame and is dropped, so
    /// each press toggles exactly once. A suppression the framework never uses (it declined the
    /// press) expires instead of eating a later toggle, and Space typed into a text field stays
    /// text.
    #[test]
    fn raw_space_and_framework_toggle_net_to_one_toggle_per_press() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        let raw_space = |app: &mut FilmcraftApp| {
            let space = egui::RawInput {
                events: vec![egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
                ..Default::default()
            };
            let _ = ctx.run_ui(space, |ui| app.handle_shortcuts(ui.ctx()));
        };
        // A real press is followed by a release; without one egui
        // rewrites the next press as a repeat and the fallback
        // rightly ignores it. The release frame comes after the
        // framework's late copy, as it does in real input.
        let release_space = |app: &mut FilmcraftApp| {
            let space = egui::RawInput {
                events: vec![egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::NONE }],
                ..Default::default()
            };
            let _ = ctx.run_ui(space, |ui| app.handle_shortcuts(ui.ctx()));
        };
        raw_space(&mut app);
        assert!(app.playback.playing, "the press starts playback in its own frame");
        press(&mut app, &ctx, "playback.toggle", FirePhase::Press);
        assert!(app.playback.playing, "the framework's late copy does not toggle back");
        release_space(&mut app);
        raw_space(&mut app);
        assert!(!app.playback.playing, "the next press stops playback");
        press(&mut app, &ctx, "playback.toggle", FirePhase::Press);
        assert!(!app.playback.playing, "its late copy is dropped too");
        release_space(&mut app);
        // The framework declines this press, so no late copy arrives; the suppression expires on
        // the next drain and a later key-fired toggle still runs.
        raw_space(&mut app);
        assert!(app.playback.playing, "the press starts playback again");
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| app.handle_shortcuts(ui.ctx()));
        press(&mut app, &ctx, "playback.toggle", FirePhase::Press);
        assert!(!app.playback.playing, "an unused suppression does not eat a later toggle");
        release_space(&mut app);
        // Typing in a text field: Space is text, not transport.
        let mut text = String::new();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.text_edit_singleline(&mut text).request_focus();
        });
        assert!(ctx.text_edit_focused(), "the text field holds focus");
        raw_space(&mut app);
        assert!(!app.playback.playing, "Space in a text field does not toggle playback");
    }

    /// Focus left in the Project panel with only a timeline clip
    /// selected: Delete must clear the clip, not do nothing.
    #[test]
    fn delete_with_project_focus_clears_the_selected_timeline_clip() {
        let ctx = egui::Context::default();
        let mut app = demo_app();
        let clip = app.session.active_sequence().and_then(|q| q.video_tracks.iter().flat_map(|t| t.items.iter()).next().map(|i| i.id)).expect("demo clip");
        app.session.execute("timeline.select", json!({"clips": [clip.0]})).unwrap();
        app.session.execute("project.select", json!({"items": []})).unwrap();
        app.ui.focused = PanelKind::Project;
        app.ui.project_panel.selected_bin = None;
        press(&mut app, &ctx, "project.delete", FirePhase::Press);
        assert!(app.session.active_sequence().is_some_and(|q| q.find_item(clip).is_none()), "the selected clip is deleted");
    }
}
