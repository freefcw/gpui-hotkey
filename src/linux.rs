use crate::{Hotkey, HotkeyError, HotkeyEvent, HotkeyId};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use x11rb::connection::Connection as _;
use x11rb::errors::ReplyError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    self, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, GrabMode, ModMask,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;

const LOCK_MODMASK: u16 = 0x0002;
const NUM_LOCK_MODMASK: u16 = 0x0010;
const RELEVANT_MODMASK: u16 = 0x0001 | 0x0004 | 0x0008 | 0x0040; // Shift | Control | Mod1 | Mod4

fn modmask_with_lock_variants(modmask: u16) -> [u16; 4] {
    [
        modmask,
        modmask | LOCK_MODMASK,
        modmask | NUM_LOCK_MODMASK,
        modmask | LOCK_MODMASK | NUM_LOCK_MODMASK,
    ]
}

fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE")
            .ok()
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("wayland"))
}

fn hotkey_to_x11_modmask(hotkey: &Hotkey) -> u16 {
    let mut mask = 0u16;
    if hotkey.modifiers.control {
        mask |= u16::from(ModMask::CONTROL);
    }
    if hotkey.modifiers.alt {
        mask |= u16::from(ModMask::M1);
    }
    if hotkey.modifiers.shift {
        mask |= u16::from(ModMask::SHIFT);
    }
    if hotkey.modifiers.platform {
        mask |= u16::from(ModMask::M4);
    }
    mask
}

fn key_name_to_keysym(key: &str) -> Option<u32> {
    match key.to_ascii_lowercase().as_str() {
        "a" => Some(0x61),
        "b" => Some(0x62),
        "c" => Some(0x63),
        "d" => Some(0x64),
        "e" => Some(0x65),
        "f" => Some(0x66),
        "g" => Some(0x67),
        "h" => Some(0x68),
        "i" => Some(0x69),
        "j" => Some(0x6a),
        "k" => Some(0x6b),
        "l" => Some(0x6c),
        "m" => Some(0x6d),
        "n" => Some(0x6e),
        "o" => Some(0x6f),
        "p" => Some(0x70),
        "q" => Some(0x71),
        "r" => Some(0x72),
        "s" => Some(0x73),
        "t" => Some(0x74),
        "u" => Some(0x75),
        "v" => Some(0x76),
        "w" => Some(0x77),
        "x" => Some(0x78),
        "y" => Some(0x79),
        "z" => Some(0x7a),
        "0" => Some(0x30),
        "1" => Some(0x31),
        "2" => Some(0x32),
        "3" => Some(0x33),
        "4" => Some(0x34),
        "5" => Some(0x35),
        "6" => Some(0x36),
        "7" => Some(0x37),
        "8" => Some(0x38),
        "9" => Some(0x39),
        "space" | " " => Some(0x20),
        "enter" | "return" => Some(0xff0d),
        "tab" => Some(0xff09),
        "escape" | "esc" => Some(0xff1b),
        "backspace" => Some(0xff08),
        "delete" => Some(0xffff),
        "insert" => Some(0xff63),
        "home" => Some(0xff50),
        "end" => Some(0xff57),
        "pageup" => Some(0xff55),
        "pagedown" => Some(0xff56),
        "left" => Some(0xff51),
        "up" => Some(0xff52),
        "right" => Some(0xff53),
        "down" => Some(0xff54),
        "f1" => Some(0xffbe),
        "f2" => Some(0xffbf),
        "f3" => Some(0xffc0),
        "f4" => Some(0xffc1),
        "f5" => Some(0xffc2),
        "f6" => Some(0xffc3),
        "f7" => Some(0xffc4),
        "f8" => Some(0xffc5),
        "f9" => Some(0xffc6),
        "f10" => Some(0xffc7),
        "f11" => Some(0xffc8),
        "f12" => Some(0xffc9),
        "-" => Some(0x2d),
        "=" => Some(0x3d),
        "[" => Some(0x5b),
        "]" => Some(0x5d),
        "\\" => Some(0x5c),
        ";" => Some(0x3b),
        "'" => Some(0x27),
        "`" => Some(0x60),
        "," => Some(0x2c),
        "." => Some(0x2e),
        "/" => Some(0x2f),
        _ => None,
    }
}

fn hotkey_to_x11_keycode(hotkey: &Hotkey, conn: &RustConnection) -> Option<u8> {
    let setup = conn.setup();
    let min_keycode = setup.min_keycode;
    let max_keycode = setup.max_keycode;
    let keysym = key_name_to_keysym(&hotkey.key)?;

    let reply = conn
        .get_keyboard_mapping(min_keycode, max_keycode - min_keycode + 1)
        .ok()?
        .reply()
        .ok()?;
    let keysyms_per_keycode = reply.keysyms_per_keycode as usize;
    if keysyms_per_keycode == 0 {
        return None;
    }

    for i in 0..((max_keycode - min_keycode + 1) as usize) {
        let base = i * keysyms_per_keycode;
        for j in 0..keysyms_per_keycode {
            if reply.keysyms[base + j] == keysym {
                return Some(min_keycode + i as u8);
            }
        }
    }
    None
}

