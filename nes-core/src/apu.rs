// 2A03 APU: two pulse channels, triangle, noise, DMC, and the frame sequencer.
// Adapters read per-channel output levels via `channel_levels`, or drain the
// audio-rate level queue the clock records via `take_samples`. Mixing and
// playback stay in the adapter.
//
// Hardware reference: nesdev.org/wiki/APU (NTSC timing).

/// Length counter ticks per load index (bit pattern of $4003/$4007/$400B/$400F bits 7-3).
const LENGTH_TABLE: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22,
    192, 24, 72, 26, 16, 28, 32, 30,
];

/// NTSC noise periods in CPU cycles between LFSR shifts, indexed by $400E bits 3-0.
const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];

/// NTSC DMC timer periods in CPU cycles, indexed by $4010 bits 3-0.
const DMC_PERIODS: [u16; 16] = [
    428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
];

/// Pulse sequencer output for each duty cycle ($4000/$4004 bits 7-6), 8 steps.
const DUTY: [[u8; 8]; 4] = [
    [0, 1, 0, 0, 0, 0, 0, 0], // 12.5%
    [0, 1, 1, 0, 0, 0, 0, 0], // 25%
    [0, 1, 1, 1, 1, 0, 0, 0], // 50%
    [1, 0, 0, 1, 1, 1, 1, 1], // 75%
];

/// APU cycles (CPU/2) at which each frame sequencer step fires, NTSC.
/// The freerun sequence uses the first four; external synchronization adds a fifth.
const SEQ_STEPS: [u32; 5] = [3728, 7456, 11185, 14914, 18640];

/// Audio samples recorded per second, and the rounded NTSC CPU clock they derive from.
const SAMPLE_RATE: u32 = 44_100;
const CPU_CLOCK: u32 = 1_789_773;

// shortcut: bounded queue drops audio when an adapter falls behind; raise it if a frontend needs deeper buffering.
const SAMPLE_QUEUE_LIMIT: usize = 4096;

#[derive(Clone)]
struct Envelope {
    start: bool,
    divider: u8,
    decay: u8,
    // Bit 5 of $4000/$4004/$400C: envelope loop and length counter halt.
    loop_flag: bool,
    constant: bool,
    volume: u8,
}

impl Envelope {
    const fn new() -> Self {
        Self {
            start: false,
            divider: 0,
            decay: 0,
            loop_flag: false,
            constant: false,
            volume: 0,
        }
    }

    /// Clocked by the quarter frame (every sequencer step).
    const fn quarter(&mut self) {
        if self.start {
            self.start = false;
            self.decay = 15;
            self.divider = self.volume;
        } else if self.divider == 0 {
            self.divider = self.volume;
            if self.decay > 0 {
                self.decay -= 1;
            } else if self.loop_flag {
                self.decay = 15;
            }
        } else {
            self.divider -= 1;
        }
    }

    const fn output(&self) -> u8 {
        if self.constant {
            self.volume
        } else {
            self.decay
        }
    }
}

#[derive(Clone)]
// The bool fields mirror individual hardware register bits.
#[allow(clippy::struct_excessive_bools)]
struct Pulse {
    length: u8,
    duty: u8,
    env: Envelope,
    sweep_enabled: bool,
    sweep_period: u8,
    sweep_negate: bool,
    sweep_shift: u8,
    sweep_counter: u8,
    sweep_reload: bool,
    // Pulse 1 adds the ones' complement when negating, pulse 2 the two's complement.
    two_s_complement: bool,
    period: u16,
    target: u16,
    muted: bool,
    timer: u16,
    phase: u8,
}

impl Pulse {
    const fn new(two_s_complement: bool) -> Self {
        Self {
            length: 0,
            duty: 0,
            env: Envelope::new(),
            sweep_enabled: false,
            sweep_period: 0,
            sweep_negate: false,
            sweep_shift: 0,
            sweep_counter: 0,
            sweep_reload: false,
            two_s_complement,
            period: 0,
            target: 0,
            muted: false,
            timer: 0,
            phase: 0,
        }
    }

    const fn set_period(&mut self, period: u16) {
        self.period = period & 0x7FF;
        self.update_target();
    }

    /// The target is recomputed on every period change; a target above $7FF mutes
    /// the channel even when the sweep unit is disabled.
    const fn update_target(&mut self) {
        let change = self.period >> self.sweep_shift;
        let target = if self.sweep_negate {
            let subtract = if self.two_s_complement {
                change
            } else {
                change + 1
            };
            self.period.saturating_sub(subtract)
        } else {
            self.period + change
        };
        self.muted = target > 0x7FF;
        self.target = target;
    }

