#!/usr/bin/env bash
set -Eeuo pipefail

PROJECT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
TARGET_USER="${1:-${SUDO_USER:-}}"
export CARGO_HOME="${CARGO_HOME:-/root/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-/root/.rustup}"

fail() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

if [[ ${EUID} -ne 0 ]]; then
  fail "Run: sudo ./install.sh [ubuntu-username]"
fi
if [[ -z "${TARGET_USER}" || "${TARGET_USER}" == root ]]; then
  fail "Provide the normal Ubuntu login username: sudo ./install.sh <ubuntu-username>"
fi
if ! id "${TARGET_USER}" >/dev/null 2>&1; then
  fail "Ubuntu user '${TARGET_USER}' does not exist."
fi
[[ -x /bin/login ]] || fail "/bin/login is missing; install the login package first."

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends \
  build-essential curl pkg-config libdrm-dev libudev-dev \
  fonts-dejavu-core ca-certificates

if [[ ! -x "${CARGO_HOME}/bin/rustup" ]]; then
  rustup_script="$(mktemp)"
  trap 'rm -f "${rustup_script:-}"' EXIT
  curl --location --proto '=https' --tlsv1.2 --fail --silent --show-error \
    https://sh.rustup.rs -o "${rustup_script}"
  sh "${rustup_script}" -y --profile minimal --default-toolchain stable --no-modify-path
fi
export PATH="${CARGO_HOME}/bin:${PATH}"
rustup toolchain install stable --profile minimal
rustup default stable
cargo --version
rustc --version

for unit in \
  touchbar-terminal.service touchbar-rust-terminal.service touchbar-terminal-rs.service \
  tiny-dfr.service touchbar-control.service touchbar-c-terminal.service \
  touchbar-wireless-display.service touchbar-wireless-ui.service; do
  systemctl disable --now "${unit}" 2>/dev/null || true
done

cd "${PROJECT_DIR}"
cargo generate-lockfile
cargo test --release --locked
cargo build --release --locked

install -Dm0755 target/release/touchbar-terminal /usr/local/sbin/touchbar-terminal
install -Dm0644 systemd/touchbar-terminal.service /etc/systemd/system/touchbar-terminal.service
install -Dm0644 udev/99-touchbar-terminal.rules /etc/udev/rules.d/99-touchbar-terminal.rules
install -Dm0644 README.md /usr/local/share/doc/touchbar-terminal/README.md
install -Dm0755 scripts/diagnose.sh /usr/local/libexec/touchbar-terminal-diagnose
install -d -m0700 /etc/touchbar-terminal

cat <<EOF > /etc/touchbar-terminal/config.toml
username = "${TARGET_USER}"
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
EOF
chmod 0600 /etc/touchbar-terminal/config.toml

udevadm control --reload-rules
modprobe appletbdrm 2>/dev/null || true
udevadm trigger --subsystem-match=input || true
udevadm trigger --subsystem-match=drm || true
udevadm settle --timeout=20 || true

for unit in tiny-dfr.service touchbar-control.service touchbar-c-terminal.service touchbar-wireless-display.service touchbar-wireless-ui.service; do
  systemctl mask "${unit}" 2>/dev/null || true
  systemctl stop "${unit}" 2>/dev/null || true
done
pkill -9 tiny-dfr touchbar-wireless 2>/dev/null || true
sleep 1

if [[ "${TOUCHBAR_SKIP_HARDWARE_CHECK:-0}" != 1 ]]; then
  /usr/local/sbin/touchbar-terminal --check --config /etc/touchbar-terminal/config.toml || {
    /usr/local/libexec/touchbar-terminal-diagnose || true
    fail "Touch Bar hardware check failed. The app was built but the service was not enabled."
  }
fi

systemctl daemon-reload
systemctl enable --now touchbar-terminal.service
sleep 2
if ! systemctl is-active --quiet touchbar-terminal.service; then
  systemctl --no-pager --full status touchbar-terminal.service || true
  journalctl -u touchbar-terminal.service -b --no-pager -n 100 || true
  fail "touchbar-terminal.service did not stay active."
fi
systemctl --no-pager --full status touchbar-terminal.service

cat <<MSG

Installed successfully.
- Boot login: the Touch Bar asks for ${TARGET_USER}'s normal Ubuntu password.
- Diagnostics: sudo /usr/local/libexec/touchbar-terminal-diagnose
- Logs:        journalctl -u touchbar-terminal -f
- Config:      sudo nano /etc/touchbar-terminal/config.toml

Keep SSH enabled as an emergency recovery path on a headless machine.
MSG
