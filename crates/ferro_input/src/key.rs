//! Keyboard keys by physical position, named like the variants of winit 0.30's `KeyCode`.
//!
//! The names are a table of their own (not winit's enum), so headless builds parse and
//! validate `bindings.ron` without winit. The `window` feature translates winit key codes with
//! the same list, and a test checks that both agree name by name.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

use crate::suggest;

/// Calls `$callback! { Backquote, Backslash, ... }` with every key name, in winit's declaration
/// order: the single list from which [`Key`] and the winit translation are generated.
macro_rules! with_key_names {
    ($callback:ident) => {
        $callback! {
            Backquote, Backslash, BracketLeft, BracketRight, Comma, Digit0, Digit1, Digit2,
            Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Equal,
            IntlBackslash, IntlRo, IntlYen, KeyA, KeyB, KeyC, KeyD, KeyE,
            KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
            KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU,
            KeyV, KeyW, KeyX, KeyY, KeyZ, Minus, Period, Quote,
            Semicolon, Slash, AltLeft, AltRight, Backspace, CapsLock, ContextMenu, ControlLeft,
            ControlRight, Enter, SuperLeft, SuperRight, ShiftLeft, ShiftRight, Space, Tab,
            Convert, KanaMode, Lang1, Lang2, Lang3, Lang4, Lang5, NonConvert,
            Delete, End, Help, Home, Insert, PageDown, PageUp, ArrowDown,
            ArrowLeft, ArrowRight, ArrowUp, NumLock, Numpad0, Numpad1, Numpad2, Numpad3,
            Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, NumpadAdd, NumpadBackspace,
            NumpadClear, NumpadClearEntry, NumpadComma, NumpadDecimal, NumpadDivide, NumpadEnter,
            NumpadEqual, NumpadHash, NumpadMemoryAdd, NumpadMemoryClear, NumpadMemoryRecall,
            NumpadMemoryStore, NumpadMemorySubtract, NumpadMultiply, NumpadParenLeft,
            NumpadParenRight, NumpadStar, NumpadSubtract, Escape, Fn, FnLock, PrintScreen,
            ScrollLock, Pause, BrowserBack, BrowserFavorites, BrowserForward, BrowserHome,
            BrowserRefresh, BrowserSearch, BrowserStop, Eject, LaunchApp1, LaunchApp2,
            LaunchMail, MediaPlayPause, MediaSelect, MediaStop, MediaTrackNext,
            MediaTrackPrevious, Power, Sleep, AudioVolumeDown, AudioVolumeMute, AudioVolumeUp,
            WakeUp, Meta, Hyper, Turbo, Abort, Resume, Suspend,
            Again, Copy, Cut, Find, Open, Paste, Props, Select,
            Undo, Hiragana, Katakana, F1, F2, F3, F4, F5,
            F6, F7, F8, F9, F10, F11, F12, F13,
            F14, F15, F16, F17, F18, F19, F20, F21,
            F22, F23, F24, F25, F26, F27, F28, F29,
            F30, F31, F32, F33, F34, F35,
        }
    };
}
#[cfg_attr(not(feature = "window"), allow(unused_imports))]
pub(crate) use with_key_names;

macro_rules! define_key_enum {
    ($($name:ident),+ $(,)?) => {
        /// A keyboard key by physical position, independent of the layout: `KeyW` is the key
        /// right of `KeyQ` on a QWERTY keyboard, the `Z` key on AZERTY. Names are those of
        /// winit 0.30's `KeyCode` variants; serialized as the name string (`"KeyW"`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Key {
            $(
                #[doc = concat!("The `", stringify!($name), "` key.")]
                $name,
            )+
        }

        impl Key {
            /// Every key, in winit's declaration order.
            pub const ALL: &'static [Key] = &[$(Key::$name),+];

            /// The key's name as written in `bindings.ron` (`"KeyW"`, `"Space"`).
            pub const fn name(self) -> &'static str {
                match self {
                    $(Key::$name => stringify!($name),)+
                }
            }
        }
    };
}

with_key_names!(define_key_enum);

impl Key {
    /// The key called `name` (exact, case-sensitive), if there is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|key| key.name() == name)
    }

    /// The key a mistyped name most likely meant: `"W"` → `KeyW`, `"1"` → `Digit1`,
    /// `"LShift"` → `ShiftLeft`, `"esc"` → `Escape`, `"Spcae"` → `Space`.
    pub fn suggest(name: &str) -> Option<Self> {
        let lower = name.trim().to_ascii_lowercase();
        if let [c] = lower.as_bytes() {
            let guess = if c.is_ascii_lowercase() {
                format!("Key{}", c.to_ascii_uppercase() as char)
            } else if c.is_ascii_digit() {
                format!("Digit{}", *c as char)
            } else {
                String::new()
            };
            if let Some(key) = Self::from_name(&guess) {
                return Some(key);
            }
        }
        let normalized = normalize(&lower);
        if let Some(key) = Self::ALL
            .iter()
            .copied()
            .find(|key| key.name().eq_ignore_ascii_case(&normalized))
        {
            return Some(key);
        }
        let closest = suggest::closest(name, Self::ALL.iter().map(|key| key.name()))?;
        Self::from_name(closest)
    }
}

