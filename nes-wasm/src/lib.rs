#[cfg(target_arch = "wasm32")]
use js_sys::Int16Array;
use nes_core::Nes;
use nes_core::input::Buttons;
use nes_core::ppu::Frame;
use wasm_bindgen::prelude::*;
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

/// Emulator state exposed to the web shell: ROM loading, frame rendering,
/// and keyboard input. DOM scheduling lives in the shell, not here.
#[wasm_bindgen]
pub struct Emulator {
    nes: Nes,
    buttons: u8,
}

#[wasm_bindgen]
impl Emulator {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self {
            nes: Nes::new(),
            buttons: 0,
        }
    }

    /// Loads an iNES ROM (mappers 0 and 1).
    ///
    /// # Errors
    /// Returns a JS error string for an invalid header or unsupported mapper.
    pub fn load_rom(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.nes
            .load_rom(bytes)
            .map_err(|error| JsValue::from_str(&error.to_string()))
    }

    /// Runs one frame and blits it to the canvas. Call
    /// [`Self::audio_samples`] afterwards to drain the frame's audio.
    ///
    /// # Errors
    /// Returns a JS error when the frame fails, the canvas has no 2d context,
    /// or the frame dimensions do not fit an image.
    pub fn render(&mut self, canvas: &HtmlCanvasElement) -> Result<(), JsValue> {
        let frame = self
            .nes
            .run_frame()
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        let context = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("canvas has no 2d context"))?
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|_| JsValue::from_str("canvas has no 2d context"))?;
        let image = ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&to_rgba(&frame)),
            u32::try_from(frame.width).map_err(|_| JsValue::from_str("frame width too large"))?,
            u32::try_from(frame.height).map_err(|_| JsValue::from_str("frame height too large"))?,
        )?;
        context.put_image_data(&image, 0.0, 0.0)?;
        Ok(())
    }

    /// Drains the frame's mixed audio samples as mono i16 (unipolar
    /// amplitude). Call after [`Self::render`]. Web-only: the sample mix uses
    /// js-sys, which does not compile for host targets.
    #[cfg(target_arch = "wasm32")]
    #[must_use]
    pub fn audio_samples(&mut self) -> Int16Array {
        Int16Array::new_from_slice(&mix(&self.nes.bus.apu.take_samples()))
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
        if let Some(bit) = key_bit(code) {
            if pressed {
                self.buttons |= bit;
            } else {
                self.buttons &= !bit;
            }
            self.nes.set_controller(0, Buttons(self.buttons));
        }
    }
}

impl Default for Emulator {
    fn default() -> Self {
        Self::new()
    }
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

/// Simple unipolar linear mix of per-channel levels (hardware blends nonlinearly),
/// softened by a one-pole lowpass so sample-to-sample jumps do not click.
// Used only by the wasm-only `audio_samples`; the host test below still covers it.
// Four levels of 15 scaled by 546 top out at 32_760; the DMC (0..=127) at 64
// tops out at 8_128, and the total is clamped to the i16 range.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[allow(clippy::cast_possible_truncation)]
fn mix(levels: &[[u8; 5]]) -> Vec<i16> {
    let mut out = Vec::with_capacity(levels.len());
    let mut smooth = 0.0f32;
    for (index, levels) in levels.iter().enumerate() {
        // The first four levels sum to at most 60, so the f32 sum is exact.
        let raw = f32::mul_add(
            f32::from(levels[4]),
            64.0,
            levels[..4].iter().copied().map(f32::from).sum::<f32>() * 546.0,
        )
        .clamp(0.0, 32_767.0);
        // Seed the filter with the first sample so the stream starts cleanly.
        smooth = if index == 0 {
            raw
        } else {
            SMOOTH.mul_add(raw - smooth, smooth)
        };
        out.push(smooth as i16);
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
    fn mix_passes_the_first_sample_then_smooths_steps() {
        let zero = [0, 0, 0, 0, 0];
        let full = [15, 15, 15, 15, 0];
        let mut levels = vec![zero; 32];
        levels.extend(std::iter::repeat_n(full, 32));
        let out = mix(&levels);
        assert_eq!(out[0], 0); // first sample passes through untouched
        assert_eq!(out[31], 0); // still zero before the step
        assert_eq!(out[32], 16_380); // step is halved, not jumped: 0.5 * 32_760
        assert!(out[63] > 32_000); // converges toward full scale
        assert!(out.iter().all(|&s| (-32_768..=32_767).contains(&s)));
    }

    #[test]
    fn mix_dmc_contributes_without_overflowing() {
        let out = mix(&[[0, 0, 0, 0, 127]]);
        assert_eq!(out.len(), 1);
        assert!(out[0] > 0);
        // DMC alone at full scale is audible but below the four-channel peak.
        assert!(out[0] < 32_760);
    }
}