    const fn quarter(&mut self) {
        self.env.quarter();
    }

    /// Clocked by the half frame: length counter and sweep unit.
    /// The length halt shares bit 5 with the envelope loop flag.
    const fn half_frame(&mut self) {
        if !self.env.loop_flag && self.length > 0 {
            self.length -= 1;
        }
        if self.sweep_counter == 0 && self.sweep_enabled && self.sweep_shift != 0 && !self.muted {
            self.set_period(self.target);
        }
        if self.sweep_counter == 0 || self.sweep_reload {
            self.sweep_counter = self.sweep_period;
            self.sweep_reload = false;
        } else {
            self.sweep_counter -= 1;
        }
    }

    /// Clocked every APU cycle (every second CPU cycle).
    const fn tick(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            self.phase = (self.phase + 1) & 7;
        } else {
            self.timer -= 1;
        }
    }

    const fn level(&self) -> u8 {
        if DUTY[self.duty as usize][self.phase as usize] == 0
            || self.muted
            || self.length == 0
            || self.period < 8
        {
            0
        } else {
            self.env.output()
        }
    }
}

#[derive(Clone)]
struct Triangle {
    length: u8,
    // Bit 7 of $4008: linear counter control and length counter halt.
    linear_control: bool,
    linear_reload: u8,
    linear_counter: u8,
    reload_flag: bool,
    period: u16,
    timer: u16,
    step: u8,
}

impl Triangle {
    const fn new() -> Self {
        Self {
            length: 0,
            linear_control: false,
            linear_reload: 0,
            linear_counter: 0,
            reload_flag: false,
            period: 0,
            timer: 0,
            step: 0,
        }
    }

    const fn set_period(&mut self, period: u16) {
        self.period = period & 0x7FF;
    }

    /// Clocked by the quarter frame: reload or decrement the linear counter.
    const fn quarter(&mut self) {
        if self.reload_flag {
            self.linear_counter = self.linear_reload;
        } else if self.linear_counter > 0 {
            self.linear_counter -= 1;
        }
        if !self.linear_control {
            self.reload_flag = false;
        }
    }

    const fn half_frame(&mut self) {
        if !self.linear_control && self.length > 0 {
            self.length -= 1;
        }
    }

    /// The triangle timer ticks at CPU rate; the sequencer only advances while
    /// both counters are nonzero.
    const fn tick(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            if self.length > 0 && self.linear_counter > 0 {
                self.step = (self.step + 1) & 31;
            }
        } else {
            self.timer -= 1;
        }
    }

    // Halting (either counter at zero) freezes the sequencer in `tick`;
    // the output holds the last step's value rather than going silent.
    const fn level(&self) -> u8 {
        if self.step < 16 {
            15 - self.step
        } else {
            self.step - 16
        }
    }
}

#[derive(Clone)]
struct Noise {
    length: u8,
    env: Envelope,
    mode: bool,
    timer_reload: u16,
    timer: u16,
    shift: u16,
}

impl Noise {
    const fn new() -> Self {
        Self {
            length: 0,
            env: Envelope::new(),
            mode: false,
            timer_reload: NOISE_PERIODS[0] / 2 - 1,
            timer: 0,
            // Power-up state; a hardware reset would not clear it, but a full
            // reset here keeps the core deterministic.
            shift: 1,
        }
    }

    const fn quarter(&mut self) {
        self.env.quarter();
    }

    const fn half_frame(&mut self) {
        // The noise length halt shares bit 5 with the envelope loop flag.
        if !self.env.loop_flag && self.length > 0 {
            self.length -= 1;
        }
    }

    /// Clocked every APU cycle (every second CPU cycle).
    const fn tick(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_reload;
            let source = if self.mode {
                self.shift >> 6
            } else {
                self.shift >> 1
            };
            let feedback = (self.shift & 1) ^ (source & 1);
            self.shift >>= 1;
            if feedback != 0 {
                self.shift |= 0x4000;
            }
        } else {
            self.timer -= 1;
        }
    }

    const fn level(&self) -> u8 {
        if self.shift & 1 == 0 && self.length > 0 {
            self.env.output()
        } else {
            0
        }
    }
}

#[derive(Clone)]
// The bool fields mirror individual hardware register bits.
#[allow(clippy::struct_excessive_bools)]
struct Dmc {
    irq_enabled: bool,
    loop_flag: bool,
    rate: u8,
    timer: u16,
    shift: u8,
    bits_remaining: u8,
    buffer: Option<u8>,
    output: u8,
    addr: u16,
    addr_reload: u16,
    bytes_remaining: u16,
    length_reload: u16,
    fetch_pending: bool,
    irq_pending: bool,
}

