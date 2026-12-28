use crate::{Hotkey, HotkeyError, HotkeyEvent, HotkeyId};

pub(crate) struct Backend;

impl Backend {
    pub(crate) fn new(_tx: async_channel::Sender<HotkeyEvent>) -> Result<Self, HotkeyError> {
        Err(HotkeyError::UnsupportedPlatform(std::env::consts::OS))
    }

    pub(crate) fn register(&mut self, _id: HotkeyId, _hotkey: &Hotkey) -> Result<(), HotkeyError> {
        Err(HotkeyError::UnsupportedPlatform(std::env::consts::OS))
    }

    pub(crate) fn unregister(&mut self, _id: HotkeyId) -> Result<(), HotkeyError> {
        Ok(())
    }
}
