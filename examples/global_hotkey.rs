use gpui::{
    App, AppContext, Bounds, Context, Global, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, rgb, size,
};
use gpui_hotkey::{GlobalHotkeyManager, HotkeyId};

struct HotkeyGlobal(#[allow(dead_code)] GlobalHotkeyManager);
impl Global for HotkeyGlobal {}

struct HotkeyDemo {
    status: String,
}

impl Render for HotkeyDemo {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x18181b))
            .text_color(rgb(0xf4f4f5))
            .child(self.status.clone())
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let status = match GlobalHotkeyManager::with_gpui(cx, |event, _cx| {
            println!("Triggered global hotkey: {:?}", event.id);
        }) {
            Ok(mut manager) => match manager.register_str(HotkeyId(1), "secondary-shift-k") {
                Ok(()) => {
                    cx.set_global(HotkeyGlobal(manager));
                    "Registered global hotkey: secondary-shift-k".to_string()
                }
                Err(err) => format!("Failed to register hotkey: {err}"),
            },
            Err(err) => format!("Global hotkey unavailable: {err}"),
        };

        let bounds = Bounds::centered(None, size(px(460.0), px(160.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_window, cx| cx.new(|_| HotkeyDemo { status }),
        )
        .detach();
    });
}