impl Dmc {
    const fn new() -> Self {
        Self {
            irq_enabled: false,
            loop_flag: false,
            rate: 0,
            timer: 0,
            shift: 0,
            bits_remaining: 0,
            buffer: None,
            output: 0,
            addr: 0,
            addr_reload: 0,
            bytes_remaining: 0,
            length_reload: 0,
            fetch_pending: false,
            irq_pending: false,
        }
    }

    fn period(&self) -> u16 {
        DMC_PERIODS[usize::from(self.rate)]
    }

    /// Clocked every CPU cycle. Consumes one delta bit per period and keeps
    /// the sample buffer filled ahead of the shift register.
    fn tick(&mut self) {
        self.timer = self.timer.saturating_sub(1);
        if self.timer == 0 {
            self.timer = self.period();
            self.shift_bit();
        }
        if self.buffer.is_none() && self.bytes_remaining > 0 && !self.fetch_pending {
            self.fetch_pending = true;
        }
    }

    const fn shift_bit(&mut self) {
        if self.bits_remaining == 0 {
            match self.buffer.take() {
                Some(byte) => {
                    self.shift = byte;
                    self.bits_remaining = 8;
                }
                None => return,
            }
        }
        let bit = self.shift & 1;
        self.shift >>= 1;
        self.bits_remaining -= 1;
        if bit == 1 {
            if self.output < 126 {
                self.output += 2;
            }
        } else if self.output > 1 {
            self.output -= 2;
        }
    }

    const fn level(&self) -> u8 {
        self.output
    }

    const fn playing(&self) -> bool {
        self.bytes_remaining != 0
    }
}

#[derive(Clone)]
// The bool fields mirror individual hardware register bits.
#[allow(clippy::struct_excessive_bools)]
pub struct Apu {
    pulse: [Pulse; 2],
    triangle: Triangle,
    noise: Noise,
    dmc: Dmc,
    // APU cycles since the last $4017 write, and the next step to fire.
    seq_cycle: u32,
    seq_step: u8,
    // Toggles every CPU cycle; APU-cycle work happens on the second half.
    half_cycle: bool,
    irq_inhibit: bool,
    ext_sync: bool,
    // Level-triggered frame IRQ; cleared by a $4015 status read.
    frame_irq: bool,
    // CPU cycles toward the next audio-rate sample, and the recorded queue.
    sample_phase: u32,
    samples: Vec<[u8; 5]>,
}

impl Apu {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pulse: [Pulse::new(false), Pulse::new(true)],
            triangle: Triangle::new(),
            noise: Noise::new(),
            dmc: Dmc::new(),
            seq_cycle: 0,
            seq_step: 0,
            half_cycle: false,
            irq_inhibit: false,
            ext_sync: false,
            frame_irq: false,
            sample_phase: 0,
            samples: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn write_reg(&mut self, addr: u16, value: u8) {
        match addr {
            0x4000..=0x4007 => {
                let pulse = &mut self.pulse[usize::from(addr & 4 != 0)];
                match addr & 3 {
                    0 => {
                        pulse.duty = value >> 6;
                        pulse.env.loop_flag = value & 0x20 != 0;
                        pulse.env.constant = value & 0x10 != 0;
                        pulse.env.volume = value & 0x0F;
                    }
                    1 => {
                        pulse.sweep_enabled = value & 0x80 != 0;
                        pulse.sweep_period = (value >> 4) & 7;
                        pulse.sweep_negate = value & 8 != 0;
                        pulse.sweep_shift = value & 7;
                        pulse.sweep_reload = true;
                        pulse.update_target();
                    }
                    2 => pulse.set_period((pulse.period & 0x700) | u16::from(value)),
                    _ => {
                        pulse.length = LENGTH_TABLE[usize::from(value >> 3)];
                        pulse.set_period((pulse.period & 0xFF) | (u16::from(value & 7) << 8));
                        pulse.phase = 0;
                        pulse.env.start = true;
                    }
                }
            }
            0x4008 => {
                self.triangle.linear_control = value & 0x80 != 0;
                self.triangle.linear_reload = value & 0x7F;
            }
            0x400A => self
                .triangle
                .set_period((self.triangle.period & 0x700) | u16::from(value)),
            0x400B => {
                self.triangle.length = LENGTH_TABLE[usize::from(value >> 3)];
                self.triangle
                    .set_period((self.triangle.period & 0xFF) | (u16::from(value & 7) << 8));
                self.triangle.reload_flag = true;
            }
            0x400C => {
                self.noise.env.loop_flag = value & 0x20 != 0;
                self.noise.env.constant = value & 0x10 != 0;
                self.noise.env.volume = value & 0x0F;
            }
            0x400E => {
                self.noise.mode = value & 0x80 != 0;
                let index = usize::from(value & 0x0F);
                self.noise.timer_reload = NOISE_PERIODS[index] / 2 - 1;
            }
            0x400F => {
                self.noise.length = LENGTH_TABLE[usize::from(value >> 3)];
                self.noise.env.start = true;
            }
            0x4010 => {
                self.dmc.irq_enabled = value & 0x80 != 0;
                if !self.dmc.irq_enabled {
                    self.dmc.irq_pending = false;
                }
                self.dmc.loop_flag = value & 0x40 != 0;
                self.dmc.rate = value & 0x0F;
            }
            0x4011 => self.dmc.output = value & 0x7F,
            0x4012 => self.dmc.addr_reload = 0xC000 | (u16::from(value) << 6),
            0x4013 => self.dmc.length_reload = u16::from(value) * 16 + 1,
            0x4015 => {
                // Writing zero forces the channel's length counter to zero.
                for (bit, pulse) in self.pulse.iter_mut().enumerate() {
                    if value & (1 << bit) == 0 {
                        pulse.length = 0;
                    }
                }
                if value & 0x04 == 0 {
                    self.triangle.length = 0;
                }
                if value & 0x08 == 0 {
                    self.noise.length = 0;
                }
                if value & 0x10 == 0 {
                    self.dmc.bytes_remaining = 0;
                } else if self.dmc.bytes_remaining == 0 {
                    self.dmc.addr = self.dmc.addr_reload;
                    self.dmc.bytes_remaining = self.dmc.length_reload;
                }
                // Any $4015 write clears the DMC sample-end IRQ flag.
                self.dmc.irq_pending = false;
            }
            0x4017 => {
                self.irq_inhibit = value & 0x40 != 0;
                self.ext_sync = value & 0x80 != 0;
                self.seq_cycle = 0;
                self.seq_step = 0;
                if self.irq_inhibit {
                    self.frame_irq = false;
                }
                if self.ext_sync {
                    // Writing the sync bit also generates quarter and half frame clocks.
                    self.quarter_frame();
                    self.half_frame();
                }
            }
            // $4009 and $400D are unused.
            _ => {}
        }
    }

