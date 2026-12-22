<p align="center"><img src="docs/images/logo.png" alt="FilmJanMang logo" width="160"></p>

# FilmJanMang

**FilmCraft with an AI agent inside — point at the exact range, tell your
agent what to fix, and the edit lands back on the timeline.**

Agents can already cut a video from a folder of clips. What is hard is
telling them exactly which three seconds to fix. FilmJanMang is a free
Windows video editor built for that: mark the range on the timeline, give
the instruction in your agent chat, and the returned edit operations
auto-apply on the timeline. The timeline stays a real, editable timeline —
partial fixes and Ctrl+Z undo work; it is not a flattened export you have
to redo.

![FilmJanMang editor with the ClickChat panel](docs/images/screenshot.png)

## Download

**[⬇ Download FilmJanMang 0.5.0 for Windows (free)](https://github.com/juicejoa-oss/filmjanmang/releases/download/v0.5.0/FilmJanMang-0.5.0-setup.exe)**

The installer is unsigned, so SmartScreen may warn: **More info → Run
anyway**. Per-user install, no admin rights. Mac version comes later,
separately. If installing over an older version errors, uninstall the
old version first, then install — your personal agent skill file is kept.

Watch the 2-minute explainer — *Your AI Agent Is Editing Video the Hard
Way*:
https://youtu.be/LsRLKi3vNw0

Full demo (Korean): https://youtu.be/WxRoXDUpQc8

## How it works

1. Open your video. The ClickChat panel on the right starts a local
   bridge automatically (green dot = ready). No Python install needed.
   The panel starts in English. Korean and Spanish are in the language
   selector at the top of the panel.
2. If the panel says agents cannot use this window yet, click
   **"Open AI agent permission settings"** at the top of the ClickChat
   panel (under the language selector) and turn permission on yourself.
   The agent cannot turn it on for you.
3. Pair your agent: click **"Copy connection instructions for your
   agent"** in the panel and paste the result into your agent's chat.
   It carries the skill file paths, the 6-digit pairing code, and the
   steps, so there is nothing to hunt for. (The skill file is also
   here: [`AGENT_SKILL.md`](beta/AGENT_SKILL.md).) The code rotates
   after pairing; later connections use the issued token. Bridge work
   needs no SSH.
4. Point and fix: mark a range with the I/O keys (or select a clip), write
   the instruction in the panel, press Run, then tell your agent in chat
   to claim the job. There is no always-on watcher — the agent picks up
   jobs when you tell it, which keeps token use in your hands.
5. Folder-whole jobs go through agent chat, not the panel:
   *"Edit the videos in this folder, add captions, cut the silence. Don't
   overwrite originals; save to a result folder."* Jobs queue up in order
   and run while you are away; progress and failures show in the panel.

New in 0.5.0: **Muse video edit with pinpoint** — select a range,
open the button next to Camera presets, and click the exact person or
object on the frame; person/background swap, object removal, hand
fixes, or regenerating a bad middle segment pinned to the neighbouring
clips' boundary frames go to your agent as one queued job. The
**Camera presets compare window** shows camera looks side by side on
one frame (original plus two suggested looks pinned, the rest updating
live with the strength slider) before you apply one to a range. Jobs
can be cancelled or deleted one by one in the job list.

Results auto-apply with no review gate. If you do not like a fix, point at
that part and tell the agent to revert just that part, or press Ctrl+Z
(redo: Ctrl+Shift+Z).

## Which agents work?

Only agents that can directly handle files on your computer.

| Agent | Status |
|---|---|
| Muse | Verified. The Muse agent runs on Muse servers, so it needs a route to your PC (e.g. Tailscale); the pairing code replaces SSH for bridge work. |
| Codex | Verified |
| Claude Code | Not yet verified (needs Pro or above) — expected to work; if it does not, we will fix and re-release. Reports welcome! |
| GrokBot / Dot | Unverified; they run on their own servers and may not connect |
| Gemini / Pickle | Do not work in this structure |

Folder-whole bulk file work still needs the agent to read and write many
files directly (for Muse that means SSH + Tailscale). Point-and-fix
bridge work does not.

## Personalization skill

The install folder contains two skill files:

- `AGENT_SKILL.md` — the base skill, replaced on update. Do not edit it.
- `AGENT_SKILL_PERSONAL.md` — your editing style and defaults. Updates
  never overwrite it, and it survives uninstall, so reinstalling picks up
  where you left off. The more your agent accumulates here, the better
  its edits match your taste. It applies to FilmJanMang work only.

## Honest limits

- The editor itself is less complete than CapCut. FilmJanMang is a
  workbench for delegating edits to your agent, not a CapCut replacement.
- Windows only for now. It is a native app and light; it should run on a
  laptop.
- Early version: expect bugs. The diagnostic-info copy button
  (panel → More) prepares a report you can paste into an issue; it asks
  before including your personalization skill. No automatic usage
  collection.

## Language

Menu language and ClickChat panel/agent language are separate.
Panel: English / Korean / Spanish. Default menu and panel English.

## Repository layout

- `crates/`, `apps/` — the editor (Rust), including the ClickChat panel
  (`crates/ui-egui/src/panels/clickchat.rs`)
- `bridge/` — the local bridge the agent talks to
- `beta/` — installer script, first-run guide, and the agent skill files
  shipped in the install folder

## Credits and license

FilmJanMang is a fork of [FilmCraft](https://github.com/storytold/filmcraft)
by the ArtCraft team. The editor core is theirs; the ClickChat panel,
bridge queue, pairing connection, and agent skill files are ours.
FilmCraft and ArtCraft names and logos belong to their owners and are not
used as this product's branding.

Licensed under MIT OR Apache-2.0, at your option
([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
See [NOTICE](NOTICE) and [ATTRIBUTION.md](ATTRIBUTION.md) for
third-party material.

Support development: https://ko-fi.com/janmangmuse
