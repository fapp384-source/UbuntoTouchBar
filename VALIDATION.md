# Validation Notes

## Included safeguards

- `cargo test --release --locked` runs before installation.
- `cargo build --release --locked` must succeed before files are installed.
- `touchbar-terminal --check` must find a usable DRM Touch Bar display, Touch Bar evdev device, and physical keyboard before systemd is enabled.
- The installer aborts and prints diagnostics when the hardware check fails.
- systemd restarts the service after failures and has no start-rate lockout.
- input devices are rescanned and reattached after disconnects.
- framebuffer, CRTC, mapped memory, dumb buffer, DRM master, and evdev grabs are released/restored during shutdown where the kernel permits it.

## What static review cannot prove

A Touch Bar DRM program cannot be fully validated away from the exact MacBook/kernel combination. Kernel module versions, DRM mode orientation, input-axis ranges, backlight sysfs paths, and competing daemons can differ.

For that reason, do not claim a successful deployment until all of these pass on the MacBook:

```bash
sudo ./install.sh your_username
systemctl is-active touchbar-terminal
sudo /usr/local/libexec/touchbar-terminal-diagnose
```

Then test:

1. a cold boot;
2. correct and incorrect login passwords;
3. Shift/Ctrl/Alt, arrows, punctuation, and backspace;
4. touch buttons, swipe scrolling, and cursor follow;
5. `tmux`, an interactive agent, and a full-screen terminal program;
6. logout and login respawn;
7. keyboard/Touch Bar device reconnect where applicable; and
8. SSH recovery from another machine.