    pub fn read_status(&mut self) -> u8 {
        let mut status = 0;
        for (bit, pulse) in self.pulse.iter().enumerate() {
            if pulse.length > 0 {
                status |= 1 << bit;
            }
        }
        if self.triangle.length > 0 {
            status |= 0x04;
        }
        if self.noise.length > 0 {
            status |= 0x08;
        }
        if self.dmc.playing() {
            status |= 0x10;
        }
        if self.frame_irq {
            status |= 0x40;
        }
        if self.dmc.irq_pending {
            status |= 0x80;
        }
        // Reading clears the frame IRQ only; the DMC IRQ clears on write.
        self.frame_irq = false;
        status
    }

    /// Per-channel output levels (pulse 1, pulse 2, triangle, noise, DMC):
    /// the first four are 0..=15, the DMC is 0..=127. Mixing and playback
    /// are up to the audio adapter.
    #[must_use]
    pub const fn channel_levels(&self) -> [u8; 5] {
        [
            self.pulse[0].level(),
            self.pulse[1].level(),
            self.triangle.level(),
            self.noise.level(),
            self.dmc.level(),
        ]
    }

    pub fn clock(&mut self, cpu_cycles: u32) {
        for _ in 0..cpu_cycles {
            self.sample_phase += SAMPLE_RATE;
            while self.sample_phase >= CPU_CLOCK {
                self.sample_phase -= CPU_CLOCK;
                if self.samples.len() < SAMPLE_QUEUE_LIMIT {
                    let levels = self.channel_levels();
                    self.samples.push(levels);
                }
            }
            self.triangle.tick();
            self.dmc.tick();
            self.half_cycle = !self.half_cycle;
            if self.half_cycle {
                continue;
            }
            for pulse in &mut self.pulse {
                pulse.tick();
            }
            self.noise.tick();
            self.seq_tick();
        }
    }

    /// Drains the audio-rate channel-level queue recorded by [`Self::clock`].
    pub fn take_samples(&mut self) -> Vec<[u8; 5]> {
        std::mem::take(&mut self.samples)
    }

    #[must_use]
    pub const fn irq_asserted(&self) -> bool {
        self.frame_irq || self.dmc.irq_pending
    }

    /// Takes a pending DMC sample-byte fetch, returning the address to read.
    /// `None` when no fetch is pending or playback was stopped meanwhile.
    pub(crate) const fn dmc_take_fetch(&mut self) -> Option<u16> {
        if !self.dmc.fetch_pending {
            return None;
        }
        self.dmc.fetch_pending = false;
        if self.dmc.bytes_remaining > 0 {
            Some(self.dmc.addr)
        } else {
            None
        }
    }