/// Rewrites common spellings into winit's (`lctrl` → `controlleft`, `esc` → `escape`).
fn normalize(lower: &str) -> String {
    const ALIASES: &[(&str, &str)] = &[
        ("ctrl", "control"),
        ("win", "super"),
        ("windows", "super"),
        ("cmd", "super"),
        ("command", "super"),
        ("esc", "escape"),
        ("return", "enter"),
        ("del", "delete"),
        ("ins", "insert"),
        ("pgup", "pageup"),
        ("pgdn", "pagedown"),
        ("pgdown", "pagedown"),
        ("up", "arrowup"),
        ("down", "arrowdown"),
        ("left", "arrowleft"),
        ("right", "arrowright"),
        ("spacebar", "space"),
        ("caps", "capslock"),
        ("grave", "backquote"),
        ("tilde", "backquote"),
        ("backtick", "backquote"),
    ];
    const MODIFIERS: &[&str] = &["shift", "control", "alt", "super"];
    let alias = |word: &str| -> String {
        ALIASES
            .iter()
            .find(|(from, _)| *from == word)
            .map_or_else(|| word.to_owned(), |(_, to)| (*to).to_owned())
    };
    // `leftshift`, `lshift`, `shift_l` → `shiftleft`; bare `shift` → `shiftleft`.
    let word = lower.replace(['_', '-', ' '], "");
    for (prefixes, side) in [(["left", "l"], "left"), (["right", "r"], "right")] {
        for prefix in prefixes {
            if let Some(rest) = word.strip_prefix(prefix) {
                let base = alias(rest);
                if MODIFIERS.contains(&base.as_str()) {
                    return format!("{base}{side}");
                }
            }
        }
        if let Some(rest) = word.strip_suffix(&side[..1]) {
            let base = alias(rest);
            if MODIFIERS.contains(&base.as_str()) {
                return format!("{base}{side}");
            }
        }
    }
    let base = alias(&word);
    if MODIFIERS.contains(&base.as_str()) {
        return format!("{base}left");
    }
    base
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A key name that is not in the table.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown key `{name}`{}", suggestion.map(|k| format!(" (did you mean `{k}`?)")).unwrap_or_default())]
pub struct UnknownKey {
    /// The name that was not found.
    pub name: String,
    /// The closest known key, if any.
    pub suggestion: Option<Key>,
}

impl FromStr for Key {
    type Err = UnknownKey;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::from_name(name).ok_or_else(|| UnknownKey {
            name: name.to_owned(),
            suggestion: Self::suggest(name),
        })
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = Cow::<'de, str>::deserialize(deserializer)?;
        name.parse().map_err(de::Error::custom)
    }
}

impl JsonSchema for Key {
    fn schema_name() -> Cow<'static, str> {
        "Key".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = Self::ALL.iter().map(|key| key.name()).collect();
        json_schema!({
            "type": "string",
            "description": "Physical key, named like winit 0.30 KeyCode variants (KeyW, Space, ShiftLeft, Digit1, F1, ...).",
            "enum": names
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::Key;

    #[test]
    fn table_has_every_winit_key_once() {
        assert_eq!(
            Key::ALL.len(),
            194,
            "winit 0.30.13 has 194 KeyCode variants"
        );
        let names: BTreeSet<&str> = Key::ALL.iter().map(|k| k.name()).collect();
        assert_eq!(names.len(), Key::ALL.len(), "names are unique");
        for key in Key::ALL {
            assert_eq!(Key::from_name(key.name()), Some(*key));
            assert_eq!(format!("{key:?}"), key.name());
        }
        assert_eq!(Key::from_name("keyw"), None, "lookup is exact");
    }

    #[test]
    fn suggests_the_intended_key() {
        for (typed, meant) in [
            ("W", Key::KeyW),
            ("w", Key::KeyW),
            ("1", Key::Digit1),
            ("space", Key::Space),
            ("Spcae", Key::Space),
            ("LShift", Key::ShiftLeft),
            ("LeftShift", Key::ShiftLeft),
            ("shift", Key::ShiftLeft),
            ("RCtrl", Key::ControlRight),
            ("Ctrl", Key::ControlLeft),
            ("alt_r", Key::AltRight),
            ("Esc", Key::Escape),
            ("Return", Key::Enter),
            ("Up", Key::ArrowUp),
            ("KeyQQ", Key::KeyQ),
        ] {
            assert_eq!(Key::suggest(typed), Some(meant), "suggestion for `{typed}`");
        }
        assert_eq!(Key::suggest("Mouse4"), None);
    }

    #[test]
    fn serializes_as_its_name() {
        assert_eq!(
            serde_json::to_string(&Key::ShiftLeft).expect("json"),
            "\"ShiftLeft\""
        );
        assert_eq!(
            serde_json::from_str::<Key>("\"KeyW\"").expect("json"),
            Key::KeyW
        );
        let err = serde_json::from_str::<Key>("\"W\"").expect_err("unknown");
        assert!(
            err.to_string().contains("did you mean `KeyW`"),
            "error suggests the key: {err}"
        );
        let err = "Spce".parse::<Key>().expect_err("unknown");
        assert_eq!(
            err.to_string(),
            "unknown key `Spce` (did you mean `Space`?)"
        );
    }
}
