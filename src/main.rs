#![cfg_attr(test, allow(clippy::unwrap_used))]

use nes_core::Nes;
use std::env;
use std::fs;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    if args.len() < 2 || args.len() > 3 {
        eprintln!("usage: nes-rs <rom.nes> [frames]");
        return ExitCode::from(2);
    }
    let data = match fs::read(&args[1]) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("could not read {}: {error}", args[1].to_string_lossy());
            return ExitCode::FAILURE;
        }
    };
    let frames = if args.len() == 3 {
        if let Some(value) = args[2]
            .to_str()
            .and_then(|value| value.parse::<usize>().ok())
        {
            value
        } else {
            eprintln!("frames must be a non-negative integer");
            return ExitCode::from(2);
        }
    } else {
        1
    };
    let mut nes = match Nes::from_rom(&data) {
        Ok(nes) => nes,
        Err(error) => {
            eprintln!("could not load ROM: {error}");
            return ExitCode::FAILURE;
        }
    };
    for index in 0..frames {
        let frame = match nes.run_frame() {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("could not run frame {index}: {error}");
                return ExitCode::FAILURE;
            }
        };
        println!(
            "frame {index}: {}x{} hash={:016x}",
            frame.width, frame.height, frame.hash
        );
    }
    ExitCode::SUCCESS
}
