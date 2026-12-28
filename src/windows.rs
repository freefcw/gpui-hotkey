use crate::{Hotkey, HotkeyError, HotkeyEvent, HotkeyId};
use std::sync::mpsc;
use std::thread::JoinHandle;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F2, VK_F3, VK_F4, VK_F5,
    VK_F6, VK_F7, VK_F8, VK_F9, VK_F10, VK_F11, VK_F12, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT,
    VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA,
    VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_HOTKEY, WM_USER, WNDCLASSW,
};
use windows::core::PCWSTR;

const WM_GPUI_HOTKEY_COMMAND: u32 = WM_USER + 1;
const HRESULT_HOTKEY_ALREADY_REGISTERED: u32 = 0x8007_0581;

enum Command {
    Register {
        id: HotkeyId,
        modifiers: HOT_KEY_MODIFIERS,
        vk: VIRTUAL_KEY,
        reply: mpsc::SyncSender<Result<(), HotkeyError>>,
    },
    Unregister {
        id: HotkeyId,
        reply: mpsc::SyncSender<()>,
    },
    Shutdown,
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

pub(crate) struct Backend {
    hwnd_raw: isize,
    cmd_tx: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
}

impl Backend {
    pub(crate) fn new(tx: async_channel::Sender<HotkeyEvent>) -> Result<Self, HotkeyError> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<isize, HotkeyError>>(1);

        let worker = std::thread::Builder::new()
            .name("gpui-hotkey-win32".into())
            .spawn(move || {
                let class_name: Vec<u16> = "GpuiHotkeyMessageWindow\0".encode_utf16().collect();
                let hinstance = match unsafe { GetModuleHandleW(None) } {
                    Ok(m) => HINSTANCE(m.0),
                    Err(err) => {
                        let _ = ready_tx.send(Err(HotkeyError::Platform(err.to_string())));
                        return;
                    }
                };

                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hinstance,
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                unsafe {
                    let _ = RegisterClassW(&wc);
                }

                let hwnd = match unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        PCWSTR(class_name.as_ptr()),
                        PCWSTR::null(),
                        WINDOW_STYLE(0),
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        Some(hinstance),
                        None,
                    )
                } {
                    Ok(hwnd) => hwnd,
                    Err(err) => {
                        let _ = ready_tx.send(Err(HotkeyError::Platform(err.to_string())));
                        return;
                    }
                };

                let _ = ready_tx.send(Ok(hwnd.0 as isize));

                let mut msg = MSG::default();
                while unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() } {
                    match msg.message {
                        WM_HOTKEY => {
                            let _ = tx.try_send(HotkeyEvent {
                                id: HotkeyId(msg.wParam.0 as u32),
                            });
                        }
                        WM_GPUI_HOTKEY_COMMAND => {
                            while let Ok(cmd) = cmd_rx.try_recv() {
                                match cmd {
                                    Command::Register {
                                        id,
                                        modifiers,
                                        vk,
                                        reply,
                                    } => {
                                        let result = unsafe {
                                            RegisterHotKey(
                                                Some(hwnd),
                                                id.0 as i32,
                                                modifiers,
                                                vk.0 as u32,
                                            )
                                        }
                                        .map_err(|err| {
                                            if err.code().0 as u32
                                                == HRESULT_HOTKEY_ALREADY_REGISTERED
                                            {
                                                HotkeyError::AlreadyInUse
                                            } else {
                                                HotkeyError::Platform(err.to_string())
                                            }
                                        });
                                        let _ = reply.send(result);
                                    }
                                    Command::Unregister { id, reply } => {
                                        unsafe {
                                            let _ = UnregisterHotKey(Some(hwnd), id.0 as i32);
                                        }
                                        let _ = reply.send(());
                                    }
                                    Command::Shutdown => unsafe {
                                        let _ = DestroyWindow(hwnd);
                                        PostQuitMessage(0);
                                    },
                                }
                            }
                        }
                        _ => unsafe {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        },
                    }
                }
            })
            .map_err(|err| HotkeyError::Platform(format!("failed to spawn Win32 thread: {err}")))?;

        let hwnd_raw = ready_rx
            .recv()
            .map_err(|_| HotkeyError::Platform("Win32 hotkey thread exited early".into()))??;

        Ok(Self {
            hwnd_raw,
            cmd_tx,
            worker: Some(worker),
        })
    }

    fn wake_worker(&self) -> Result<(), HotkeyError> {
        let hwnd = HWND(self.hwnd_raw as *mut core::ffi::c_void);
        unsafe { PostMessageW(Some(hwnd), WM_GPUI_HOTKEY_COMMAND, WPARAM(0), LPARAM(0)) }
            .map_err(|err| HotkeyError::Platform(err.to_string()))
    }

    pub(crate) fn register(&mut self, id: HotkeyId, hotkey: &Hotkey) -> Result<(), HotkeyError> {
        let modifiers = map_modifiers(hotkey);
        let vk = map_key_to_vk(&hotkey.key)?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.cmd_tx
            .send(Command::Register {
                id,
                modifiers,
                vk,
                reply: reply_tx,
            })
            .map_err(|_| HotkeyError::Platform("Win32 hotkey worker closed".into()))?;
        self.wake_worker()?;
        reply_rx
            .recv()
            .map_err(|_| HotkeyError::Platform("Win32 hotkey worker closed".into()))?
    }

    pub(crate) fn unregister(&mut self, id: HotkeyId) -> Result<(), HotkeyError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.cmd_tx
            .send(Command::Unregister {
                id,
                reply: reply_tx,
            })
            .map_err(|_| HotkeyError::Platform("Win32 hotkey worker closed".into()))?;
        self.wake_worker()?;
        let _ = reply_rx.recv();
        Ok(())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(Command::Shutdown);
        let _ = self.wake_worker();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn map_modifiers(hotkey: &Hotkey) -> HOT_KEY_MODIFIERS {
    let mut mods = HOT_KEY_MODIFIERS(0);
    if hotkey.modifiers.alt {
        mods |= MOD_ALT;
    }
    if hotkey.modifiers.control {
        mods |= MOD_CONTROL;
    }
    if hotkey.modifiers.shift {
        mods |= MOD_SHIFT;
    }
    if hotkey.modifiers.platform {
        mods |= MOD_WIN;
    }
    mods
}

