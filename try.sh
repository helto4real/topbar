#!/bin/sh
# Provkör topbar i stället för Waybar. Ctrl+C avslutar, och då kommer Waybar tillbaka.
# Inget sparas och inga inställningar ändras.
set -eu
cd "$(dirname "$0")"
cargo build --release

waybar=$(pgrep -x waybar || true)
# SIGUSR1 döljer Waybar, och visar den igen nästa gång.
toggle_waybar() {
    [ -z "$waybar" ] || kill -USR1 $waybar 2>/dev/null || true
}
trap toggle_waybar EXIT
trap 'exit 0' HUP INT TERM
toggle_waybar

echo "topbar är igång. Ctrl+C avslutar och tar tillbaka Waybar."
./target/release/topbar --config "${1:-config.example.toml}"