    /// Feeds a byte fetched by the bus into the DMC sample buffer.
    pub(crate) const fn dmc_feed(&mut self, byte: u8) {
        self.dmc.buffer = Some(byte);
        self.dmc.addr = if self.dmc.addr == 0xFFFF {
            0x8000
        } else {
            self.dmc.addr + 1
        };
        if self.dmc.bytes_remaining > 0 {
            self.dmc.bytes_remaining -= 1;
        }
        if self.dmc.bytes_remaining == 0 {
            if self.dmc.loop_flag {
                self.dmc.addr = self.dmc.addr_reload;
                self.dmc.bytes_remaining = self.dmc.length_reload;
            } else if self.dmc.irq_enabled {
                self.dmc.irq_pending = true;
            }
        }
    }

    fn seq_tick(&mut self) {
        let steps = if self.ext_sync { 5 } else { 4 };
        self.seq_cycle += 1;
        if usize::from(self.seq_step) == steps {
            // The last step executed; the counter resets on the next APU cycle.
            self.seq_cycle = 0;
            self.seq_step = 0;
            return;
        }
        if self.seq_cycle >= SEQ_STEPS[usize::from(self.seq_step)] {
            self.fire_step(self.seq_step);
            self.seq_step += 1;
        }
    }

    fn fire_step(&mut self, step: u8) {
        self.quarter_frame();
        let half = if self.ext_sync {
            step == 1 || step == 4
        } else {
            step == 1 || step == 3
        };
        if half {
            self.half_frame();
        }
        if !self.ext_sync && step == 3 && !self.irq_inhibit {
            self.frame_irq = true;
        }
    }

    fn quarter_frame(&mut self) {
        for pulse in &mut self.pulse {
            pulse.quarter();
        }
        self.noise.quarter();
        self.triangle.quarter();
    }

    fn half_frame(&mut self) {
        for pulse in &mut self.pulse {
            pulse.half_frame();
        }
        self.triangle.half_frame();
        self.noise.half_frame();
    }
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_all_lengths(apu: &mut Apu) {
        apu.write_reg(0x4015, 0x0F);
        apu.write_reg(0x4003, 0x00);
        apu.write_reg(0x4007, 0x00);
        apu.write_reg(0x400B, 0x00);
        apu.write_reg(0x400F, 0x00);
    }

    #[test]
    fn status_reports_length_counters_and_clears_frame_irq() {
        let mut apu = Apu::new();
        load_all_lengths(&mut apu);
        assert_eq!(apu.read_status() & 0x0F, 0x0F);
        apu.write_reg(0x4017, 0x00);
        apu.clock(29_828);
        assert_eq!(apu.read_status() & 0x40, 0x40);
        assert_eq!(apu.read_status() & 0x40, 0);
    }

    #[test]
    fn frame_irq_stays_asserted_until_status_is_read() {
        let mut apu = Apu::new();
        apu.write_reg(0x4017, 0);
        apu.clock(29_828);
        assert!(apu.irq_asserted());
        // Level-triggered: polling does not clear it, only a status read does.
        assert!(apu.irq_asserted());
        apu.read_status();
        assert!(!apu.irq_asserted());
    }

    #[test]
    fn frame_irq_is_inhibited_and_silenced_in_sync_mode() {
        let mut apu = Apu::new();
        apu.write_reg(0x4017, 0x40);
        apu.clock(29_828);
        assert!(!apu.irq_asserted());

        apu.write_reg(0x4017, 0x80);
        apu.clock(29_828 * 2);
        assert!(!apu.irq_asserted());
    }

    #[test]
    fn external_sync_write_generates_immediate_clocks() {
        let mut apu = Apu::new();
        apu.write_reg(0x4003, 0x00);
        apu.write_reg(0x4015, 0x01);
        assert_eq!(apu.pulse[0].length, 10);
        // The sync write fires a half frame, clocking the length counter once.
        apu.write_reg(0x4017, 0x80);
        assert_eq!(apu.pulse[0].length, 9);
    }

    #[test]
    fn length_counter_expires_pulses_and_noise_but_triangle_holds() {
        let mut apu = Apu::new();
        load_all_lengths(&mut apu);
        // Length index 0 lasts 10 half frames, reached around 149k CPU cycles.
        apu.clock(150_000);
        assert_eq!(apu.read_status() & 0x0F, 0);
        // Pulses (period 0) and noise go silent; the triangle only halts,
        // holding its step-0 value of 15 (its linear counter was never loaded).
        assert_eq!(apu.channel_levels(), [0, 0, 15, 0, 0]);
    }

