# OpenDeck Utilities

An [OpenDeck](https://github.com/nekename/OpenDeck) plugin with customizable
actions for keys and dials:

- **Audio** - volume, mute and device switching for the default output, the
  default input (mic), a specific device, an application's streams, or all
  inputs at once ("All inputs": mute and push-to-talk act on every mic, volume
  and switching on the default one; it reads as muted only when every mic is,
  and shows "1/2 live" when some are not).
  Every gesture is configurable (rotate, press, long-press ≥ ½ s, touch-strip
  tap, touch-strip hold): toggle mute, volume up/down, set volume, switch to the
  next device, switch to a specific device, push-to-talk (press only), and for
  the strip tap "left half: volume down · right half: up". A push-to-talk
  control still held when OpenDeck quits or stops the plugin (SIGTERM/SIGINT)
  re-mutes before the plugin exits, given about a second; a plugin that is
  killed outright (SIGKILL) can't, and the mic stays as it was. The key or touch strip shows a
  live level, mute state and label, and follows changes made elsewhere. On a
  mic control, the title shows "● <app>" (or "● 2 apps") while an application
  is recording from that mic, muted or not (Linux only).
- **Device Brightness** - dial steps brightness and press toggles between two
  presets; a strip tap toggles too, or steps down/up on the left/right half if
  chosen; holding the strip toggles. A key can increase, decrease, set or toggle.
  An optional plugin-wide schedule (two local times, each with a brightness)
  dims the deck at night and restores it in the morning, whatever profile is
  shown; a change made in between is kept until the next scheduled time.
- **Switch Profile** - a key jumps to a profile; a dial scrolls a list of
  profiles on the touch strip and switches on press. A strip tap switches to the
  highlighted profile, or goes to the previous/next one on the left/right half if
  chosen; holding the strip switches to the first profile in the dial's list.
- **Do Not Disturb** (keys, Linux only) - silences desktop notifications through
  the notification server's inhibit API (`org.freedesktop.Notifications`, e.g.
  Plasma) and shows "On" whenever notifications are silenced, whoever did it. A
  press turns the plugin's own silencing on or off; when the desktop's own Do Not
  Disturb is on ("by desktop"), a press can't lift it and alerts instead. The
  silencing ends when the plugin exits. Notification servers without the inhibit
  API (GNOME's) show "Unavailable"; on macOS the key shows "Linux only".
- **Media** (dials, Linux only) - now playing from MPRIS players (Spotify,
  browsers, mpv, …): the touch strip shows the track's title, artist and progress.
  Rotating seeks 5 s per detent, pressing plays or pauses, tapping the strip skips
  to the next track. The dial follows the playing player (the one it already
  followed if several play), else the one it followed last, else the first by name;
  with no player it shows "Nothing playing". On macOS it shows "Linux only".
- **Window Layout** (keys, KDE Plasma 6 on Linux only) - sets the columns of
  KWin's custom tile layout in one press to three columns whose side columns are
  1/3, 1/4 or 1/5 of the screen wide (1/3·1/3·1/3, 25·50·25 or 20·60·20; the
  middle column takes the rest). A key either always sets one layout or cycles
  through the three (1/3, 1/4, 1/5, back to 1/3); columns that have drifted from a
  layout are put back exactly before the next press moves on (the nearest layout
  if they are close to more than one). The key shows the chosen layout's columns, or
  the cycle order; it does not show which layout is active. The key flashes an
  alert only when KWin can't be reached or won't load or run the script; a problem
  inside KWin (see [How window layouts work](#how-window-layouts-work)) is only
  logged. On macOS it shows "Linux only".
- **Power Profile** (dials and keys, Linux only) - steps the system power profile
  (Power Saver, Balanced, Performance) through power-profiles-daemon or tuned-ppd,
  and shows the active one live, whoever changed it. A dial steps one profile per
  detent (no wraparound) and resets to Balanced on press; a key cycles on press and
  resets to Balanced on a ½ s hold. The strip also says who holds the profile, why
  performance is limited, or the CPU temperature, and the fans follow the profile
  when OpenLinkHub runs. See [How the Power Profile action works](#how-the-power-profile-action-works).
  It moved here from the separate OpenDeck Power Profile plugin: a dial or key placed
  with that plugin has to be placed again. On macOS it shows "Linux only".

## Requirements

**Linux** (x86_64):

- PipeWire (or PulseAudio) and `pactl` 16 or newer on `PATH`
  (the plugin reads `pactl -f json` output, added in version 16).
- OpenDeck installed natively (config in `~/.config/opendeck`), tested on
  OpenDeck 2.14.0 (native, Fedora), or as the Flatpak (config in
  `~/.var/app/me.amankhanna.opendeck/config/opendeck`). Inside the Flatpak the
  plugin runs the host's `pactl` through `flatpak-spawn --host`, so `pactl` must be
  installed on the host and the Flatpak must be allowed to talk to
  `org.freedesktop.Flatpak`; brightness and profile requests run OpenDeck's own
  binary inside the sandbox. The Flatpak path is unit-tested only; its checklist
  item below has not been run yet.
- Window Layout: a KDE Plasma 6 session (KWin 6 on the session D-Bus as
  `org.kde.KWin`; its scripting calls were checked on KWin 6.8.2) and
  `$XDG_RUNTIME_DIR` set; nothing else to install. Not expected to work from the
  Flatpak OpenDeck (untested): KWin, outside the sandbox, has to read the script
  file the plugin writes under `$XDG_RUNTIME_DIR`.

- Power Profile: a provider of the `PowerProfiles` interface on the system bus
  (`org.freedesktop.UPower.PowerProfiles`, exported by tuned-ppd and by
  power-profiles-daemon 0.20 and later). Optional: `/sys/class/hwmon` with a
  `k10temp`, `zenpower` or `coretemp` sensor for the temperature, and
  [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub) for the fans.

**macOS** (Apple Silicon):

- Nothing to install: audio goes through CoreAudio, and OpenDeck's config is read
  from `~/Library/Application Support/opendeck`.
- Not available on macOS: the **Application** audio target (macOS has no public
  API for another app's volume or output device), volumes above 100 %, and the
  "● <app>" recording hint on mic controls.
- OpenDeck's config changes are picked up as they are written (kqueue, as Linux
  uses inotify), with a 30 s re-check as a safety net.

## How brightness and profile switching work

Stock OpenDeck drops brightness and profile-switch requests sent over a
plugin's websocket unless they come from its own Starter Pack plugin
(`src-tauri/src/events/inbound/mod.rs`). This plugin sends them through
OpenDeck's command line instead, `opendeck --process-message <json>`, which
hands the request to the running OpenDeck without that check (the flag
exists since OpenDeck 2.6.0; tested on 2.14.0). It runs the OpenDeck binary
that started the plugin (on macOS `OpenDeck.app/Contents/MacOS/opendeck`), or
`opendeck` on `PATH`, and logs which one once.

Each action re-reads OpenDeck's config files (never written) to confirm the
change. If it doesn't land within 1.5 s, the control flashes an alert and
the plugin log says why. If those files can't be read at all (config folder
not found, or a format change in a newer OpenDeck), requests are still sent
but can't be confirmed: the plugin logs that once instead of alerting on
every press.

## How window layouts work

KWin has no call that sets a tile layout, so a Window Layout press runs a small
script inside KWin through its scripting interface on the session D-Bus
(`org.kde.KWin`, `/Scripting`: load, run, unload). The script is a fixed file
shipped in the plugin plus a line of settings built from the plugin's own table
of layouts; nothing typed into the settings page reaches it as code. It writes
the script to a private file under `$XDG_RUNTIME_DIR` and removes it afterwards.
This needs KDE Plasma 6 on Linux. The layout applies to the screen in use
(KWin's active screen) on the current virtual desktop only. Windows that sit in a
tile move to the new column nearest the one they were in, so a window on the left
stays on the left; floating and maximized windows are left alone. KWin saves the
new layout itself (on KWin 6.8.2 it is written to `kwinrc` a couple of seconds
after a press). A screen that has a different number of columns (or a tile tree
that is not a single row) is rebuilt as three columns, its windows keeping their
sides. In Cycle mode a press on the exact widths of a layout goes to the next
one; widths within 8% of a layout in every column are that layout drifted and
are restored to the nearest such layout (the earlier one in the cycle if two are
equally near); anything else goes to 1/3.

A KWin script can't hand anything back, so the key does not show which layout is
active, and it can only report what goes wrong up to the point KWin runs the
script. The key flashes an alert (and the plugin log says why, once) only when
KWin can't be reached or won't load or run the script: no KWin on the bus,
another desktop, a timeout. A problem inside the script, for example a column
that can't shrink because a window in it is too wide, or a window KWin won't put
back in a tile, is only written to KWin's log (`journalctl --user`, lines
starting `opendeck-utilities layout:`); the key does not signal it. If the
layout change fails part way, the script still puts each window that was tiled
back in a tile, and logs any it couldn't.

## How the Power Profile action works

It talks to whatever provides the `PowerProfiles` D-Bus interface on the system bus:
[power-profiles-daemon](https://gitlab.freedesktop.org/upower/power-profiles-daemon) or
[tuned-ppd](https://github.com/redhat-performance/tuned) (Fedora's default, which maps the
three profiles onto TuneD profiles).

On a dial:

- **Rotate** to step one profile at a time (Power Saver -> Balanced -> Performance),
  clamped at both ends. Each rotation event is one step: separate detents are never lost,
  even when you turn faster than the provider confirms the previous one, but a fast spin
  that arrives as one multi-detent event still moves only one profile.
- **Press** to jump straight to Balanced.
- The dial stops short of a profile the provider doesn't offer (power-profiles-daemon
  leaves Performance out on hardware without a platform-profile driver); the provider's
  list is read once per connection.
- The touch strip shows the profile name, a gauge whose needle points at the active
  profile, and leaf / bolt hints either side that dim when turning that way would do
  nothing.
- The line under the gauge says who holds the profile when an application asked the
  provider to keep one (`Held by <app>`, `+N` when several do), else why performance is
  limited (`Limited: lap detected` / `Limited: too hot`), else the CPU temperature (e.g.
  `42 °C`, read every 5 seconds from `/sys/class/hwmon`, and only while a Power Profile
  control is on screen). It is empty while the provider is unavailable.

On a key:

- **Press** to cycle to the next profile, wrapping around (a profile the provider doesn't
  offer is skipped); **hold** for half a second or more, then release, to jump to Balanced.
- The key shows the profile's glyph in its colour (leaf, gauge, bolt) with its name as the
  title; an empty grey gauge while the profile is unknown or the provider is unavailable.

Both follow changes made anywhere else (a desktop applet, `powerprofilesctl`) live: the
plugin subscribes to the provider's change notifications. If the provider goes away the
control shows "Unavailable" and the plugin reconnects at once, then every 5 seconds; both
providers are D-Bus activatable, so a reconnect usually starts the provider again.

**Cooling follows the profile** when OpenLinkHub runs on this machine (its API on
`127.0.0.1:27003`): after the provider confirms a change from one profile to another, fan
channels whose speed profile is `Quiet`, `Normal` or `Performance` switch to the matching
one (Power Saver -> `Quiet`, Balanced -> `Normal`, Performance -> `Performance`). Other
curves and pumps are left alone, and nothing is written when the plugin starts or
reconnects. It is best effort: without OpenLinkHub, or if it doesn't answer within 2
seconds, the plugin log gets one warning. Each switch is logged as `cooling sync: ...`.

## Installing

Download the latest `.streamDeckPlugin` from
[Releases](https://github.com/jfms7s/opendeck-utilities/releases) and check it
before anything else. Each release carries a build-provenance attestation signed
by GitHub; with the [GitHub CLI](https://cli.github.com/), in the download folder:

```bash
gh attestation verify opendeck-utilities.streamDeckPlugin --repo jfms7s/opendeck-utilities
```

Without `gh`, check it against the release's `SHA256SUMS` file:
`sha256sum -c SHA256SUMS` (macOS: `shasum -a 256 -c SHA256SUMS`) in the folder
holding both files. That only catches a corrupted download: the checksum sits in
the same release as the bundle, so whoever could replace one could replace both.

Then either
double-click it (if your file manager associates the extension with OpenDeck) or unzip it
into OpenDeck's plugins folder and restart OpenDeck (OpenDeck only loads plugins at
startup):

- Linux: `~/.config/opendeck/plugins/` (Flatpak:
  `~/.var/app/me.amankhanna.opendeck/config/opendeck/plugins/`)
- macOS: `~/Library/Application Support/opendeck/plugins/`

On macOS, a bundle unzipped by hand (e.g. in Finder) is marked as downloaded and
Gatekeeper refuses to start the binary. Once the download checked out, clear the
mark on that one executable:

```bash
xattr -d com.apple.quarantine ~/Library/Application\ Support/opendeck/plugins/com.jfms7s.utilities.sdPlugin/opendeck-utilities-aarch64-apple-darwin
```

## Manual smoke-test checklist

Run this in a live OpenDeck + Stream Deck+ session (with PipeWire/PulseAudio running and
at least two output devices), and the Mac list on a Mac, before publishing a release.
It covers the dials the maintainer's deck uses; key modes, the App and specific-device
targets and the display options are covered by the unit tests only.
Record the result per item: pass, fail or **not run** (with why). Each release's draft
notes start with this list, unticked, under an `UNVERIFIED` line: tick or annotate each
item there, fill in the run details and delete the `UNVERIFIED` line before publishing.
The full run (date, OpenDeck, `pactl` and PipeWire or macOS versions, Stream Deck model,
per-item notes) goes in that release's smoke log, `releases/vX.Y.Z-smoke.md` in the
maintainer's project notes (kept outside this repository), which the release notes link.

<!-- smoke-checklist:start (scripts/release-body.mjs copies everything up to the end marker into each draft release) -->

**Audio** (dials; one on the default output, one on the default input)

- [ ] Running `pactl set-sink-volume @DEFAULT_SINK@ 30%` in a terminal updates the
      output dial's strip to 30% without touching it.
- [ ] Rotating the output dial changes the volume by the step (5% by default).
      Pressing the dial and tapping the touch strip both toggle mute ("muted" in red,
      icon struck through).
- [ ] Holding the press for ½ s or longer and releasing switches the default output to
      the next device (ordered by description, wrapping around). Holding the dial
      while turning it changes the volume and does not switch device on release.
- [ ] With Maximum volume at 100%, rotating up stops at 100%; at 150%, it goes past
      100%.
- [ ] Editing only the Label of a new dial keeps its default gestures (press toggles
      mute, long press switches device).
- [ ] The input dial shows a mic icon and follows the system's default source; a press
      toggles its mute. With Press set to "Push to talk (hold)", holding the dial
      unmutes the mic and releasing mutes it again; switching profile while holding it
      also mutes it again.
- [ ] Holding a finger on the output dial's touch strip toggles mute (the
      "Touch-strip hold" default); set it to "Volume up" and a hold raises the
      volume instead, while a short tap still toggles mute. With "Touch-strip tap"
      set to "Left half: volume down · right half: up", a tap on the left half of
      the dial's strip lowers the volume and one on the right half raises it.
- [ ] Opening a mic test page in a browser makes the input dial's title read
      "● <browser>" within a second, also while muted; closing the tab clears it.
      Opening Plasma's volume applet (or pavucontrol) on its input tab does not.
- [ ] With two mics, a control set to "All inputs" mutes both on one press
      (`pactl list short sources` shows every non-monitor source muted, the strip
      shows "muted"); unmuting one in a terminal makes it show "1/2 live"; the next
      press mutes both again.

**Device Brightness** (dial)

- [ ] Rotating steps the brightness up and down and the Stream Deck follows; a quick
      spin settles on the final value. Pressing the dial or tapping the strip toggles
      between the presets.
- [ ] Changing the brightness in OpenDeck's own settings updates every brightness
      control within a second.
- [ ] With "Touch strip tap" set to the half step, tapping the left half of the
      dial's strip lowers the brightness by the step and the right half raises it;
      holding the strip toggles between the presets.
- [ ] A schedule time two minutes ahead (Schedule card) sets the brightness at that
      minute, also with another profile shown; turning the dial afterwards is not
      undone; restarting OpenDeck between the two times re-applies the earlier
      time's value at start-up.

**Switch Profile** (dial)

- [ ] The touch strip shows "active: <profile>". Rotating highlights the next or
      previous profile (wrapping around) with "press to switch"; pressing the dial or
      tapping the strip switches to it.
- [ ] Switching profile from OpenDeck's own UI updates every Switch Profile control.
- [ ] Holding a finger on the strip switches to the first profile in the dial's
      list. With "Touch strip tap" set to the half step, tapping the right half
      switches to the next profile at once and the left half to the previous one.

**Do Not Disturb** (key, Linux)

- [ ] Pressing the key shows "On"; `notify-send test` then shows no popup. Pressing
      again shows "Off" and `notify-send test` pops up.
- [ ] Turning on Plasma's own Do Not Disturb makes the key show "On · by desktop"
      within a second; a press alerts and changes nothing.
- [ ] With the key "On", quitting OpenDeck ends the silencing: `notify-send test`
      pops up again.

**Media** (dial, Linux)

- [ ] With a track playing (e.g. Spotify or a browser video), the strip shows its
      title, artist and a progress bar that moves. Rotating seeks; pressing pauses
      ("paused · …") and plays again; tapping the strip skips to the next track.
- [ ] With every player closed, the strip shows "Nothing playing".

**Window Layout** (keys, Linux with KDE Plasma 6)

- [ ] Three keys set to "Set one layout" with 1/3, 1/4 and 1/5: each press
      gives three columns with side columns 1/3, 1/4 and 1/5 wide on the active
      screen (`Meta+T` shows them), and a window tiled on the left stays on the
      left.
- [ ] A key set to "Cycle through the layouts" moves to the next layout in the
      order 1/3, 1/4, 1/5 on each press, wrapping round: three presses come
      back to the layout it started on.
- [ ] After dragging a column divider a little off a layout, one press of the
      Cycle key puts that layout back exactly; the next press moves on.
- [ ] On a screen split into two columns (or four), one press of the Cycle key
      gives three columns at 1/3, and the windows stay on their sides.
- [ ] With KWin's D-Bus out of reach (e.g. a non-Plasma session), a press flashes
      the alert and the plugin log says why.

**Power Profile** (dial and key, Linux; `<unit>` is `tuned-ppd` or
`power-profiles-daemon`, whichever `systemctl status` finds)

- [ ] Adding a Power Profile dial shows the current profile's name and a gauge whose
      needle points at it shortly after appearing.
- [ ] The leaf (left) icon dims at Power Saver and the bolt (right) icon dims at
      Performance; both dim while the dial shows "Unavailable".
- [ ] Rotating clockwise from Power Saver moves to Balanced, then Performance, and stops
      there; counter-clockwise from Performance moves to Balanced, then Power Saver, and
      stops there (no wraparound).
- [ ] Two clockwise detents from Power Saver, clicked separately in quick succession, land
      on Performance.
- [ ] Pressing the dial from any profile jumps straight to Balanced; at Balanced it changes
      nothing visible and adds no `[WARN]` to the plugin log.
- [ ] A Power Profile key shows the current profile's glyph in its colour and its name;
      pressing it cycles Power Saver -> Balanced -> Performance -> Power Saver; holding it
      for about a second, then releasing, jumps to Balanced.
- [ ] Changing the profile from outside updates the dial's strip and the key at once:
      the desktop's power applet, `powerprofilesctl set performance`, or (with tuned-ppd)
      `busctl set-property org.freedesktop.UPower.PowerProfiles
      /org/freedesktop/UPower/PowerProfiles org.freedesktop.UPower.PowerProfiles
      ActiveProfile s performance`.
- [ ] A hand-made hold shows on the strip and clears. With the dial at Balanced, run
      `python3 -c 'from gi.repository import Gio, GLib; b = Gio.bus_get_sync(Gio.BusType.SYSTEM); b.call_sync("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles", "org.freedesktop.UPower.PowerProfiles", "HoldProfile", GLib.Variant("(sss)", ("performance", "smoke test", "smoke-app")), None, 0, -1, None); GLib.MainLoop().run()'`:
      the dial moves to Performance and shows "Held by smoke-app"; Ctrl+C releases the
      hold and the line clears.
- [ ] With no hold active, the line under the gauge shows the CPU temperature (compare
      `sensors`) and follows a load change (e.g. `stress-ng --cpu 0 -t 30s`) within about
      5 seconds.
- [ ] With OpenLinkHub running and a fan channel on `Quiet`, `Normal` or `Performance`:
      turning the dial to Performance switches that channel to `Performance` within a
      second (the plugin log has a `cooling sync:` line); back to Balanced switches it to
      `Normal`. Restarting OpenDeck does not change any channel.
- [ ] `sudo systemctl mask --runtime <unit> && sudo systemctl stop <unit>` makes the dial
      show "Unavailable" within a second or two and keeps it there; the plugin log gains
      two `[WARN]` lines over the next minute (provider lost, then not reachable).
      `sudo systemctl unmask --runtime <unit> && sudo systemctl start <unit>` makes it
      recover within about 5 seconds.
- [ ] Turning the Power Profile dial while another action is busy (e.g. pressing a Do Not
      Disturb key at the same moment) leaves both responsive.

**Flatpak OpenDeck** (optional; run when a Flatpak OpenDeck is available, e.g. in a VM)

- [ ] With the bundle unzipped into the Flatpak's plugins folder, the plugin log says
      it runs inside a Flatpak; an Audio dial shows the level and mutes on press,
      and follows a volume change made outside OpenDeck; a brightness dial and a
      Switch Profile dial work without an alert. After quitting OpenDeck, no
      `pactl subscribe` is left running on the host (`pgrep -a pactl`).

On a Mac (Apple Silicon), with the release bundle installed through OpenDeck:

- [ ] `xattr -l` on the installed `opendeck-utilities-aarch64-apple-darwin` shows no
      `com.apple.quarantine`.
- [ ] Unzipped by hand instead: after `gh attestation verify` and the single-file
      `xattr -d` from "Installing", the plugin starts.
- [ ] A dial on the default output changes volume and mutes on press; the level
      follows changes made in Control Center within about a second.
- [ ] Switching to the next output device moves the system output (Sound settings
      shows it); a specific-device control picks its device from the list.
- [ ] The default input mutes and unmutes; push-to-talk unmutes only while held.
- [ ] An output without a volume control (e.g. HDMI) shows 100 % and a press alerts
      instead of crashing.
- [ ] The Audio settings page shows "Application (not supported on macOS)" disabled.
- [ ] With Maximum volume at 100 %, a device at full volume shows a full bar; the
      Audio settings page shows 125 % and 150 % disabled ("max 100% here").
- [ ] Device Brightness and Switch Profile change OpenDeck and confirm without an alert.
- [ ] From a checkout of the release tag, `cargo test --locked -- --ignored --nocapture coreaudio_round_trip`
      passes (it writes the default output's and input's volume to 30 or 70 % and
      back, toggles mute twice and restores both); paste its output into the release notes.

<!-- smoke-checklist:end -->

## Development

```bash
cargo test --locked                          # unit tests (no live audio or OpenDeck needed)
node --test tests/*.test.mjs                 # property-inspector helpers (pi.js), KWin layout script
cargo build --release --locked --target x86_64-unknown-linux-gnu   # macOS: aarch64-apple-darwin
node build.mjs                               # packages every built target into dist/<uuid>.sdPlugin
cargo clippy --target aarch64-apple-darwin --all-targets   # type-checks the macOS code from Linux (rustup target add aarch64-apple-darwin)
```

To try a build, **quit OpenDeck first**: copying over the binary of a running
plugin fails with "Text file busy" and leaves new assets next to the old binary.
Then replace the installed copy (`--delete` also drops files removed from `assets/`)
and start OpenDeck again:

```bash
rsync -a --delete dist/com.jfms7s.utilities.sdPlugin/ \
  ~/.config/opendeck/plugins/com.jfms7s.utilities.sdPlugin/
```

For the Flatpak, the plugins folder is
`~/.var/app/me.amankhanna.opendeck/config/opendeck/plugins/`; on macOS it is
`~/Library/Application Support/opendeck/plugins/`.

The plugin log (`~/.local/share/opendeck/logs/plugins/`; macOS
`~/Library/Logs/opendeck/plugins/`) starts with the plugin's
version, so you can confirm which build the checklist ran against.

Icon sources (SVG) live in `assets/icon-src/`; only the PNGs in `assets/icons/` are
shipped in the plugin bundle.

## Mutation testing

[cargo-mutants](https://mutants.rs/) 27.1.0 checks that the tests fail when the code
changes. The settings are in `.cargo/mutants.toml`.

```bash
cargo install --locked cargo-mutants@27.1.0
mkdir -p ~/.cache/mutation-tmp
TMPDIR=~/.cache/mutation-tmp CARGO_BUILD_JOBS=2 cargo mutants -j 2
```

- **Scope:** all of `src/` except:
  - code Linux doesn't compile, since the runs happen on Linux: the CoreAudio backend
    (`src/audio/coreaudio/backend.rs`), the "Linux only" `Unsupported` ports, and the
    macOS and fallback versions of `parent_exe` and of the config-file watcher;
  - test support that only builds under `cfg(all(test, target_os = "linux"))`: the
    private bus (`src/test_bus.rs`), the D-Bus fakes (and `src/power/test_support.rs`)
    and the `dbus_tests.rs` modules;
  - `main` and `GlobalEvents::plugin_ready`, which no test can reach without a running
    OpenDeck, and the Power Profile action's production wiring (`power::start`, the
    system-bus connector, `PowerProfileAction::start`). The rest of `main.rs` stays in;
  - for now, the `pactl` name guard (`is_safe_name`, `check`, `check_node`): its
    mutants that let a name through make `unsafe_names_never_reach_pactl` run the
    system's real `pactl`, and tests never touch the system's audio. A pure test still
    pins `is_safe_name`. The exclusion goes once `PactlBackend` has a seam for that test.

  Some exclusions in `.cargo/mutants.toml` are line numbers (cargo-mutants can't tell a
  `cfg` block from the code around it): after editing `src/platform.rs` or
  `src/opendeck_state.rs`, check them against `cargo mutants --list`.
- **Baseline:** 82.3% on 2026-12-06 (1153 mutants: 697 caught, 10 timed out, 152
  missed, 294 unviable and left out; about 37 minutes locally with `-j 2`). Score =
  (caught + timeout) / (caught + timeout + missed).
- **Threshold:** 77 (baseline floor minus 5), the `threshold` input in
  `.github/workflows/mutation.yml`: the full run fails below it. Raise it as the score
  improves; don't lower it to get a red run through.
- **Report:** `mutants.out/` (`missed.txt` lists the survivors, `outcomes.json` the
  counts, `log/` one log per mutant).
- **CI:** `.github/workflows/mutation.yml` calls `opendeck-plugin-ci`'s reusable
  `mutation.yml`. Every Monday at 04:07 UTC (and on demand with
  `gh workflow run mutation.yml`) it runs every mutant and checks the threshold. That
  job may take 180 minutes (`timeout-minutes`): the full run takes about 37 minutes
  locally and roughly 2.5 times that on GitHub. On pull requests touching `src/`,
  `Cargo.toml`, `Cargo.lock` or `.cargo/mutants.toml` it mutates only the changed lines
  and only reports; it never blocks a merge and is not a required check. Both upload
  `mutants.out/` as the `mutation-report` artifact (14 days).
- **Equivalent mutants:** when a surviving mutant can't change behaviour, add an
  `exclude_re` entry matching its name (as `cargo mutants --list` prints it) to
  `.cargo/mutants.toml`, with a comment giving the reason. `exclude_re` is also used,
  temporarily and with a reason, for mutants whose tests would reach the real system,
  until the test gets a seam. Don't skip a mutant just because no test catches it; add
  the test.

## Releasing

1. Bump `version` in `Cargo.toml` and `Version` in `assets/manifest.json` together
   (a test and `build.mjs` both fail if they differ), and merge that.
2. Push a `vX.Y.Z` tag matching that version. The release workflow re-runs the
   checks, builds the Linux x86_64 binary and the macOS one (on a macOS runner) and
   creates a **draft** release with the bundle, `SHA256SUMS` and a build-provenance
   attestation (check it with `gh attestation verify` on the draft's bundle). The draft's notes
   start with the smoke-test checklist above, unticked, under an `UNVERIFIED` line
   (`scripts/release-body.mjs`), followed by the generated change list.
3. Install the draft's bundle on Linux and on a Mac, run the smoke-test checklist, write
   the release's smoke log, tick or annotate every item in the draft's notes, link the
   log and delete the `UNVERIFIED` line. The release notes are the record; a draft whose
   notes still say `UNVERIFIED` is not published. Then publish with
   `scripts/publish-release.sh vX.Y.Z`, which refuses while the notes say `UNVERIFIED`
   or while GitHub's immutable releases setting is off. Ansible installs the latest
   *published* release, so publishing is what deploys it. Published releases are
   immutable: the assets and the tag are frozen, so a broken release is fixed with a new
   version, never by replacing an asset (`gh api repos/jfms7s/opendeck-utilities/immutable-releases`
   must report `"enabled":true`; a release published while it is off stays mutable).

## License

MIT — see [LICENSE](LICENSE).
