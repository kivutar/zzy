# zzy

zzy is a GPU-rendered terminal emulator, built with [GPUI](https://www.gpui.rs/)
(the UI framework behind the Zed editor) and
[alacritty_terminal](https://crates.io/crates/alacritty_terminal) for terminal
emulation. It is an independent project, not affiliated with Zed Industries.

![zzy screenshot](docs/screenshot.png)

Features:
- Tabs
- Themes and adjustable window opacity, with background blur
- A red window tint while running as root, and a green one during SSH sessions
- Clickable links (OSC 8): hover to see where they lead, Ctrl+click to open
  HTTP(S) links in your browser, even from an SSH session
- Settings editable from a built-in panel, saved to
  `~/.config/zzy/settings.toml`
- English and Japanese interface, following the system language by default
- Zen mode, custom themes and custom shortcuts

## Download

Builds for Linux, Windows and macOS, on x86_64 and arm64, are on the
[releases page](https://github.com/kivutar/zzy/releases).

- **Linux:** needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36
  and later). The archive also holds the desktop entry and icon.
- **Windows:** a single `zzy.exe`, no runtime to install. It isn't signed yet,
  so SmartScreen may ask for confirmation on first launch.
- **macOS:** the binary isn't signed or notarized yet; after extracting, clear
  the quarantine flag with `xattr -d com.apple.quarantine zzy`.

## Building

You need a recent stable Rust toolchain ([rustup](https://rustup.rs/)) and the
system libraries GPUI uses on Linux: Vulkan, Wayland/X11, xkbcommon,
fontconfig and freetype.

On Arch Linux:

```sh
sudo pacman -S --needed base-devel vulkan-icd-loader wayland libxkbcommon libxkbcommon-x11 libxcb fontconfig freetype2
```

On Debian/Ubuntu:

```sh
sudo apt install build-essential pkg-config libvulkan1 libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig-dev libfreetype-dev
```

Then build and run:

```sh
cargo run --release
```

## Installing

Build as your normal user, then install the binary, desktop entry and icon:

```sh
cargo build --release
sudo install -Dm755 target/release/zzy /usr/local/bin/zzy
sudo install -Dm644 assets/linux/zzy.desktop /usr/local/share/applications/zzy.desktop
sudo install -Dm644 assets/icons/hicolor/scalable/apps/zzy.svg /usr/local/share/icons/hicolor/scalable/apps/zzy.svg
```

## Configuration

`settings.toml` only needs what differs from the defaults. All of them, plus an
example `ctrl+backspace` binding:

```toml
[font]
family = "Adwaita Mono"
size = 15.0
line-height = 1.0
bold-text = "bold-font"

[theme]
appearance = "system"
dark = "hami-melon-dark"
light = "hami-melon-light"
minimum-contrast = 45.0

[window]
zen-mode = false
decorations = "auto"
padding = 8.0
opacity = 1.0
blur = true
corner-radius = 0.0
border-width = 1.0
border-when-maximized = false

[tabs]
in-title-bar = false
new-tab-directory = "current"
ignore-program-title = false
tint-root = true
tint-ssh = true

[cursor]
shape = "block"
blink = true

[terminal]
command = ""
login-shell = false
scrollback = 1000
scrollbar = "auto"
bell = "sound"

[interface]
language = "system"
font-family = ".SystemUIFont"
font-size = 16.0

[keybinds]
"ctrl+shift+t" = "new-tab"
"ctrl+shift+w" = "close-tab"
"ctrl+," = "settings"
"f11" = "fullscreen"
"ctrl+shift+c" = "copy"
"ctrl+shift+v" = "paste"
"ctrl+shift+a" = "select-all"
"ctrl+shift+d" = "select-none"
"ctrl+=" = "zoom-in"
"ctrl+-" = "zoom-out"
"ctrl+0" = "zoom-reset"
"ctrl+backspace" = 'text:\x1b\x7f'
```

Use `"unbind"` to remove a default shortcut.

Custom themes go in `~/.config/zzy/themes/`, in
[Alacritty's color format](https://github.com/alacritty/alacritty-theme). The
file name is the theme's name. `bright`, `cursor` and `selection` are optional.

```toml
[colors.primary]
background = "#101014"
foreground = "#d8d8e0"

[colors.cursor]
cursor = "#d8d8e0"

[colors.selection]
background = "#d8d8e0"
text = "#101014"

[colors.normal]
black = "#101014"
red = "#e06c75"
green = "#98c379"
yellow = "#e5c07b"
blue = "#61afef"
magenta = "#c678dd"
cyan = "#56b6c2"
white = "#d8d8e0"

[colors.bright]
black = "#5c6370"
red = "#ff7a85"
green = "#a9d68b"
yellow = "#f0cc8c"
blue = "#74bcff"
magenta = "#d68aee"
cyan = "#66c9d5"
white = "#ffffff"
```

## License

zzy is released under the [MIT License](LICENSE). It builds on GPUI, gpui-kit
and alacritty_terminal, which are under the Apache License 2.0.
