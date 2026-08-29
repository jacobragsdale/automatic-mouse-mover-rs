# Automatic Mouse Mover (Rust)

A native Apple Silicon rewrite of [prashantgupta24/automatic-mouse-mover][upstream],
whose last release is Intel-only and no longer maintained. Same behaviour, in
Rust, against the macOS frameworks directly — no Go, no cgo, no `robotgo`. The
menu is pared back to Start / Stop / Quit; there is no About box, no icon picker
and no settings file.

It keeps your Mac awake by nudging the mouse pointer, but **only** while you are
not using it. Because it moves the pointer for real, the machine stays *active*
rather than merely awake, so Slack and friends never flip you to `Away`.

## Build and install

Needs a Rust toolchain (`rustup`). Then:

```sh
make          # builds bin/amm.app and opens the folder
```

Drag `amm.app` into `/Applications` like any other app, and launch it. The icon
appears in the menu bar and the app starts working immediately.

Other targets: `make build`, `make start` (run without bundling), `make test`,
`make vet`, `make clean`. One test actually moves the pointer and is skipped by
default; run it with `cargo test -- --ignored`.

## Granting access for moving the mouse cursor

macOS will not let an app move the pointer until you allow it. On launch, amm
asks, and macOS shows its standard *"amm would like to control this computer"*
prompt with a button through to:

> System Settings → Privacy & Security → Accessibility

Switch `amm` on there. Until you do, every mouse event amm posts is silently
dropped: it logs `Mouse pointer cannot be moved`, and after ten consecutive
failures it says so in an alert (at most once a day).

The bundle is signed ad-hoc, so **its signature changes every time you rebuild
it**, and macOS treats a rebuilt app as a new one. If an old entry is left in the
Accessibility list, the new build can end up looking allowed while actually being
denied. Clear it and start fresh:

```sh
tccutil reset Accessibility com.pg.amm
```

then relaunch and answer the prompt again.

## How it works

Two clocks. Every 10 seconds a *worker* tick asks three handlers whether
anything happened:

| handler | what it watches | how |
| --- | --- | --- |
| `cursor-move` | the pointer sitting somewhere new | `CGEventGetLocation` |
| `mouse-click` | a left click since the last check | `CGEventSourceSecondsSinceLastEventType` |
| `screen-change` | the focused window's title changing | Accessibility API (`AXFocusedWindow` → `AXTitle`) |

Every 60 seconds a *heartbeat* reports what they found. If a whole heartbeat
goes by with nothing at all, the pointer is nudged 10px diagonally; the
direction flips after each successful move, so it oscillates between two
adjacent positions. Sleep and wake arrive separately, pushed by
`NSWorkspaceWillSleepNotification` / `NSWorkspaceDidWakeNotification` — there is
nothing to keep awake while the machine is asleep.

The nudge is a posted `kCGEventMouseMoved`, not a cursor warp. That distinction
is the whole app: warping moves the pointer without resetting the system idle
timer, and it is also why Accessibility permission is required.

Note that AMM's own nudge is itself pointer movement, so the following heartbeat
sees `cursor-move` activity and skips. Left idle, the pointer therefore moves
about once every two minutes. This matches the original.

## The menu

**Start**, **Stop**, **Quit**. The app starts running as soon as it launches.

## Differences from the Go version

The menu is smaller: no About box, no icon picker, and therefore no
`settings.json` in `~/Library/Application Support/amm`.

One deliberate fix. Upstream stamps `lastErrorTime` immediately before testing
whether 24 hours have passed since it, so the "cannot move the mouse" alert can
never fire — the very thing meant to tell you that Accessibility access is
missing. Here the cooldown is measured against the last alert actually shown, so
the first alert appears after ten consecutive failures (about ten minutes) and
then at most daily, as the message claims.

Everything else about how it decides when to move the pointer behaves
identically, down to the timings.

## Credit

All of the design, the icon and the original implementation are
[Prashant Gupta's][upstream]. MIT licensed; see `LICENSE`.

[upstream]: https://github.com/prashantgupta24/automatic-mouse-mover
