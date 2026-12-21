#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons(pub u8);

impl Buttons {
    pub const A: Self = Self(1 << 0);
    pub const B: Self = Self(1 << 1);
    pub const SELECT: Self = Self(1 << 2);
    pub const START: Self = Self(1 << 3);
    pub const UP: Self = Self(1 << 4);
    pub const DOWN: Self = Self(1 << 5);
    pub const LEFT: Self = Self(1 << 6);
    pub const RIGHT: Self = Self(1 << 7);

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Buttons {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

#[derive(Clone)]
pub struct Input {
    buttons: [Buttons; 2],
    shift: [u8; 2],
    bit: [usize; 2],
    strobe: bool,
}

impl Input {
    #[must_use]
    pub fn new() -> Self {
        Self {
            buttons: [Buttons::default(); 2],
            shift: [0; 2],
            bit: [8; 2],
            strobe: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Sets `player`'s buttons; `player > 1` is a no-op (two controllers).
    pub fn set_buttons(&mut self, player: u8, buttons: Buttons) {
        if let Some(state) = self.buttons.get_mut(player as usize) {
            *state = buttons;
        }
    }

    pub fn write_strobe(&mut self, value: bool) {
        if value {
            // Hardware reloads continuously while strobe is high.
            for (index, buttons) in self.buttons.iter().enumerate() {
                self.shift[index] = buttons.0;
                self.bit[index] = 0;
            }
        }
        self.strobe = value;
    }

    pub fn read(&mut self) -> u8 {
        self.read_player(0)
    }

    pub(crate) fn read_player(&mut self, player: usize) -> u8 {
        if player >= self.buttons.len() {
            return 0x40;
        }
        if self.strobe {
            return 0x40 | (self.buttons[player].0 & 1);
        }
        let bit = if self.bit[player] < 8 {
            (self.shift[player] >> self.bit[player]) & 1
        } else {
            1
        };
        self.bit[player] = (self.bit[player] + 1).min(9);
        0x40 | bit
    }
}

impl Default for Input {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifts_standard_controller_order() {
        let mut input = Input::new();
        input.set_buttons(0, Buttons::A | Buttons::START | Buttons::RIGHT);
        input.write_strobe(true);
        input.write_strobe(false);
        let bits: Vec<u8> = (0..8).map(|_| input.read() & 1).collect();
        assert_eq!(bits, vec![1, 0, 0, 1, 0, 0, 0, 1]);
    }

    #[test]
    fn strobe_high_reads_reflect_live_buttons() {
        let mut input = Input::new();
        input.write_strobe(true);
        assert_eq!(input.read() & 1, 0);
        input.set_buttons(0, Buttons::A);
        assert_eq!(input.read() & 1, 1);
        input.set_buttons(0, Buttons::B); // bit 0 clear
        assert_eq!(input.read() & 1, 0);
        input.set_buttons(0, Buttons::A | Buttons::RIGHT);
        assert_eq!(input.read() & 1, 1);
    }

    #[test]
    fn repeated_strobe_high_writes_reload_shift_register() {
        let mut input = Input::new();
        input.set_buttons(0, Buttons::A);
        input.write_strobe(true);
        input.set_buttons(0, Buttons::RIGHT);
        input.write_strobe(true); // still high: reload, not a no-op
        input.write_strobe(false);
        assert_eq!(input.read() & 1, 0); // A no longer latched
        for _ in 0..6 {
            input.read();
        }
        assert_eq!(input.read() & 1, 1); // RIGHT, bit 7
    }

    #[test]
    fn out_of_range_players_are_ignored() {
        let mut input = Input::new();
        input.set_buttons(2, Buttons::A);
        assert_eq!(input.read_player(2), 0x40);
    }

    #[test]
    fn controllers_have_independent_shift_positions() {
        let mut input = Input::new();
        input.set_buttons(0, Buttons::A);
        input.set_buttons(1, Buttons::B);
        input.write_strobe(true);
        input.write_strobe(false);
        assert_eq!(input.read() & 1, 1);
        assert_eq!(input.read_player(1) & 1, 0);
        assert_eq!(input.read_player(1) & 1, 1);
        assert_eq!(input.read() & 1, 0);
    }
}
