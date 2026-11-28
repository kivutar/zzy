use crate::colors::ThemeOverrides;
use alacritty_terminal::vte::ansi::NamedColor;
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use std::{fs, path::Path, sync::OnceLock};

const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

pub(crate) struct CustomTheme {
    pub(crate) name: String,
    pub(crate) dark: bool,
    pub(crate) palette: ThemeOverrides,
    pub(crate) selection_background: Option<u32>,
    pub(crate) selection_text: Option<u32>,
}

#[derive(Clone, Copy)]
pub struct CustomRef(pub(crate) &'static CustomTheme);

impl std::fmt::Debug for CustomRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.name)
    }
}

impl PartialEq for CustomRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.name == other.0.name
    }
}

impl Eq for CustomRef {}

impl Serialize for CustomRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.name)
    }
}

impl<'de> Deserialize<'de> for CustomRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        all()
            .iter()
            .find(|theme| theme.name == name)
            .map(CustomRef)
            .ok_or_else(|| D::Error::custom(format!("unknown theme {name}")))
    }
}

pub(crate) fn all() -> &'static [CustomTheme] {
    static THEMES: OnceLock<Vec<CustomTheme>> = OnceLock::new();
    THEMES.get_or_init(|| {
        crate::config::themes_dir()
            .map(|dir| load(&dir))
            .unwrap_or_default()
    })
}

fn load(dir: &Path) -> Vec<CustomTheme> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut themes: Vec<CustomTheme> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .filter_map(|path| {
            let name = path.file_stem()?.to_str()?.to_string();
            let parsed = fs::read_to_string(&path)
                .map_err(|err| err.to_string())
                .and_then(|text| parse(name, &text));
            parsed
                .map_err(|err| eprintln!("zzy: ignoring theme {}: {err}", path.display()))
                .ok()
        })
        .collect();
    themes.sort_by(|a, b| a.name.cmp(&b.name));
    themes
}

fn parse(name: String, text: &str) -> Result<CustomTheme, String> {
    let table: toml::Table = toml::from_str(text).map_err(|err| err.to_string())?;
    let colors = table
        .get("colors")
        .and_then(|value| value.as_table())
        .ok_or("no [colors] table")?;
    let color = |group: &str, key: &str| -> Option<u32> {
        parse_color(colors.get(group)?.get(key)?.as_str()?)
    };
    let required = |group: &str, key: &str| {
        color(group, key).ok_or_else(|| format!("missing or invalid colors.{group}.{key}"))
    };

    let default_bg = required("primary", "background")?;
    let default_fg = required("primary", "foreground")?;
    let mut indexed = [0; 16];
    for (i, key) in ANSI_NAMES.iter().enumerate() {
        indexed[i] = required("normal", key)?;
        indexed[i + 8] = color("bright", key).unwrap_or(indexed[i]);
    }
    let named: Vec<(NamedColor, u32)> = color("cursor", "cursor")
        .map(|cursor| (NamedColor::Cursor, cursor))
        .into_iter()
        .collect();

    Ok(CustomTheme {
        name,
        dark: luminance(default_bg) < 0.5,
        selection_background: color("selection", "background"),
        selection_text: color("selection", "text"),
        palette: ThemeOverrides {
            indexed,
            named: named.leak(),
            default_fg,
            default_bg,
            border: mix(default_bg, default_fg, 0.12),
        },
    })
}

fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#').or_else(|| text.strip_prefix("0x"))?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(|rgb| rgb << 8 | 0xff)
}

fn channels(color: u32) -> [f32; 3] {
    [24, 16, 8].map(|shift| ((color >> shift) & 0xff) as f32)
}

fn luminance(color: u32) -> f32 {
    let [r, g, b] = channels(color);
    (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0
}

fn mix(from: u32, to: u32, amount: f32) -> u32 {
    let (from, to) = (channels(from), channels(to));
    let [r, g, b] = [0, 1, 2].map(|i| (from[i] + (to[i] - from[i]) * amount).round() as u32);
    r << 24 | g << 16 | b << 8 | 0xff
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = r##"
[colors.primary]
background = "#101010"
foreground = "0xf0f0f0"

[colors.normal]
black = "#000000"
red = "#ff0000"
green = "#00ff00"
yellow = "#ffff00"
blue = "#0000ff"
magenta = "#ff00ff"
cyan = "#00ffff"
white = "#ffffff"
"##;

    #[test]
    fn reads_alacritty_themes() {
        let theme = parse("mine".into(), THEME).unwrap();
        assert!(theme.dark);
        assert_eq!(theme.palette.default_bg, 0x101010ff);
        assert_eq!(theme.palette.default_fg, 0xf0f0f0ff);
        assert_eq!(theme.palette.indexed[1], 0xff0000ff);
        assert_eq!(theme.palette.indexed[9], 0xff0000ff);
        assert_eq!(theme.selection_background, None);
        assert_eq!(theme.selection_text, None);
    }

    #[test]
    fn reads_selection_colors() {
        let text =
            format!("{THEME}\n[colors.selection]\nbackground = \"#d8d8d8\"\ntext = \"#000000\"\n");
        let theme = parse("mine".into(), &text).unwrap();
        assert_eq!(theme.selection_background, Some(0xd8d8d8ff));
        assert_eq!(theme.selection_text, Some(0x000000ff));
    }

    #[test]
    fn rejects_incomplete_themes() {
        assert!(parse("x".into(), "[colors.primary]\nbackground = \"#000000\"").is_err());
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("red"), None);
    }
}
