import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import qs.Commons

// Omarchy shell service plugin for omarchy-particles.
//
// Runs the GPU-rendered Rust binary (`omarchy-particles`) in two modes:
//   1. Live desktop background (`--mode background`) on the `bottom` layer
//      (above Omarchy's wallpaper, below all windows). When covered by a
//      window, screensaver, or lock screen, Wayland stops sending frame
//      callbacks and the process sleeps at ~0% CPU.
//   2. Screensaver (`--mode screensaver [--lock]`) on the `overlay` layer
//      after `idle.screensaver` seconds from `~/.config/omarchy/shell.json`,
//      respecting stay-awake and app inhibitors.
//
// IPC commands (`omarchy-shell particles.network <cmd>`):
//   show                Show the screensaver immediately
//   lock                Show the screensaver and lock on first input
//   hide                Dismiss the screensaver
//   wallpaper on|off|toggle
//   reload              Restart the background process (e.g. after editing config.toml)
//   state               Print current plugin state as JSON
Item {
  id: root

  property var shell: null
  property var manifest: null
  property bool shown: false
  property bool lockOnLeave: false

  // Path to the binary (resolved via PATH by default; override if needed).
  property string binary: "omarchy-particles"

  // idle.screensaver from shell.json, matching Omarchy's built-in screensaver.
  property int timeout: 150
  function readTimeout() {
    var config
    try { config = JSON.parse(shellConfig.text()) } catch (error) { return }
    var value = config && config.idle ? config.idle.screensaver : undefined
    var seconds = Number(value)
    root.timeout = value === undefined || !isFinite(seconds) ? 150 : Math.round(seconds)
  }

  FileView {
    id: shellConfig
    path: Quickshell.env("HOME") + "/.config/omarchy/shell.json"
    watchChanges: true
    printErrors: false
    onLoaded: root.readTimeout()
    onFileChanged: reload()
  }

  readonly property bool locked: !!(shell && shell.sessionLocked)

  onLockedChanged: if (locked) hide()

  function hide() {
    root.shown = false
    root.lockOnLeave = false
  }

  function maybeShow(text) {
    var status
    try { status = JSON.parse(text) } catch (error) { return }
    if (!status || status.enabled !== true) return
    if (Array.isArray(status.appInhibitors) && status.appInhibitors.length > 0) return
    if (root.locked || !idleMonitor.isIdle) return
    root.shown = true
  }

  IdleMonitor {
    id: idleMonitor
    enabled: root.timeout > 0 && !root.shown && !root.locked && !rearm.running
    timeout: Math.max(1, root.timeout)
    respectInhibitors: true
    onIsIdleChanged: if (isIdle && !statusProbe.running) statusProbe.running = true
  }

  onTimeoutChanged: rearm.restart()
  Timer { id: rearm; interval: 150 }

  Process {
    id: statusProbe
    command: ["omarchy-shell", "idle", "status"]
    stdout: StdioCollector { onStreamFinished: root.maybeShow(text) }
  }

  // Live wallpaper is enabled unless this state marker file exists.
  readonly property string wallpaperOffPath: Quickshell.env("HOME") + "/.local/state/particles.network/wallpaper-off"
  property bool wallpaperOn: true
  property bool restartingWallpaper: false

  FileView {
    id: wallpaperOff
    path: root.wallpaperOffPath
    watchChanges: true
    printErrors: false
    onLoaded: root.wallpaperOn = false
    onLoadFailed: root.wallpaperOn = true
    onFileChanged: reload()
  }

  function setWallpaper(on) {
    wallpaperWriter.command = on
      ? ["rm", "-f", root.wallpaperOffPath]
      : ["bash", "-c", "mkdir -p \"$(dirname \"$1\")\" && touch \"$1\"", "_", root.wallpaperOffPath]
    wallpaperWriter.running = true
    root.wallpaperOn = on
  }
  Process { id: wallpaperWriter }

  // Automatically reload the live background when the Omarchy theme accent changes.
  property string lastAccent: String(Color.accent)
  Connections {
    target: Color
    function onAccentChanged() {
      var next = String(Color.accent)
      if (next !== root.lastAccent) {
        root.lastAccent = next
        root.reloadWallpaper()
      }
    }
  }

  // Desktop background process (bottom layer, ~0% CPU when covered).
  // Automatically restarts after a short backoff if it exits unexpectedly
  // (e.g. compositor closing the layer surface on monitor scale/DPMS changes).
  Process {
    id: wallpaperProcess
    running: root.wallpaperOn && !root.restartingWallpaper
    command: [root.binary, "--mode", "background"]
    onExited: {
      if (root.wallpaperOn && !root.restartingWallpaper) {
        root.restartingWallpaper = true
        crashRestartTimer.restart()
      }
    }
  }

  Timer {
    id: reloadTimer
    interval: 150
    onTriggered: root.restartingWallpaper = false
  }

  Timer {
    id: crashRestartTimer
    interval: 1000
    onTriggered: root.restartingWallpaper = false
  }

  function reloadWallpaper() {
    if (!root.wallpaperOn) return
    root.restartingWallpaper = true
    reloadTimer.restart()
  }

  // Screensaver process (overlay layer, exits cleanly on dismiss or after lock covers it).
  Process {
    id: screensaverProcess
    running: root.shown
    command: root.lockOnLeave
      ? [root.binary, "--mode", "screensaver", "--lock"]
      : [root.binary, "--mode", "screensaver"]
    onExited: {
      root.shown = false
      root.lockOnLeave = false
    }
  }

  ShellIpc {
    target: "particles.network"
    function show(): string {
      root.lockOnLeave = false
      root.shown = true
      return "ok"
    }
    function lock(): string {
      root.lockOnLeave = true
      root.shown = true
      return "ok"
    }
    function hide(): string {
      root.hide()
      return "ok"
    }
    function wallpaper(mode: string): string {
      root.setWallpaper(mode === "toggle" ? !root.wallpaperOn : mode !== "off")
      return root.wallpaperOn ? "on" : "off"
    }
    function reload(): string {
      root.reloadWallpaper()
      return "ok"
    }
    function state(): string {
      return JSON.stringify({
        shown: root.shown,
        wallpaper: root.wallpaperOn,
        lockOnLeave: root.lockOnLeave,
        idle: idleMonitor.isIdle,
        timeout: root.timeout,
        locked: root.locked
      })
    }
  }
}
