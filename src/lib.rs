//! Zero-fork cross-platform global hotkeys for official [GPUI](https://github.com/zed-industries/gpui) 0.3.
//!
//! Each platform backend runs independently of GPUI's internal platform state and
//! bridges triggered shortcuts back onto GPUI's foreground executor via `async-channel`:
//!
//! - **macOS**: Carbon `InstallEventHandler` + `RegisterEventHotKey`
//! - **Windows**: Dedicated `HWND_MESSAGE` worker thread with `RegisterHotKey` / `WM_HOTKEY`
//! - **Linux X11**: Dedicated pure-Rust `x11rb::rust_connection::RustConnection` key grabber
//!   with CapsLock / NumLock modifier-variant handling and rollback on conflicts
//! - **Linux Wayland**: Returns typed [`HotkeyError::UnsupportedOnWayland`]
//!
//! # GPUI Quick Start
//!
//! ```rust,no_run
//! use gpui::App;
//! use gpui_hotkey::{GlobalHotkeyManager, HotkeyId};
//!
//! fn setup_hotkeys(cx: &mut App) -> Result<GlobalHotkeyManager, gpui_hotkey::HotkeyError> {
//!     let mut manager = GlobalHotkeyManager::with_gpui(cx, |event, _cx| {
//!         println!("Global hotkey pressed: {:?}", event.id);
//!     })?;
//!     manager.register_str(HotkeyId(1), "secondary-shift-k")?;
//!     Ok(manager)
//! }
//! ```

mod types;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "windows"
)))]
mod unsupported;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "windows"
)))]
use unsupported as platform;
#[cfg(target_os = "windows")]
use windows as platform;

pub use types::{Hotkey, HotkeyError, HotkeyEvent, HotkeyId, HotkeyModifiers};

use std::collections::HashSet;

/// Manages system-wide global hotkeys and unregisters them cleanly on [`Drop`].
///
/// Keep this value alive (for example inside a GPUI `Global` or root view) for as
/// long as hotkeys should remain active.
pub struct GlobalHotkeyManager {
    backend: platform::Backend,
    registered: HashSet<HotkeyId>,
}

impl GlobalHotkeyManager {
    /// Create a new global hotkey manager and its event receiver channel.
    ///
    /// Returns [`HotkeyError::UnsupportedOnWayland`] on native Linux Wayland sessions.
    pub fn new() -> Result<(Self, async_channel::Receiver<HotkeyEvent>), HotkeyError> {
        let (tx, rx) = async_channel::unbounded();
        let backend = platform::Backend::new(tx)?;
        Ok((
            Self {
                backend,
                registered: HashSet::new(),
            },
            rx,
        ))
    }

    /// Create a global hotkey manager wired directly into GPUI's foreground executor.
    ///
    /// Triggered hotkeys invoke `on_hotkey` on GPUI's main `App` thread until the
    /// returned manager is dropped.
    #[cfg(feature = "gpui")]
    pub fn with_gpui(
        cx: &mut gpui::App,
        mut on_hotkey: impl FnMut(HotkeyEvent, &mut gpui::App) + 'static,
    ) -> Result<Self, HotkeyError> {
        let (manager, rx) = Self::new()?;
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            while let Ok(event) = rx.recv().await {
                cx.update(|cx| on_hotkey(event, cx));
            }
        })
        .detach();
        Ok(manager)
    }

    /// Register a global hotkey under `id`.
    ///
    /// Accepts [`Hotkey`] as well as `&gpui::Keystroke` / `gpui::Keystroke` when the
    /// default `gpui` feature is enabled.
    pub fn register(&mut self, id: HotkeyId, hotkey: impl Into<Hotkey>) -> Result<(), HotkeyError> {
        if self.registered.contains(&id) {
            return Err(HotkeyError::AlreadyRegistered(id));
        }
        let hotkey = hotkey.into();
        self.backend.register(id, &hotkey)?;
        self.registered.insert(id);
        Ok(())
    }

    /// Parse a shortcut string (e.g. `"secondary-shift-k"`) and register it under `id`.
    pub fn register_str(&mut self, id: HotkeyId, shortcut: &str) -> Result<(), HotkeyError> {
        let hotkey = Hotkey::parse(shortcut)?;
        self.register(id, hotkey)
    }

    /// Unregister a previously registered hotkey.
    pub fn unregister(&mut self, id: HotkeyId) -> Result<(), HotkeyError> {
        if self.registered.remove(&id) {
            self.backend.unregister(id)?;
        }
        Ok(())
    }

    /// Unregister all hotkeys currently managed by this instance.
    pub fn unregister_all(&mut self) {
        let ids: Vec<HotkeyId> = self.registered.drain().collect();
        for id in ids {
            let _ = self.backend.unregister(id);
        }
    }

    /// Returns `true` if `id` is currently registered.
    pub fn is_registered(&self, id: HotkeyId) -> bool {
        self.registered.contains(&id)
    }
}

impl Drop for GlobalHotkeyManager {
    fn drop(&mut self) {
        self.unregister_all();
    }
}
