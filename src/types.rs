use thiserror::Error;

/// Identifier assigned by the caller when registering a global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HotkeyId(pub u32);

impl From<u32> for HotkeyId {
    fn from(id: u32) -> Self {
        Self(id)
    }
}

/// Event emitted when a registered global hotkey is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyEvent {
    /// The caller-supplied identifier of the triggered hotkey.
    pub id: HotkeyId,
}

/// Modifier keys for a global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HotkeyModifiers {
    /// Control key (`ctrl`).
    pub control: bool,
    /// Alt / Option key (`alt` / `opt`).
    pub alt: bool,
    /// Shift key (`shift`).
    pub shift: bool,
    /// Command (macOS), Windows (Windows), or Super (Linux) key (`cmd` / `super` / `win`).
    pub platform: bool,
    /// Function key (`fn`, macOS only).
    pub function: bool,
}

/// A cross-platform global hotkey chord (modifiers + key name).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hotkey {
    /// Active modifier keys.
    pub modifiers: HotkeyModifiers,
    /// Lowercase normalized key name (e.g. `"k"`, `"space"`, `"f1"`, `"enter"`).
    pub key: String,
}

impl Hotkey {
    /// Construct a hotkey from explicit modifiers and a key name.
    pub fn new(modifiers: HotkeyModifiers, key: impl Into<String>) -> Self {
        Self {
            modifiers,
            key: normalize_key_name(&key.into()),
        }
    }

    /// Parse a human-readable shortcut string such as `"cmd-shift-k"`, `"ctrl-alt-space"`,
    /// or `"secondary-shift-p"`.
    ///
    /// `"secondary"` maps to `platform` (Command) on macOS and `control` on Linux/Windows.
    pub fn parse(spec: &str) -> Result<Self, HotkeyError> {
        let mut modifiers = HotkeyModifiers::default();
        let mut key: Option<String> = None;

        for part in spec.split(['-', '+']) {
            let token = part.trim().to_ascii_lowercase();
            if token.is_empty() {
                continue;
            }
            match token.as_str() {
                "ctrl" | "control" => modifiers.control = true,
                "alt" | "opt" | "option" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                "cmd" | "command" | "super" | "meta" | "win" | "platform" => {
                    modifiers.platform = true;
                }
                "fn" | "function" => modifiers.function = true,
                "secondary" => {
                    if cfg!(target_os = "macos") {
                        modifiers.platform = true;
                    } else {
                        modifiers.control = true;
                    }
                }
                other => {
                    if key.is_some() {
                        return Err(HotkeyError::InvalidShortcut(spec.to_string()));
                    }
                    key = Some(normalize_key_name(other));
                }
            }
        }

        let Some(key) = key else {
            return Err(HotkeyError::InvalidShortcut(spec.to_string()));
        };

        Ok(Self { modifiers, key })
    }
}

fn normalize_key_name(key: &str) -> String {
    match key.trim().to_ascii_lowercase().as_str() {
        " " => "space".to_string(),
        "return" => "enter".to_string(),
        "esc" => "escape".to_string(),
        other => other.to_string(),
    }
}

#[cfg(feature = "gpui")]
impl From<&gpui::Keystroke> for Hotkey {
    fn from(ks: &gpui::Keystroke) -> Self {
        Self {
            modifiers: HotkeyModifiers {
                control: ks.modifiers.control,
                alt: ks.modifiers.alt,
                shift: ks.modifiers.shift,
                platform: ks.modifiers.platform,
                function: ks.modifiers.function,
            },
            key: normalize_key_name(&ks.key),
        }
    }
}

#[cfg(feature = "gpui")]
impl From<gpui::Keystroke> for Hotkey {
    fn from(ks: gpui::Keystroke) -> Self {
        Self::from(&ks)
    }
}

/// Errors returned by global hotkey operations.
#[derive(Debug, Error)]
pub enum HotkeyError {
    /// Global hotkey grabs are not supported natively on Wayland sessions.
    #[error("global hotkeys are not supported on Wayland sessions")]
    UnsupportedOnWayland,

    /// The current target OS is not supported.
    #[error("global hotkeys are not supported on this platform ({0})")]
    UnsupportedPlatform(&'static str),

    /// The shortcut string could not be parsed.
    #[error("invalid hotkey specification: {0}")]
    InvalidShortcut(String),

    /// The key name cannot be mapped on this platform.
    #[error("unsupported global hotkey key: {0}")]
    UnsupportedKey(String),

    /// A hotkey with this [`HotkeyId`] is already registered by this manager.
    #[error("hotkey id {0:?} is already registered")]
    AlreadyRegistered(HotkeyId),

    /// Another application or system shortcut already holds this hotkey combination.
    #[error("global hotkey is already in use by another application")]
    AlreadyInUse,

    /// An OS-level error occurred.
    #[error("platform error: {0}")]
    Platform(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cross_platform_shortcut_strings() {
        let hk = Hotkey::parse("ctrl-shift-space").unwrap();
        assert!(hk.modifiers.control);
        assert!(hk.modifiers.shift);
        assert!(!hk.modifiers.alt);
        assert!(!hk.modifiers.platform);
        assert_eq!(hk.key, "space");

        let hk2 = Hotkey::parse("Cmd+Opt+Return").unwrap();
        assert!(hk2.modifiers.platform);
        assert!(hk2.modifiers.alt);
        assert_eq!(hk2.key, "enter");

        assert!(matches!(
            Hotkey::parse("ctrl-shift"),
            Err(HotkeyError::InvalidShortcut(_))
        ));
        assert!(matches!(
            Hotkey::parse("ctrl-a-b"),
            Err(HotkeyError::InvalidShortcut(_))
        ));
    }

    #[cfg(feature = "gpui")]
    #[test]
    fn converts_gpui_keystroke() {
        let ks = gpui::Keystroke::parse("ctrl-alt-k").unwrap();
        let hk = Hotkey::from(&ks);
        assert!(hk.modifiers.control);
        assert!(hk.modifiers.alt);
        assert_eq!(hk.key, "k");
    }
}
