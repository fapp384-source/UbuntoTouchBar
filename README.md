# UbuntoTouchBar Terminal 1.0

> **Author**: Made by Enrovix AI

A compact local terminal for an Intel MacBook Pro Touch Bar running Ubuntu/T2 Linux headlessly.

This rebuild replaces the original one-command renderer with a real interactive terminal session and adds boot startup, Ubuntu password authentication, keyboard/touch input, scrollback, diagnostics, and safer DRM cleanup.

## Main features

- Real pseudo-terminal (PTY), not buffered `bash -c` output.
- Interactive shells, `ssh`, `tmux`, editors, package managers, and terminal agents.
- Ubuntu authentication through `/bin/login` and PAM. This application never stores or verifies the password itself.
- Automatic startup at boot through systemd; the login screen returns after logout.
- Dynamic DRM card, connector, mode, pitch, and orientation detection—no hard-coded `/dev/dri/card2`.
- Direct physical-keyboard input with Ctrl, Alt, Shift, Caps Lock, arrows, Home/End, Page Up/Down, Insert/Delete, and F1-F12.
- Touch Bar buttons plus swipe-to-scroll and tap-to-follow.
- 24-row virtual terminal, 5,000-row scrollback by default, cursor auto-follow, and manual scrolling.
- Event-driven redraw, idle dimming, screen-off, and automatic wake on input.
- Device hot-plug recovery, service restart protection, diagnostics, and uninstall support.
- DRM framebuffer/CRTC restoration on a clean shutdown.

## Required hardware support

This application is userspace software. Ubuntu must already expose:

1. the Touch Bar as a DRM display, normally through `appletbdrm`; and
2. the Touch Bar touch surface plus a physical keyboard through evdev.

Check the driver before installation:

```bash
modinfo appletbdrm
```

A missing module must be fixed in the T2 Linux/kernel setup first. The application cannot create kernel-level Touch Bar support by itself.

## Install

The installer needs internet access once to install Ubuntu build packages, Rust, and Rust crates.

Extract the ZIP on the MacBook and run:

```bash
cd touchbar-terminal-rs
sudo ./install.sh
```

When invoked through `sudo`, the installer uses `$SUDO_USER`. You can also provide the exact Ubuntu login username explicitly:

```bash
sudo ./install.sh your_username
```

The installer deliberately stops before enabling the boot service if any of these steps fail:

- dependency installation;
- Rust unit tests;
- release build; or
- local DRM, Touch Bar, and keyboard hardware checks.

After a successful installation, the Touch Bar opens `/bin/login your_username` at boot and asks for that user's normal Ubuntu password. Password echo is controlled by Linux login/PAM. Logging out returns to the password prompt.

## Keyboard-layout warning

The direct evdev key-to-character mapping is currently **US-QWERTY**. Linux key positions are converted directly because no desktop keymap service exists in this headless path.

If your physical keyboard has another printed layout, type passwords according to US-QWERTY key positions, or adapt `key_bytes()` in `src/input.rs` before installation. Letters, numbers, modifiers, navigation keys, and common punctuation are supported.

## Touch controls

The right side contains six compact touch targets:

| Button | Action |
|---|---|
| `UP` | Scroll two virtual terminal rows upward |
| `DN` | Scroll downward |
| `LIVE` / `END` | Return to the live cursor |
| `ESC` | Send Escape (important on Touch Bar models without a physical Escape key) |
| `ENTER` | Send Enter |
| `^C` | Send Ctrl+C |

On the terminal area:

- swipe toward the right to scroll upward;
- swipe toward the left to scroll downward; and
- tap to return to the live cursor.

The physical keyboard remains the main text-entry device. Its evdev device is grabbed while the service is running so the same password keystrokes are not also delivered to a hidden Linux console. The kernel releases that grab when the process exits.

## Terminal agents

The application exposes an `xterm-256color` PTY. Interactive CLI agents and prompts can therefore receive terminal escape sequences normally. Only about two text rows fit physically, while the backing terminal remains 24 rows high and can be scrolled.

Use `tmux` for long-running work:

```bash
tmux new -s agent
```

Reconnect later with:

```bash
tmux attach -t agent
```

## Configuration

Edit the installed configuration:

```bash
sudo nano /etc/touchbar-terminal/config.toml
sudo systemctl restart touchbar-terminal
```

Defaults:

```toml
username = "your_username"
login_program = "/bin/login"
font_path = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
font_size = 19.0
terminal_rows = 24
scrollback_rows = 5000
controls_width = 430
brightness = 2
idle_dim_seconds = 120
idle_off_seconds = 600
rescan_seconds = 3
```

## Hardware check and diagnostics

Run the same non-destructive hardware check used by the installer:

```bash
sudo /usr/local/sbin/touchbar-terminal --check \
  --config /etc/touchbar-terminal/config.toml
```

View logs and the bundled diagnostic report:

```bash
journalctl -u touchbar-terminal -f
sudo /usr/local/libexec/touchbar-terminal-diagnose
```

Useful manual checks:

```bash
lsmod | grep appletb
ls -l /dev/dri /dev/input
cat /sys/class/input/event*/device/name | grep -i 'Touch Bar'
```

If the service cannot become DRM master, another Touch Bar/display daemon may own the device. The installer disables known conflicting services. To repeat that manually:

```bash
sudo systemctl disable --now tiny-dfr touchbar-control touchbar-c-terminal 2>/dev/null || true
sudo systemctl restart touchbar-terminal
```

## Headless recovery safety

Treat this as the only **local interactive console** only after several successful cold-boot tests. Keep SSH enabled and tested from another device. Do not remove SSH until you are prepared to recover through external boot media if a future kernel or Touch Bar driver update breaks hardware exposure.

The application intentionally does not disable SSH, serial consoles, recovery boot paths, or Linux virtual consoles.

## Build without enabling on current hardware

For development on a machine without the Touch Bar devices, you may skip only the hardware check:

```bash
sudo env TOUCHBAR_SKIP_HARDWARE_CHECK=1 ./install.sh your_username
```

This does not make the service useful without compatible DRM and evdev hardware.

## Uninstall

```bash
sudo ./uninstall.sh
```

The uninstall script keeps `/etc/touchbar-terminal/config.toml` as a recovery backup.

## Validation scope

The target installer runs the real Rust tests and release compiler before touching the boot service, then probes the actual machine's hardware. See `VALIDATION.md` for the distinction between static package checks and hardware validation.