fn map_key_to_vk(key: &str) -> Result<VIRTUAL_KEY, HotkeyError> {
    let vk = match key.to_ascii_lowercase().as_str() {
        "a" => VIRTUAL_KEY(0x41),
        "b" => VIRTUAL_KEY(0x42),
        "c" => VIRTUAL_KEY(0x43),
        "d" => VIRTUAL_KEY(0x44),
        "e" => VIRTUAL_KEY(0x45),
        "f" => VIRTUAL_KEY(0x46),
        "g" => VIRTUAL_KEY(0x47),
        "h" => VIRTUAL_KEY(0x48),
        "i" => VIRTUAL_KEY(0x49),
        "j" => VIRTUAL_KEY(0x4A),
        "k" => VIRTUAL_KEY(0x4B),
        "l" => VIRTUAL_KEY(0x4C),
        "m" => VIRTUAL_KEY(0x4D),
        "n" => VIRTUAL_KEY(0x4E),
        "o" => VIRTUAL_KEY(0x4F),
        "p" => VIRTUAL_KEY(0x50),
        "q" => VIRTUAL_KEY(0x51),
        "r" => VIRTUAL_KEY(0x52),
        "s" => VIRTUAL_KEY(0x53),
        "t" => VIRTUAL_KEY(0x54),
        "u" => VIRTUAL_KEY(0x55),
        "v" => VIRTUAL_KEY(0x56),
        "w" => VIRTUAL_KEY(0x57),
        "x" => VIRTUAL_KEY(0x58),
        "y" => VIRTUAL_KEY(0x59),
        "z" => VIRTUAL_KEY(0x5A),
        "0" => VIRTUAL_KEY(0x30),
        "1" => VIRTUAL_KEY(0x31),
        "2" => VIRTUAL_KEY(0x32),
        "3" => VIRTUAL_KEY(0x33),
        "4" => VIRTUAL_KEY(0x34),
        "5" => VIRTUAL_KEY(0x35),
        "6" => VIRTUAL_KEY(0x36),
        "7" => VIRTUAL_KEY(0x37),
        "8" => VIRTUAL_KEY(0x38),
        "9" => VIRTUAL_KEY(0x39),
        "f1" => VK_F1,
        "f2" => VK_F2,
        "f3" => VK_F3,
        "f4" => VK_F4,
        "f5" => VK_F5,
        "f6" => VK_F6,
        "f7" => VK_F7,
        "f8" => VK_F8,
        "f9" => VK_F9,
        "f10" => VK_F10,
        "f11" => VK_F11,
        "f12" => VK_F12,
        "space" | " " => VK_SPACE,
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "escape" | "esc" => VK_ESCAPE,
        "backspace" => VK_BACK,
        "delete" => VK_DELETE,
        "insert" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "`" | "~" => VK_OEM_3,
        "-" | "_" => VK_OEM_MINUS,
        "=" | "+" => VK_OEM_PLUS,
        "[" | "{" => VK_OEM_4,
        "]" | "}" => VK_OEM_6,
        "\\" | "|" => VK_OEM_5,
        ";" | ":" => VK_OEM_1,
        "'" | "\"" => VK_OEM_7,
        "," | "<" => VK_OEM_COMMA,
        "." | ">" => VK_OEM_PERIOD,
        "/" | "?" => VK_OEM_2,
        other => return Err(HotkeyError::UnsupportedKey(other.to_string())),
    };
    Ok(vk)
}
