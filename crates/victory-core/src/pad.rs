//! The keyboard's stand-in gamepad: which key drives each gamepad control.
//!
//! Input reads the keys through it, and anything that shows a control to
//! the player names the key from it, so both agree. [`PadInputs`] says what
//! a running layout puts on each control, for the prompts. It knows nothing
//! of readings or devices.

/// The Windows virtual key of Backspace.
pub const VK_BACK: u8 = 0x08;
/// The Windows virtual key of Tab.
pub const VK_TAB: u8 = 0x09;
/// The Windows virtual key of Enter.
pub const VK_RETURN: u8 = 0x0D;
/// The Windows virtual key of Esc.
pub const VK_ESCAPE: u8 = 0x1B;
/// The Windows virtual key of the left arrow.
pub const VK_LEFT: u8 = 0x25;
/// The Windows virtual key of the up arrow.
pub const VK_UP: u8 = 0x26;
/// The Windows virtual key of the right arrow.
pub const VK_RIGHT: u8 = 0x27;
/// The Windows virtual key of the down arrow.
pub const VK_DOWN: u8 = 0x28;

/// Declares the gamepad's controls and the list of all of them from one
/// list, so that the list cannot miss a control.
macro_rules! pad_controls {
    ($($control:ident),* $(,)?) => {
        /// A control of a gamepad.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum PadControl {
            $($control),*
        }

        impl PadControl {
            /// Every control, in the order declared.
            pub const ALL: &[Self] = &[$(Self::$control),*];
        }
    };
}

pad_controls!(
    Menu,
    View,
    A,
    B,
    X,
    Y,
    Up,
    Down,
    Left,
    Right,
    LeftShoulder,
    RightShoulder,
    LeftStick,
    RightStick,
    LeftTrigger,
    RightTrigger,
    LeftStickUp,
    LeftStickDown,
    LeftStickLeft,
    LeftStickRight,
    RightStickUp,
    RightStickDown,
    RightStickLeft,
    RightStickRight,
);

/// The virtual key that drives `control` on the keyboard's stand-in gamepad;
/// README lists them.
#[must_use]
pub const fn fallback_key(control: PadControl) -> u8 {
    match control {
        PadControl::Menu => VK_ESCAPE,
        PadControl::View => VK_TAB,
        PadControl::A => VK_RETURN,
        PadControl::B => VK_BACK,
        PadControl::X => b'X',
        PadControl::Y => b'Y',
        PadControl::Up => VK_UP,
        PadControl::Down => VK_DOWN,
        PadControl::Left => VK_LEFT,
        PadControl::Right => VK_RIGHT,
        PadControl::LeftShoulder => b'Q',
        PadControl::RightShoulder => b'E',
        PadControl::LeftStick => b'F',
        PadControl::RightStick => b'H',
        PadControl::LeftTrigger => b'Z',
        PadControl::RightTrigger => b'C',
        PadControl::LeftStickUp => b'W',
        PadControl::LeftStickDown => b'S',
        PadControl::LeftStickLeft => b'A',
        PadControl::LeftStickRight => b'D',
        PadControl::RightStickUp => b'I',
        PadControl::RightStickDown => b'K',
        PadControl::RightStickLeft => b'J',
        PadControl::RightStickRight => b'L',
    }
}

/// How many controls a gamepad has.
pub const CONTROLS: usize = PadControl::ALL.len();

/// What drives a control of the stand-in gamepad, for a prompt to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadInput {
    /// A key, by its Windows virtual key.
    Key(u8),
    /// The mouse's left button.
    MouseLeft,
    /// The mouse's right button.
    MouseRight,
    /// The mouse's middle button.
    MouseMiddle,
    /// Moving the mouse.
    MouseMove,
}

/// The input shown for each control; `None` where nothing drives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PadInputs([Option<PadInput>; CONTROLS]);

impl PadInputs {
    /// No control driven by anything.
    #[must_use]
    pub const fn none() -> Self {
        Self([None; CONTROLS])
    }

    /// The stand-in gamepad's own keys ([`fallback_key`]).
    #[must_use]
    pub fn stock() -> Self {
        let mut inputs = Self::none();
        for &control in PadControl::ALL {
            inputs.set(control, Some(PadInput::Key(fallback_key(control))));
        }
        inputs
    }

    /// What drives `control`.
    #[must_use]
    pub fn get(&self, control: PadControl) -> Option<PadInput> {
        self.0.get(control as usize).copied().flatten()
    }

    /// Makes `input` what drives `control`.
    pub fn set(&mut self, control: PadControl, input: Option<PadInput>) {
        if let Some(slot) = self.0.get_mut(control as usize) {
            *slot = input;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PadControl, PadInput, PadInputs, fallback_key};

    #[test]
    fn every_control_has_a_key_of_its_own() {
        let mut keys: Vec<u8> = PadControl::ALL.iter().map(|&c| fallback_key(c)).collect();
        keys.sort_unstable();
        keys.dedup();

        assert_eq!(keys.len(), 24);
    }

    #[test]
    fn each_control_has_a_slot_of_its_own() {
        let mut inputs = PadInputs::none();
        for (at, &control) in (0u8..).zip(PadControl::ALL) {
            inputs.set(control, Some(PadInput::Key(at)));
        }
        for (at, &control) in (0u8..).zip(PadControl::ALL) {
            assert_eq!(inputs.get(control), Some(PadInput::Key(at)), "{control:?}");
        }
        assert_eq!(
            PadInputs::stock().get(PadControl::A),
            Some(PadInput::Key(fallback_key(PadControl::A)))
        );
    }
}
