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

    /// Loads an iNES ROM (mapper 0 only).
    ///
    /// # Errors
    /// Returns a JS error string for an invalid header or unsupported mapper.
    pub fn load_rom(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.nes
            .load_rom(bytes)
            .map_err(|error| JsValue::from_str(&error.to_string()))
    }

    /// Runs one frame and blits it to the canvas.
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

    /// Player 1 controller bits currently held, for tests and debugging.
    #[must_use]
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
            "KeyZ" => Buttons::A,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_keys_to_controller_bits() {
        assert_eq!(key_bit("ArrowUp"), Some(Buttons::UP.0));
        assert_eq!(key_bit("KeyW"), Some(Buttons::UP.0));
        assert_eq!(key_bit("KeyZ"), Some(Buttons::A.0));
        assert_eq!(key_bit("Enter"), Some(Buttons::START.0));
        assert_eq!(key_bit("ShiftRight"), Some(Buttons::SELECT.0));
        assert_eq!(key_bit("Space"), None);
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
        emulator.press("Space", true);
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
}
