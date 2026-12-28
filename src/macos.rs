use crate::{Hotkey, HotkeyError, HotkeyEvent, HotkeyId, HotkeyModifiers};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;

type OSStatus = i32;
type EventTargetRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHandlerCallRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventRef = *mut c_void;
type EventHandlerUPP = unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

const NO_ERR: OSStatus = 0;
const EVENT_NOT_HANDLED_ERR: OSStatus = -9874;
const EVENT_HOTKEY_EXISTS_ERR: OSStatus = -9878;
const K_EVENT_HOTKEY_PRESSED: u32 = 5;
const K_EVENT_HOTKEY_EXCLUSIVE: u32 = 1;
const K_EVENT_CLASS_KEYBOARD: u32 = four_char_code(*b"keyb");
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = four_char_code(*b"----");
const TYPE_EVENT_HOTKEY_ID: u32 = four_char_code(*b"hkid");
const HOTKEY_SIGNATURE: u32 = four_char_code(*b"GHKY");

const CMD_KEY: u32 = 1 << 8;
const SHIFT_KEY: u32 = 1 << 9;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;
const FN_KEY: u32 = 1 << 17;

const fn four_char_code(bytes: [u8; 4]) -> u32 {
    ((bytes[0] as u32) << 24)
        | ((bytes[1] as u32) << 16)
        | ((bytes[2] as u32) << 8)
        | (bytes[3] as u32)
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandlerUPP,
        num_types: u32,
        event_list: *const EventTypeSpec,
        user_data: *mut c_void,
        handler_ref: *mut EventHandlerRef,
    ) -> OSStatus;
    fn RemoveEventHandler(handler_ref: EventHandlerRef) -> OSStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        hot_key_code: u32,
        hot_key_modifiers: u32,
        hot_key_id: EventHotKeyID,
        target: EventTargetRef,
        options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> OSStatus;
    fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OSStatus;
}

unsafe extern "C" fn hotkey_event_handler(
    _: EventHandlerCallRef,
    event: EventRef,
    user_data: *mut c_void,
) -> OSStatus {
    if user_data.is_null() {
        return EVENT_NOT_HANDLED_ERR;
    }

    let mut hotkey_id = EventHotKeyID {
        signature: 0,
        id: 0,
    };
    let status = unsafe {
        GetEventParameter(
            event,
            K_EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOTKEY_ID,
            ptr::null_mut(),
            std::mem::size_of::<EventHotKeyID>(),
            ptr::null_mut(),
            &mut hotkey_id as *mut EventHotKeyID as *mut c_void,
        )
    };
    if status != NO_ERR {
        return status;
    }
    if hotkey_id.signature != HOTKEY_SIGNATURE {
        return EVENT_NOT_HANDLED_ERR;
    }

    let sender = unsafe { &*(user_data as *const async_channel::Sender<HotkeyEvent>) };
    let _ = sender.try_send(HotkeyEvent {
        id: HotkeyId(hotkey_id.id),
    });
    NO_ERR
}

pub(crate) struct Backend {
    handler_ref: EventHandlerRef,
    sender_ptr: *mut async_channel::Sender<HotkeyEvent>,
    hotkeys: HashMap<HotkeyId, EventHotKeyRef>,
}

impl Backend {
    pub(crate) fn new(tx: async_channel::Sender<HotkeyEvent>) -> Result<Self, HotkeyError> {
        let sender_ptr = Box::into_raw(Box::new(tx));
        let event_types = [EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOTKEY_PRESSED,
        }];
        let mut handler_ref = ptr::null_mut();
        let status = unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                hotkey_event_handler,
                event_types.len() as u32,
                event_types.as_ptr(),
                sender_ptr as *mut c_void,
                &mut handler_ref,
            )
        };
        if status != NO_ERR {
            unsafe {
                drop(Box::from_raw(sender_ptr));
            }
            return Err(HotkeyError::Platform(format!(
                "InstallEventHandler failed with OSStatus {status}"
            )));
        }

        Ok(Self {
            handler_ref,
            sender_ptr,
            hotkeys: HashMap::new(),
        })
    }

    pub(crate) fn register(&mut self, id: HotkeyId, hotkey: &Hotkey) -> Result<(), HotkeyError> {
        let key_code = key_name_to_macos_keycode(&hotkey.key)
            .ok_or_else(|| HotkeyError::UnsupportedKey(hotkey.key.clone()))?;
        let modifiers = carbon_modifiers(hotkey.modifiers, key_code);
        let hotkey_id = EventHotKeyID {
            signature: HOTKEY_SIGNATURE,
            id: id.0,
        };
        let mut hotkey_ref = ptr::null_mut();
        let status = unsafe {
            RegisterEventHotKey(
                key_code,
                modifiers,
                hotkey_id,
                GetApplicationEventTarget(),
                K_EVENT_HOTKEY_EXCLUSIVE,
                &mut hotkey_ref,
            )
        };
        if status == EVENT_HOTKEY_EXISTS_ERR {
            return Err(HotkeyError::AlreadyInUse);
        }
        if status != NO_ERR {
            return Err(HotkeyError::Platform(format!(
                "RegisterEventHotKey failed with OSStatus {status}"
            )));
        }
        self.hotkeys.insert(id, hotkey_ref);
        Ok(())
    }

    pub(crate) fn unregister(&mut self, id: HotkeyId) -> Result<(), HotkeyError> {
        if let Some(hotkey_ref) = self.hotkeys.remove(&id) {
            unsafe {
                let _ = UnregisterEventHotKey(hotkey_ref);
            }
        }
        Ok(())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        for (_, hotkey_ref) in self.hotkeys.drain() {
            unsafe {
                let _ = UnregisterEventHotKey(hotkey_ref);
            }
        }
        if !self.handler_ref.is_null() {
            unsafe {
                let _ = RemoveEventHandler(self.handler_ref);
            }
        }
        if !self.sender_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.sender_ptr));
            }
        }
    }
}