    #[test]
    fn writing_zero_to_enable_forces_length_to_zero() {
        let mut apu = Apu::new();
        load_all_lengths(&mut apu);
        apu.write_reg(0x4015, 0x00);
        assert_eq!(apu.read_status() & 0x0F, 0);
    }

    #[test]
    fn envelope_restarts_decays_and_loops() {
        let mut apu = Apu::new();
        apu.write_reg(0x4000, 0x1F);
        // $4000 sets volume/duty only; the start flag comes from $4003.
        assert!(!apu.pulse[0].env.start);
        apu.write_reg(0x4003, 0x00);
        assert!(apu.pulse[0].env.start);
        apu.quarter_frame();
        assert!(!apu.pulse[0].env.start);
        assert_eq!(apu.pulse[0].env.decay, 15);
        for _ in 0..15 {
            apu.quarter_frame();
        }
        assert_eq!(apu.pulse[0].env.decay, 15);
        apu.quarter_frame();
        assert_eq!(apu.pulse[0].env.decay, 14);

        // Restart via $4003 with the loop flag set on $4000 first.
        apu.write_reg(0x4000, 0x2F);
        apu.write_reg(0x4003, 0x00);
        apu.quarter_frame();
        assert_eq!(apu.pulse[0].env.decay, 15);
        // Each decay step takes volume+1 = 16 quarter frames; after the last one
        // the loop flag reloads the decay counter.
        for _ in 0..16 * 16 {
            apu.quarter_frame();
        }
        assert_eq!(apu.pulse[0].env.decay, 15);

        apu.write_reg(0x4000, 0x3F);
        assert_eq!(apu.pulse[0].env.output(), 15);
    }

    #[test]
    fn writing_4000_does_not_restart_envelope_decay() {
        let mut apu = Apu::new();
        apu.write_reg(0x4000, 0x1F);
        apu.write_reg(0x4003, 0x00);
        apu.quarter_frame();
        for _ in 0..16 {
            apu.quarter_frame();
        }
        assert_eq!(apu.pulse[0].env.decay, 14);
        // A duty/volume tweak must not reset the decay counter.
        apu.write_reg(0x4000, 0x1F);
        assert!(!apu.pulse[0].env.start);
        apu.quarter_frame();
        assert_eq!(apu.pulse[0].env.decay, 14);
    }

    #[test]
    fn sweep_applies_target_on_half_frame() {
        let mut apu = Apu::new();
        // Negate, shift 1, period 512: pulse 1 subtracts the ones' complement
        // (256 + 1) and pulse 2 the two's complement (256).
        apu.write_reg(0x4001, 0x99);
        apu.write_reg(0x4002, 0x00);
        apu.write_reg(0x4003, 0x02);
        apu.write_reg(0x4005, 0x99);
        apu.write_reg(0x4006, 0x00);
        apu.write_reg(0x4007, 0x02);
        assert_eq!(apu.pulse[0].target, 255);
        assert_eq!(apu.pulse[1].target, 256);
        apu.half_frame();
        assert_eq!(apu.pulse[0].period, 255);
        assert_eq!(apu.pulse[1].period, 256);
    }

    #[test]
    fn sweep_overflow_mutes_channel() {
        let mut apu = Apu::new();
        apu.write_reg(0x4003, 0xFC);
        assert_eq!(apu.pulse[0].period, 0x400);
        // Shift 0 doubles the period past $7FF, muting even with sweep disabled.
        apu.write_reg(0x4001, 0x00);
        assert!(apu.pulse[0].muted);
        // Duty 3 is high at phase 0, so the level proves the mute, not the phase.
        apu.write_reg(0x4000, 0xDF);
        assert_eq!(apu.channel_levels()[0], 0);
    }

    #[test]
    fn pulse_follows_duty_sequence_and_silences_below_period_eight() {
        let mut apu = Apu::new();
        apu.write_reg(0x4000, 0x9F);
        apu.write_reg(0x4002, 0x08);
        apu.write_reg(0x4003, 0xF8);
        apu.write_reg(0x4015, 0x01);
        apu.quarter_frame();
        assert_eq!(apu.pulse[0].phase, 0);
        assert_eq!(apu.channel_levels()[0], 0);
        // The timer reloads every period+1 APU cycles (two CPU cycles each).
        apu.clock(2);
        assert_eq!(apu.pulse[0].phase, 1);
        assert_eq!(apu.channel_levels()[0], 15);
        apu.write_reg(0x4002, 0x07);
        assert_eq!(apu.channel_levels()[0], 0);
        apu.write_reg(0x4002, 0x08);
        apu.clock(72);
        assert_eq!(apu.pulse[0].phase, 5);
        assert_eq!(apu.channel_levels()[0], 0);
    }

