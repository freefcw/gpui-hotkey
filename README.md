# gpui-hotkey

Zero-fork cross-platform global hotkeys for official [GPUI](https://github.com/zed-industries/gpui) 0.3.

Extracted from [`fc-gpui`](https://github.com/freefcw/fc-gpui) so GPUI applications can register system-wide keyboard shortcuts without maintaining a forked GPUI crate.

## Platform Support

| Platform | Implementation | Notes |
| --- | --- | --- |
| macOS | Carbon `InstallEventHandler` + `RegisterEventHotKey` | Runs directly on the macOS app event target with a dedicated signature (`GHKY`); no GPUI `AppDelegate` patching |
| Windows | Dedicated `HWND_MESSAGE` thread + `RegisterHotKey` / `WM_HOTKEY` | Thread-safe registration/unregistration synchronized via Win32 message loop |
| Linux (X11) | Dedicated pure-Rust `x11rb::rust_connection::RustConnection` | Grabs all CapsLock/NumLock modifier variants with rollback on `BadAccess` (`HotkeyError::AlreadyInUse`) |
| Linux (Wayland) | Typed `Err(HotkeyError::UnsupportedOnWayland)` | Native Wayland compositors disallow silent X11 root grabs; callers can surface a clear fallback |

## Usage

```toml
[dependencies]
gpui = "0.3"
gpui-hotkey = { git = "https://github.com/freefcw/gpui-hotkey" }
```

```rust,no_run
use gpui::{App, Global};
use gpui_hotkey::{GlobalHotkeyManager, HotkeyId};

struct AppHotkeys(GlobalHotkeyManager);
impl Global for AppHotkeys {}

fn init_hotkeys(cx: &mut App) -> Result<(), gpui_hotkey::HotkeyError> {
    let mut manager = GlobalHotkeyManager::with_gpui(cx, |event, _cx| {
        if event.id == HotkeyId(1) {
            println!("Quick switcher triggered!");
        }
    })?;
    manager.register_str(HotkeyId(1), "secondary-shift-k")?;
    cx.set_global(AppHotkeys(manager));
    Ok(())
}
```

Disable default features (`default-features = false`) to use `GlobalHotkeyManager::new()` with `async_channel::Receiver<HotkeyEvent>` in any async runtime without pulling in `gpui`.

## License

Apache-2.0. See [LICENSE-APACHE](LICENSE-APACHE).
