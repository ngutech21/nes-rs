#[cfg(target_arch = "wasm32")]
use js_sys::Int16Array;
use nes_core::Nes;
use nes_core::input::Buttons;
use nes_core::ppu::{self, Frame};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

/// Emulator state exposed to the web shell: ROM loading, frame rendering,
/// and keyboard input. DOM scheduling lives in the shell, not here.
#[wasm_bindgen]
pub struct Emulator {
    nes: Nes,
    buttons: u8,
    /// Held state per `KEY_CODES` entry, so aliased codes (e.g. `ArrowUp`
    /// and `KeyW`) do not clear each other's bit on release.
    held: [bool; KEY_CODES.len()],
    /// One-pole lowpass state, carried across `audio_samples` calls.
    smooth: f32,
}

#[wasm_bindgen]
impl Emulator {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            nes: Nes::new(),
            buttons: 0,
            held: [false; KEY_CODES.len()],
            smooth: -HALF_SCALE, // centred zero level, not the i16 midpoint
        }
    }

    /// Loads an iNES ROM (mappers 0, 1, 4, and 5).
    ///
    /// # Errors
    /// Returns a JS error string for an invalid header or unsupported mapper.
    pub fn load_rom(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.nes
            .load_rom(bytes)
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        self.smooth = -HALF_SCALE; // drop the previous ROM's filter tail
        Ok(())
    }

    /// Runs one frame and blits it to the canvas. Call
    /// [`Self::audio_samples`] afterwards to drain the frame's audio.
    ///
    /// # Errors
    /// Returns a JS error when the frame fails, the canvas has no 2d context,
    /// or the frame dimensions do not fit an image.
    pub fn render(&mut self, canvas: &HtmlCanvasElement) -> Result<(), JsValue> {
        // Validate the destination before running a frame, so a bad canvas
        // does not lose a frame and strand its APU samples.
        let context = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("canvas has no 2d context"))?
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|_| JsValue::from_str("canvas has no 2d context"))?;
        if usize::try_from(canvas.width())
            .map_err(|_| JsValue::from_str("canvas width too large"))?
            != ppu::WIDTH
            || usize::try_from(canvas.height())
                .map_err(|_| JsValue::from_str("canvas height too large"))?
                != ppu::HEIGHT
        {
            return Err(JsValue::from_str("canvas dimensions do not match frame"));
        }
        let frame = self
            .nes
            .run_frame()
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        if frame.width != ppu::WIDTH || frame.height != ppu::HEIGHT {
            return Err(JsValue::from_str("frame dimensions do not match canvas"));
        }
        let image = ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&to_rgba(&frame)),
            u32::try_from(frame.width).map_err(|_| JsValue::from_str("frame width too large"))?,
            u32::try_from(frame.height).map_err(|_| JsValue::from_str("frame height too large"))?,
        )?;
        context.put_image_data(&image, 0.0, 0.0)?;
        Ok(())
    }

    /// Drains the frame's mixed audio samples as mono i16, centred on
    /// zero. Call after [`Self::render`]. Web-only: the sample mix uses
    /// js-sys, which does not compile for host targets.
    #[cfg(target_arch = "wasm32")]
    #[must_use]
    pub fn audio_samples(&mut self) -> Int16Array {
        Int16Array::new_from_slice(&mix(&self.nes.bus.apu.take_samples(), &mut self.smooth))
    }

    /// Player 1 controller bits currently held, for tests and debugging.
    // wasm-bindgen only supports non-const exported functions.
    #[must_use]
    #[allow(clippy::missing_const_for_fn)]
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// Applies a `KeyboardEvent` `code` to player 1. Unknown codes are ignored.
    pub fn press(&mut self, code: &str, pressed: bool) {
        let Some(index) = code_index(code) else {
            return;
        };
        self.held[index] = pressed;
        self.buttons = KEY_CODES
            .iter()
            .zip(self.held.iter())
            .filter(|(_, held)| **held)
            .filter_map(|(&code, _)| key_bit(code))
            .fold(0, |mask, bit| mask | bit);
        self.nes.set_controller(0, Buttons(self.buttons));
    }

    /// Releases every held key, e.g. when the window loses focus.
    pub fn release_all(&mut self) {
        self.held.fill(false);
        self.buttons = 0;
        self.nes.set_controller(0, Buttons(0));
    }
}

/// Known `KeyboardEvent` codes, in `held` array order.
const KEY_CODES: [&str; 14] = [
    "ArrowUp",
    "KeyW",
    "ArrowDown",
    "KeyS",
    "ArrowLeft",
    "KeyA",
    "ArrowRight",
    "KeyD",
    "KeyZ",
    "Space",
    "KeyX",
    "Enter",
    "ShiftLeft",
    "ShiftRight",
];

impl Default for Emulator {
    fn default() -> Self {
        Self::new()
    }
}

fn code_index(code: &str) -> Option<usize> {
    KEY_CODES.iter().position(|&known| known == code)
}

/// Maps a `KeyboardEvent` `code` to a controller bit.
fn key_bit(code: &str) -> Option<u8> {
    Some(
        match code {
            "ArrowUp" | "KeyW" => Buttons::UP,
            "ArrowDown" | "KeyS" => Buttons::DOWN,
            "ArrowLeft" | "KeyA" => Buttons::LEFT,
            "ArrowRight" | "KeyD" => Buttons::RIGHT,
            "KeyZ" | "Space" => Buttons::A,
            "KeyX" => Buttons::B,
            "Enter" => Buttons::START,
            "ShiftLeft" | "ShiftRight" => Buttons::SELECT,
            _ => return None,
        }
        .0,
    )
}