    #[test]
    fn triangle_holds_until_linear_counter_reloads_and_walks_the_wave() {
        let mut apu = Apu::new();
        apu.write_reg(0x400B, 0xF8);
        assert!(apu.triangle.reload_flag);
        // Halted (linear counter still 0): the sequencer holds step 0, level 15.
        assert_eq!(apu.triangle.level(), 15);
        apu.quarter_frame();
        // Control flag clear: the reload flag is cleared and the counter decrements.
        assert!(!apu.triangle.reload_flag);
        assert_eq!(apu.triangle.linear_counter, 0);

        apu.write_reg(0x4008, 0xFF);
        apu.write_reg(0x400B, 0xF8);
        apu.quarter_frame();
        assert_eq!(apu.triangle.linear_counter, 127);
        assert_eq!(apu.triangle.level(), 15);
        // Period 1: the step advances every two CPU cycles.
        apu.write_reg(0x400A, 0x01);
        apu.clock(4);
        assert_eq!(apu.triangle.step, 2);
        assert_eq!(apu.triangle.level(), 13);
        apu.clock(32 * 2);
        assert_eq!(apu.triangle.step, 2);
        assert_eq!(apu.triangle.level(), 13);
    }

    #[test]
    fn triangle_walks_full_32_step_sequence_with_duplicated_extremes() {
        let mut apu = Apu::new();
        apu.write_reg(0x4008, 0xFF);
        apu.write_reg(0x400B, 0xF8);
        apu.quarter_frame();
        apu.write_reg(0x400A, 0x01);
        assert_eq!((apu.triangle.step, apu.triangle.level()), (0, 15));
        // Period 1: each step advance takes two CPU cycles.
        let expected = [
            14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, // steps 1..=15
            0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, // steps 16..=31
        ];
        for (step, level) in expected.into_iter().enumerate() {
            apu.clock(2);
            assert_eq!(
                (apu.triangle.step, apu.triangle.level()),
                (u8::try_from(step + 1).unwrap(), level)
            );
        }
        apu.clock(2);
        assert_eq!((apu.triangle.step, apu.triangle.level()), (0, 15));
    }

    #[test]
    fn triangle_holds_last_value_when_disabled_via_4015() {
        let mut apu = Apu::new();
        apu.write_reg(0x4008, 0xFF);
        apu.write_reg(0x400B, 0xF8);
        apu.quarter_frame();
        apu.write_reg(0x400A, 0x01);
        apu.clock(4);
        assert_eq!((apu.triangle.step, apu.triangle.level()), (2, 13));
        // Clearing the length counter halts the sequencer; it must hold
        // level 13, not go silent.
        apu.write_reg(0x4015, 0x00);
        apu.clock(100);
        assert_eq!((apu.triangle.step, apu.triangle.level()), (2, 13));
    }

    #[test]
    fn noise_shifts_lfsr_and_gates_on_bit_zero() {
        let mut apu = Apu::new();
        apu.write_reg(0x400E, 0x00);
        apu.write_reg(0x400C, 0x1F);
        apu.write_reg(0x400F, 0xF8);
        apu.write_reg(0x4015, 0x08);
        apu.quarter_frame();
        assert_eq!(apu.noise.shift, 1);
        // Period index 0: one shift every two APU cycles (four CPU cycles).
        apu.clock(4);
        assert_eq!(apu.noise.shift, 0x4000);
        apu.clock(4);
        assert_eq!(apu.noise.shift, 0x2000);
        apu.write_reg(0x400E, 0x80);
        apu.noise.shift = 0x0041;
        apu.clock(4);
        // Periodic mode feeds back bit 0 XOR bit 6: 1 XOR 1 = 0.
        assert_eq!(apu.noise.shift, 0x0020);
        apu.noise.shift = 0x0040;
        apu.clock(4);
        assert_eq!(apu.noise.shift, 0x4020);
    }

    /// Starts a one-byte sample at rate $F (54 CPU cycles) and feeds `byte`.
    fn start_dmc(apu: &mut Apu, byte: u8) {
        apu.write_reg(0x4010, 0x0F);
        apu.write_reg(0x4012, 0x00);
        apu.write_reg(0x4013, 0x00);
        apu.write_reg(0x4015, 0x10);
        apu.clock(1);
        assert_eq!(apu.dmc_take_fetch(), Some(0xC000));
        apu.dmc_feed(byte);
    }

