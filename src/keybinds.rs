use gpui_kit::{Keystroke, Modifiers};
use std::collections::BTreeMap;

pub type Keybinds = BTreeMap<String, String>;

const UNBIND: &str = "unbind";

const DEFAULTS: &[(&str, &str)] = &[
    ("ctrl-shift-t", "new-tab"),
    ("ctrl-shift-w", "close-tab"),
    ("ctrl-,", "settings"),
    ("f11", "fullscreen"),
    ("ctrl-shift-c", "copy"),
    ("ctrl-shift-v", "paste"),
    ("ctrl-shift-a", "select-all"),
    ("ctrl-shift-d", "select-none"),
    ("ctrl-=", "zoom-in"),
    ("ctrl-+", "zoom-in"),
    ("ctrl-shift-=", "zoom-in"),
    ("ctrl-shift-+", "zoom-in"),
    ("ctrl--", "zoom-out"),
    ("ctrl-0", "zoom-reset"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    CloseTab,
    Settings,
    Fullscreen,
    Copy,
    Paste,
    SelectAll,
    SelectNone,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Text(Vec<u8>),
}

impl Action {
    fn parse(text: &str) -> Option<Self> {
        if let Some(text) = text.strip_prefix("text:") {
            return unescape(text).map(Self::Text);
        }
        Some(match text {
            "new-tab" => Self::NewTab,
            "close-tab" => Self::CloseTab,
            "settings" => Self::Settings,
            "fullscreen" => Self::Fullscreen,
            "copy" => Self::Copy,
            "paste" => Self::Paste,
            "select-all" => Self::SelectAll,
            "select-none" => Self::SelectNone,
            "zoom-in" => Self::ZoomIn,
            "zoom-out" => Self::ZoomOut,
            "zoom-reset" => Self::ZoomReset,
            _ => return None,
        })
    }
}

fn unescape(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        bytes.push(match chars.next()? {
            'n' => b'\n',
            'r' => b'\r',
            't' => b'\t',
            'e' => 0x1b,
            '\\' => b'\\',
            'x' => {
                let hex: String = [chars.next()?, chars.next()?].iter().collect();
                u8::from_str_radix(&hex, 16).ok()?
            }
            _ => return None,
        });
    }
    Some(bytes)
}

fn parse_keys(keys: &str) -> Option<Keystroke> {
    let keys = keys.trim().to_ascii_lowercase();
    let mut rest = keys.as_str();
    let mut modifiers = Modifiers::default();
    while let Some((name, tail)) = rest.split_once(['-', '+']) {
        if tail.is_empty() {
            break;
        }
        match name {
            "ctrl" | "control" => modifiers.control = true,
            "alt" => modifiers.alt = true,
            "shift" => modifiers.shift = true,
            "super" | "cmd" => modifiers.platform = true,
            _ => break,
        }
        rest = tail;
    }
    let single = rest.chars().count() == 1;
    if rest.is_empty() || (!single && rest.contains(['-', '+', ' '])) {
        return None;
    }
    Some(Keystroke {
        modifiers,
        key: rest.to_string(),
        key_char: None,
    })
}

fn same_keys(a: &Keystroke, b: &Keystroke) -> bool {
    let (x, y) = (&a.modifiers, &b.modifiers);
    a.key.eq_ignore_ascii_case(&b.key)
        && x.control == y.control
        && x.alt == y.alt
        && x.shift == y.shift
        && x.platform == y.platform
}

fn user_binding<'a>(user: &'a Keybinds, keystroke: &Keystroke) -> Option<&'a str> {
    user.iter()
        .filter(|(_, action)| *action == UNBIND || Action::parse(action).is_some())
        .find(|(keys, _)| parse_keys(keys).is_some_and(|keys| same_keys(&keys, keystroke)))
        .map(|(_, action)| action.as_str())
}

pub fn lookup(user: &Keybinds, keystroke: &Keystroke) -> Option<Action> {
    if let Some(action) = user_binding(user, keystroke) {
        return Action::parse(action);
    }
    DEFAULTS
        .iter()
        .find(|(keys, _)| parse_keys(keys).is_some_and(|keys| same_keys(&keys, keystroke)))
        .and_then(|(_, action)| Action::parse(action))
}

pub fn keys_for(user: &Keybinds, action: &Action) -> Option<Keystroke> {
    user.keys()
        .map(String::as_str)
        .chain(DEFAULTS.iter().map(|(keys, _)| *keys))
        .filter_map(parse_keys)
        .find(|keys| lookup(user, keys).as_ref() == Some(action))
}

pub fn warn_invalid(user: &Keybinds) {
    for (keys, action) in user {
        if parse_keys(keys).is_none() {
            eprintln!("zzy: ignoring keybind with unknown keys {keys:?}");
        } else if action != UNBIND && Action::parse(action).is_none() {
            eprintln!("zzy: ignoring keybind {keys:?} with unknown action {action:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(user: &[(&str, &str)], keys: &'static str) -> Option<Action> {
        let user = user
            .iter()
            .map(|(keys, action)| (keys.to_string(), action.to_string()))
            .collect();
        lookup(&user, &Keystroke::parse(keys).unwrap())
    }

    #[test]
    fn defaults() {
        assert_eq!(press(&[], "ctrl-shift-t"), Some(Action::NewTab));
        assert_eq!(press(&[], "ctrl-shift-w"), Some(Action::CloseTab));
        assert_eq!(press(&[], "ctrl-,"), Some(Action::Settings));
        assert_eq!(press(&[], "ctrl--"), Some(Action::ZoomOut));
        assert_eq!(press(&[], "ctrl-w"), None);
        assert_eq!(press(&[], "ctrl-alt-shift-w"), None);
    }

    #[test]
    fn user_bindings_send_text_and_override_defaults() {
        let user = [
            ("ctrl+backspace", r"text:\x1b\x7f"),
            ("ctrl-shift-w", "unbind"),
            ("ctrl-w", "close-tab"),
        ];
        assert_eq!(
            press(&user, "ctrl-backspace"),
            Some(Action::Text(vec![0x1b, 0x7f]))
        );
        assert_eq!(press(&user, "ctrl-shift-w"), None);
        assert_eq!(press(&user, "ctrl-w"), Some(Action::CloseTab));
    }

    #[test]
    fn invalid_bindings_keep_the_default() {
        assert_eq!(
            press(&[("ctrl-shift-t", "nope")], "ctrl-shift-t"),
            Some(Action::NewTab)
        );
        assert_eq!(unescape(r"\q"), None);
        assert_eq!(unescape(r"\x1"), None);
        assert_eq!(unescape(r"a\n\e\\"), Some(b"a\n\x1b\\".to_vec()));
    }
}
