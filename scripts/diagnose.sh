#!/usr/bin/env bash
set -u
section() { printf '\n===== %s =====\n' "$1"; }
section "Kernel"
uname -a
section "T2 / Touch Bar modules"
lsmod | grep -E 'appletb|apple_bce|apple-bce|hid_apple|hid_multitouch' || true
modinfo appletbdrm 2>&1 | sed -n '1,25p' || true
section "DRM nodes"
ls -l /dev/dri 2>&1 || true
for f in /sys/class/drm/card*/status; do [[ -e "$f" ]] && echo "$f: $(cat "$f")"; done
section "Input devices"
for f in /sys/class/input/event*/device/name; do [[ -e "$f" ]] && echo "${f%/device/name}: $(cat "$f")"; done
section "Touch Bar backlight"
find /sys/class/backlight -maxdepth 2 -type f \( -name brightness -o -name max_brightness -o -name bl_power \) -print -exec cat {} \; 2>/dev/null || true
section "Service"
systemctl --no-pager --full status touchbar-terminal.service 2>&1 || true
section "Recent logs"
journalctl -u touchbar-terminal.service -b --no-pager -n 100 2>&1 || true
section "Config"
sed -E 's/(password|secret|token).*/\1 = REDACTED/I' /etc/touchbar-terminal/config.toml 2>/dev/null || true