    #[test]
    fn dmc_direct_counter_load_sets_output() {
        let mut apu = Apu::new();
        apu.write_reg(0x4011, 0xFF);
        assert_eq!(apu.channel_levels()[4], 0x7F);
        apu.write_reg(0x4011, 0x00);
        assert_eq!(apu.channel_levels()[4], 0);
        apu.write_reg(0x4011, 0x55);
        assert_eq!(apu.channel_levels()[4], 0x55);
    }

    #[test]
    fn dmc_delta_bits_step_by_two_and_clamp() {
        let mut apu = Apu::new();
        apu.write_reg(0x4011, 0x10);
        start_dmc(&mut apu, 0xFF);
        apu.clock(54);
        assert_eq!(apu.channel_levels()[4], 0x12);
        for _ in 0..7 {
            apu.clock(54);
        }
        assert_eq!(apu.channel_levels()[4], 0x20); // eight +2 steps
        // Clamped at 126/127 and at 0.
        apu.write_reg(0x4011, 0x7F);
        apu.clock(54);
        assert_eq!(apu.channel_levels()[4], 0x7F);
        apu.write_reg(0x4011, 0x00);
        apu.clock(54);
        assert_eq!(apu.channel_levels()[4], 0);
    }

    #[test]
    fn dmc_address_and_length_reload_values() {
        let mut apu = Apu::new();
        apu.write_reg(0x4012, 0x02);
        assert_eq!(apu.dmc.addr_reload, 0xC080);
        apu.write_reg(0x4013, 0x01);
        assert_eq!(apu.dmc.length_reload, 17);
    }

    #[test]
    fn dmc_status_and_irq_on_sample_end() {
        let mut apu = Apu::new();
        apu.write_reg(0x4010, 0x8F); // IRQ enabled, rate $F
        apu.write_reg(0x4012, 0x00);
        apu.write_reg(0x4013, 0x00);
        apu.write_reg(0x4015, 0x10);
        assert_eq!(apu.read_status() & 0x10, 0x10);
        apu.clock(1);
        assert_eq!(apu.dmc_take_fetch(), Some(0xC000));
        assert!(!apu.irq_asserted());
        apu.dmc_feed(0x00);
        // Fetching the last byte ends the sample and raises the IRQ.
        assert_eq!(apu.read_status() & 0x80, 0x80);
        assert!(apu.irq_asserted());
        // Reading $4015 does not clear the DMC IRQ; writing does.
        apu.read_status();
        assert!(apu.irq_asserted());
        apu.write_reg(0x4015, 0x00);
        assert!(!apu.irq_asserted());
    }

    #[test]
    fn dmc_loop_reloads_and_suppresses_irq() {
        let mut apu = Apu::new();
        apu.write_reg(0x4010, 0xCF); // IRQ enabled, loop, rate $F
        apu.write_reg(0x4012, 0x00);
        apu.write_reg(0x4013, 0x00);
        apu.write_reg(0x4015, 0x10);
        apu.clock(1);
        assert_eq!(apu.dmc_take_fetch(), Some(0xC000));
        apu.dmc_feed(0x00);
        assert_eq!(apu.read_status() & 0x10, 0x10);
        assert_eq!(apu.read_status() & 0x80, 0);
        assert_eq!(apu.dmc.addr, 0xC000);
    }

    #[test]
    fn dmc_stopping_via_4015_aborts_pending_fetch() {
        let mut apu = Apu::new();
        apu.write_reg(0x4012, 0x00);
        apu.write_reg(0x4013, 0x00);
        apu.write_reg(0x4015, 0x10);
        apu.clock(1);
        apu.write_reg(0x4015, 0x00);
        assert_eq!(apu.read_status() & 0x10, 0);
        assert_eq!(apu.dmc_take_fetch(), None);
    }

    #[test]
    fn sample_queue_records_levels_at_audio_rate_and_drains() {
        let mut apu = Apu::new();
        // Constant volume 15, 12.5% duty, period 8: audible once per duty cycle.
        apu.write_reg(0x4000, 0x3F);
        apu.write_reg(0x4002, 0x08);
        apu.write_reg(0x4003, 0xF8);
        apu.write_reg(0x4015, 0x01);
        apu.clock(1_000);
        let samples = apu.take_samples();
        // 1000 CPU cycles is about 24 samples at 44.1 kHz.
        assert!((20..30).contains(&samples.len()));
        assert!(samples.iter().any(|levels| levels[0] > 0));
        assert_eq!(apu.take_samples(), [] as [[u8; 5]; 0]);
    }

    #[test]
    fn sample_queue_stays_bounded_when_undrained() {
        let mut apu = Apu::new();
        apu.clock(1_000_000);
        assert_eq!(apu.take_samples().len(), SAMPLE_QUEUE_LIMIT);
    }
}