fn suppress_function_modifier_for_key_code(key_code: u32) -> bool {
    matches!(
        key_code,
        0x40 | 0x4f
            | 0x50
            | 0x5a
            | 0x60
            | 0x61
            | 0x62
            | 0x63
            | 0x64
            | 0x65
            | 0x67
            | 0x69
            | 0x6a
            | 0x6b
            | 0x6d
            | 0x6f
            | 0x71
            | 0x72
            | 0x73
            | 0x74
            | 0x75
            | 0x76
            | 0x77
            | 0x78
            | 0x79
            | 0x7a
            | 0x7b
            | 0x7c
            | 0x7d
            | 0x7e
    )
}

fn carbon_modifiers(modifiers: HotkeyModifiers, key_code: u32) -> u32 {
    let mut result = 0;
    if modifiers.platform {
        result |= CMD_KEY;
    }
    if modifiers.control {
        result |= CONTROL_KEY;
    }
    if modifiers.alt {
        result |= OPTION_KEY;
    }
    if modifiers.shift {
        result |= SHIFT_KEY;
    }
    if modifiers.function && !suppress_function_modifier_for_key_code(key_code) {
        result |= FN_KEY;
    }
    result
}

/// Carbon HIToolbox ANSI virtual key codes (`Events.h`).
fn key_name_to_macos_keycode(key: &str) -> Option<u32> {
    match key.to_ascii_lowercase().as_str() {
        "a" => Some(0x00),
        "s" => Some(0x01),
        "d" => Some(0x02),
        "f" => Some(0x03),
        "h" => Some(0x04),
        "g" => Some(0x05),
        "z" => Some(0x06),
        "x" => Some(0x07),
        "c" => Some(0x08),
        "v" => Some(0x09),
        "b" => Some(0x0b),
        "q" => Some(0x0c),
        "w" => Some(0x0d),
        "e" => Some(0x0e),
        "r" => Some(0x0f),
        "y" => Some(0x10),
        "t" => Some(0x11),
        "1" => Some(0x12),
        "2" => Some(0x13),
        "3" => Some(0x14),
        "4" => Some(0x15),
        "6" => Some(0x16),
        "5" => Some(0x17),
        "=" | "+" => Some(0x18),
        "9" => Some(0x19),
        "7" => Some(0x1a),
        "-" | "_" => Some(0x1b),
        "8" => Some(0x1c),
        "0" => Some(0x1d),
        "]" | "}" => Some(0x1e),
        "o" => Some(0x1f),
        "u" => Some(0x20),
        "[" | "{" => Some(0x21),
        "i" => Some(0x22),
        "p" => Some(0x23),
        "enter" | "return" => Some(0x24),
        "l" => Some(0x25),
        "j" => Some(0x26),
        "'" | "\"" => Some(0x27),
        "k" => Some(0x28),
        ";" | ":" => Some(0x29),
        "\\" | "|" => Some(0x2a),
        "," | "<" => Some(0x2b),
        "/" | "?" => Some(0x2c),
        "n" => Some(0x2d),
        "m" => Some(0x2e),
        "." | ">" => Some(0x2f),
        "tab" => Some(0x30),
        "space" | " " => Some(0x31),
        "`" | "~" => Some(0x32),
        "backspace" => Some(0x33),
        "escape" | "esc" => Some(0x35),
        "f17" => Some(0x40),
        "f18" => Some(0x4f),
        "f19" => Some(0x50),
        "f20" => Some(0x5a),
        "f5" => Some(0x60),
        "f6" => Some(0x61),
        "f7" => Some(0x62),
        "f3" => Some(0x63),
        "f8" => Some(0x64),
        "f9" => Some(0x65),
        "f11" => Some(0x67),
        "f13" => Some(0x69),
        "f16" => Some(0x6a),
        "f14" => Some(0x6b),
        "f10" => Some(0x6d),
        "f12" => Some(0x6f),
        "f15" => Some(0x71),
        "insert" => Some(0x72),
        "home" => Some(0x73),
        "pageup" => Some(0x74),
        "delete" => Some(0x75),
        "f4" => Some(0x76),
        "end" => Some(0x77),
        "f2" => Some(0x78),
        "pagedown" => Some(0x79),
        "f1" => Some(0x7a),
        "left" => Some(0x7b),
        "right" => Some(0x7c),
        "down" => Some(0x7d),
        "up" => Some(0x7e),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_special_and_alphanumeric_keycodes() {
        assert_eq!(key_name_to_macos_keycode("a"), Some(0x00));
        assert_eq!(key_name_to_macos_keycode("space"), Some(0x31));
        assert_eq!(key_name_to_macos_keycode("backspace"), Some(0x33));
        assert_eq!(key_name_to_macos_keycode("f1"), Some(0x7a));
        assert_eq!(key_name_to_macos_keycode("left"), Some(0x7b));
        assert_eq!(key_name_to_macos_keycode("unknown_key"), None);
    }

    #[test]
    fn suppresses_fn_modifier_for_function_keys_only() {
        let mods = HotkeyModifiers {
            function: true,
            ..Default::default()
        };
        assert_eq!(carbon_modifiers(mods, 0x7a) & FN_KEY, 0);
        assert_eq!(carbon_modifiers(mods, 0x7b) & FN_KEY, 0);
        assert_ne!(carbon_modifiers(mods, 0x33) & FN_KEY, 0);
    }
}
