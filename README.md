# topbar

A status bar for Hyprland, written in Rust. One process, no scripts. Colors are Catppuccin Mocha.

![A desktop with the bar at the top and a dark ring of stone blocks as wallpaper](docs/desktop.jpg)

![The right half of the bar: volume, Bluetooth, disk, CPU, memory and GPU with one-minute graphs](docs/topbar.png)

## What it shows

- **Workspaces.** Click to switch. Peach means a window there wants your attention.
- **Agents in ttymux**, a terminal that is not released yet. The robot is yellow when at least one agent has
  a question for you, lavender when somebody works and grey when nothing goes on. After it is how many work,
  and `? 1` how many wait for you. Click to go to the one that has waited longest. When ttymux does not run
  or is not installed, nothing is there.
- **Date and time**, with a calendar when you hover.
- **Volume.** Scroll to change it, click to open a mixer.
- **Bluetooth.** Blue when connected, teal when the sound goes there, red when it is off.
- **Free disk space, CPU temperature, CPU, memory, GPU and VRAM.** The graphs show the last minute.
  Values turn yellow and then red at limits you set.
- **GPU queue.** Which program the Imagine proxy has given the GPU to, and what is waiting. The
  colored line under the GPU graph shows who had it: blue for LLM, peach for Imagine, green for
  ComfyUI. Set `unload` under `[commands]` for a small button that unloads the resting model.

Everything has a tooltip. Sound, Bluetooth, workspaces and agents are updated when they change. The rest
is read once a second, straight from the kernel and the NVIDIA driver.

## Requirements

- Hyprland. Both the Lua and the older configuration format work.
- Rust 1.92 or later, and the libraries for Cairo, Pango and PulseAudio (PipeWire's version is fine).
- The font Iosevka Nerd Font, or another Nerd Font set in the configuration.
- An NVIDIA card for GPU and VRAM. Without one they show `n/a`.
- A ttymux that has `ttymux ctl agents`, if you want the robot. It is not needed for the rest.

The bar is 30 pixels high. It has only been tested on one 3840x2160 screen at scale 1.25, and briefly
at 1.0, 1.2 and 1.5. Tooltips and terminal output are partly in Swedish, and so are the code comments.

## Try it

```sh
./try.sh
```

This hides Waybar, runs topbar, and brings Waybar back when you press Ctrl+C.

## Install

```sh
git clone https://github.com/helto4real/topbar
cd topbar
cargo build --release
install -Dm755 target/release/topbar ~/.local/bin/topbar
install -Dm644 config.example.toml ~/.config/topbar/config.toml
```

Then start `topbar` from the Hyprland configuration.

## Configuration

The file is `~/.config/topbar/config.toml`. Everything in it is optional, and
[config.example.toml](config.example.toml) lists every setting.

```sh
killall -SIGUSR2 topbar   # reload the configuration
killall -SIGUSR1 topbar   # hide or show the bar
```

The numbers of agents come from `ttymux ctl agents --follow`, which prints a line of JSON each time they
change, for example `{"waiting": 1, "working": 3, "subagents": 2, "done": 0, "failed": 0}`, or `null` when
ttymux does not run. A click runs `ttymux ctl next-agent` and focuses the window with the process id that
it prints. Set `command` under `[agents]` or `agents` under `[commands]` to run something else, or to `""`
to turn the robot or its click off. topbar stops these commands when it ends.

If the file has an error, topbar shows a notification and keeps the settings it had.

## Development

```sh
cargo test
cargo run --features png --example render -- /tmp   # draw the bar to PNG files, no compositor needed
```

`mockups/index.html` is the interactive mockup the design was picked from. topbar is number 3a.

## License

MIT, see [LICENSE](LICENSE). The mockup embeds a few characters of Iosevka Nerd Font, which has its own
license, the SIL Open Font License 1.1. The wallpaper in the pictures was
rendered for this project and has the same license as the code.