/// Expands the `RGB24` framebuffer to RGBA for `ImageData`.
fn to_rgba(frame: &Frame) -> Vec<u8> {
    debug_assert_eq!(frame.rgb.len(), frame.width * frame.height * 3);
    let mut rgba = vec![0u8; frame.width * frame.height * 4];
    for (source, destination) in frame
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        destination[..3].copy_from_slice(source);
        destination[3] = 255;
    }
    rgba
}

/// Gentle one-pole lowpass coefficient for the mixer. Lower softens the harsh
/// step edges of raw channel levels at the cost of brightness; tune to taste.
const SMOOTH: f32 = 0.5;

/// Half of the unipolar mix scale: subtracting it centres the output on
/// zero, so JS playback (`sample / 32768`) spans -0.5..=0.5 instead of
/// 0.0..=1.0 with a +0.5 DC offset.
const HALF_SCALE: f32 = 16_384.0;

/// Simple linear mix of per-channel levels (hardware blends nonlinearly),
/// softened by a one-pole lowpass so sample-to-sample jumps do not click.
/// `smooth` is the filter's previous output, carried across calls by the
/// caller so the filter does not restart every frame.
// Used only by the wasm-only `audio_samples`; the host test below still covers it.
// Four levels of 15 scaled by 546 top out at 32_760 (16_376 centred); the
// DMC (0..=127) at 64 tops out at 8_128, and the total is clamped to the
// unipolar range before centring.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[allow(clippy::cast_possible_truncation)]
fn mix(levels: &[[u8; 5]], smooth: &mut f32) -> Vec<i16> {
    let mut out = Vec::with_capacity(levels.len());
    for levels in levels {
        // The first four levels sum to at most 60, so the f32 sum is exact.
        let raw = f32::mul_add(
            f32::from(levels[4]),
            64.0,
            levels[..4].iter().copied().map(f32::from).sum::<f32>() * 546.0,
        )
        .clamp(0.0, 32_767.0)
            - HALF_SCALE;
        *smooth = SMOOTH.mul_add(raw - *smooth, *smooth);
        out.push(*smooth as i16);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_keys_to_controller_bits() {
        assert_eq!(key_bit("ArrowUp"), Some(Buttons::UP.0));
        assert_eq!(key_bit("KeyW"), Some(Buttons::UP.0));
        assert_eq!(key_bit("KeyZ"), Some(Buttons::A.0));
        assert_eq!(key_bit("Space"), Some(Buttons::A.0));
        assert_eq!(key_bit("Enter"), Some(Buttons::START.0));
        assert_eq!(key_bit("ShiftRight"), Some(Buttons::SELECT.0));
        assert_eq!(key_bit("Tab"), None);
    }

    #[test]
    fn press_accumulates_and_releases() {
        let mut emulator = Emulator::new();
        emulator.press("KeyZ", true);
        emulator.press("ArrowRight", true);
        assert_eq!(emulator.buttons(), Buttons::A.0 | Buttons::RIGHT.0);
        emulator.press("KeyZ", false);
        assert_eq!(emulator.buttons(), Buttons::RIGHT.0);
    }

    #[test]
    fn aliased_keys_release_independently() {
        let mut emulator = Emulator::new();
        emulator.press("ArrowUp", true);
        emulator.press("KeyW", true);
        emulator.press("KeyW", false);
        assert_eq!(emulator.buttons(), Buttons::UP.0);
        emulator.press("ArrowUp", false);
        assert_eq!(emulator.buttons(), 0);
    }

    #[test]
    fn release_all_clears_held_keys() {
        let mut emulator = Emulator::new();
        emulator.press("ArrowUp", true);
        emulator.press("Space", true);
        emulator.release_all();
        assert_eq!(emulator.buttons(), 0);
    }

    #[test]
    fn unknown_keys_leave_state_unchanged() {
        let mut emulator = Emulator::new();
        emulator.press("KeyZ", true);
        emulator.press("Tab", true);
        assert_eq!(emulator.buttons, Buttons::A.0);
    }

    #[test]
    fn expands_rgb_to_rgba() {
        let frame = Frame {
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 4, 5, 6],
            hash: 0,
        };
        assert_eq!(to_rgba(&frame), vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn mix_centres_zero_and_smooths_steps() {
        let zero = [0, 0, 0, 0, 0];
        let full = [15, 15, 15, 15, 0];
        let mut smooth = -HALF_SCALE;
        let out = mix(&[zero; 32], &mut smooth);
        assert!(out.iter().all(|&s| s == -16_384)); // centred zero level
        let out = mix(&[full; 32], &mut smooth);
        assert_eq!(out[0], -4); // step is halved: midpoint of -16_384 and 16_376
        assert!(out[31] > 16_000); // converges toward the centred peak
        assert!(out.iter().all(|&s| (-16_384..=16_376).contains(&s)));
    }

    #[test]
    fn mix_carries_smooth_state_across_calls() {
        let full = [15, 15, 15, 15, 0];
        let mut smooth = -HALF_SCALE;
        assert_eq!(mix(&[full], &mut smooth), vec![-4]);
        // A restart would repeat -4; a carried state continues toward 16_376.
        assert_eq!(mix(&[full], &mut smooth), vec![8_186]);
    }

    #[test]
    fn mix_dmc_contributes_without_overflowing() {
        let mut smooth = -HALF_SCALE;
        let out = mix(&[[0, 0, 0, 0, 127]], &mut smooth);
        assert_eq!(out.len(), 1);
        // DMC alone (8_128, centred -8_256) moves up from the zero level
        // but stays below its own centred target, let alone the peak.
        assert!(out[0] > -16_384 && out[0] < -8_256);
    }
}
