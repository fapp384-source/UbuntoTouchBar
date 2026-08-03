#!/usr/bin/env bash
set -Eeuo pipefail
if [[ ${EUID} -ne 0 ]]; then echo "Run with sudo." >&2; exit 1; fi
systemctl disable --now touchbar-terminal.service 2>/dev/null || true
rm -f /etc/systemd/system/touchbar-terminal.service
rm -f /etc/udev/rules.d/99-touchbar-terminal.rules
rm -f /usr/local/sbin/touchbar-terminal
rm -f /usr/local/libexec/touchbar-terminal-diagnose
rm -rf /usr/local/share/doc/touchbar-terminal
systemctl daemon-reload
udevadm control --reload-rules
printf 'Removed. Configuration left at /etc/touchbar-terminal/config.toml\n'
printf 'To restore tiny-dfr, reinstall/enable it manually if you used it before.\n'