pub(crate) struct Backend {
    conn: Arc<RustConnection>,
    root_window: xproto::Window,
    wakeup_window: xproto::Window,
    wakeup_atom: xproto::Atom,
    by_id: HashMap<HotkeyId, (u8, u16)>,
    by_chord: Arc<Mutex<HashMap<(u8, u16), HotkeyId>>>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Backend {
    pub(crate) fn new(tx: async_channel::Sender<HotkeyEvent>) -> Result<Self, HotkeyError> {
        if is_wayland_session() {
            return Err(HotkeyError::UnsupportedOnWayland);
        }

        let (conn, screen_num) = RustConnection::connect(None)
            .map_err(|err| HotkeyError::Platform(format!("failed to connect to X11: {err}")))?;
        let conn = Arc::new(conn);
        let root_window = conn.setup().roots[screen_num].root;

        let wakeup_window = conn
            .generate_id()
            .map_err(|err| HotkeyError::Platform(err.to_string()))?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            wakeup_window,
            root_window,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .map_err(|err| HotkeyError::Platform(err.to_string()))?;

        let wakeup_atom = conn
            .intern_atom(false, b"_GPUI_HOTKEY_WAKEUP")
            .map_err(|err| HotkeyError::Platform(err.to_string()))?
            .reply()
            .map_err(|err| HotkeyError::Platform(err.to_string()))?
            .atom;
        conn.flush()
            .map_err(|err| HotkeyError::Platform(err.to_string()))?;

        let by_chord: Arc<Mutex<HashMap<(u8, u16), HotkeyId>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let worker_conn = Arc::clone(&conn);
        let worker_chords = Arc::clone(&by_chord);
        let worker_shutdown = Arc::clone(&shutdown);
        let worker = std::thread::Builder::new()
            .name("gpui-hotkey-x11".into())
            .spawn(move || {
                while !worker_shutdown.load(Ordering::Relaxed) {
                    match worker_conn.wait_for_event() {
                        Ok(Event::KeyPress(ev)) => {
                            let state = u16::from(ev.state) & RELEVANT_MODMASK;
                            let matched = worker_chords
                                .lock()
                                .ok()
                                .and_then(|map| map.get(&(ev.detail, state)).copied());
                            if let Some(id) = matched {
                                let _ = tx.try_send(HotkeyEvent { id });
                            }
                        }
                        Ok(Event::ClientMessage(ev)) if ev.type_ == wakeup_atom => {
                            if worker_shutdown.load(Ordering::Relaxed) {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            })
            .map_err(|err| HotkeyError::Platform(format!("failed to spawn X11 thread: {err}")))?;

        Ok(Self {
            conn,
            root_window,
            wakeup_window,
            wakeup_atom,
            by_id: HashMap::new(),
            by_chord,
            shutdown,
            worker: Some(worker),
        })
    }

    pub(crate) fn register(&mut self, id: HotkeyId, hotkey: &Hotkey) -> Result<(), HotkeyError> {
        let keycode = hotkey_to_x11_keycode(hotkey, &self.conn)
            .ok_or_else(|| HotkeyError::UnsupportedKey(hotkey.key.clone()))?;
        let modmask = hotkey_to_x11_modmask(hotkey);

        let mut registered_modmasks: Vec<u16> = Vec::with_capacity(4);
        for variant in modmask_with_lock_variants(modmask) {
            let cookie = self
                .conn
                .grab_key(
                    false,
                    self.root_window,
                    variant.into(),
                    keycode,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .map_err(|err| HotkeyError::Platform(err.to_string()))?;
            if let Err(err) = cookie.check() {
                for prev in registered_modmasks {
                    let _ = self.conn.ungrab_key(keycode, self.root_window, prev.into());
                }
                let _ = self.conn.flush();
                return match err {
                    ReplyError::X11Error(xerr)
                        if xerr.error_kind == x11rb::protocol::ErrorKind::Access =>
                    {
                        Err(HotkeyError::AlreadyInUse)
                    }
                    other => Err(HotkeyError::Platform(other.to_string())),
                };
            }
            registered_modmasks.push(variant);
        }

        let _ = self.conn.flush();
        self.by_id.insert(id, (keycode, modmask));
        if let Ok(mut map) = self.by_chord.lock() {
            map.insert((keycode, modmask & RELEVANT_MODMASK), id);
        }
        Ok(())
    }

    pub(crate) fn unregister(&mut self, id: HotkeyId) -> Result<(), HotkeyError> {
        if let Some((keycode, modmask)) = self.by_id.remove(&id) {
            for variant in modmask_with_lock_variants(modmask) {
                let _ = self
                    .conn
                    .ungrab_key(keycode, self.root_window, variant.into());
            }
            let _ = self.conn.flush();
            if let Ok(mut map) = self.by_chord.lock() {
                map.remove(&(keycode, modmask & RELEVANT_MODMASK));
            }
        }
        Ok(())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let ids: Vec<HotkeyId> = self.by_id.keys().copied().collect();
        for id in ids {
            let _ = self.unregister(id);
        }
        self.shutdown.store(true, Ordering::Relaxed);
        let event = ClientMessageEvent::new(32, self.wakeup_window, self.wakeup_atom, [0u32; 5]);
        let _ = self
            .conn
            .send_event(false, self.wakeup_window, EventMask::NO_EVENT, event);
        let _ = self.conn.destroy_window(self.wakeup_window);
        let _ = self.conn.flush();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HotkeyModifiers;

    #[test]
    fn maps_keysyms_and_lock_variants() {
        assert_eq!(key_name_to_keysym("a"), Some(0x61));
        assert_eq!(key_name_to_keysym("space"), Some(0x20));
        assert_eq!(key_name_to_keysym("f12"), Some(0xffc9));
        assert_eq!(key_name_to_keysym("nonexistent"), None);

        let hk = Hotkey::new(
            HotkeyModifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            "k",
        );
        let mask = hotkey_to_x11_modmask(&hk);
        let variants = modmask_with_lock_variants(mask);
        assert_eq!(variants[0], mask);
        assert_eq!(variants[1], mask | LOCK_MODMASK);
        assert_eq!(variants[2], mask | NUM_LOCK_MODMASK);
        assert_eq!(variants[3], mask | LOCK_MODMASK | NUM_LOCK_MODMASK);
    }
}
