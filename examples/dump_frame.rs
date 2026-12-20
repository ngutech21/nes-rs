use nes_core::Nes;
use std::env;
use std::fs;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    if args.len() < 3 || args.len() > 4 {
        eprintln!("usage: dump_frame <rom.nes> <out.ppm> [frames]");
        return ExitCode::from(2);
    }
    let frames = match args.get(3).and_then(|value| value.to_str()).map(str::parse) {
        Some(Ok(value)) => value,
        Some(Err(_)) => {
            eprintln!("frames must be a non-negative integer");
            return ExitCode::from(2);
        }
        None => 60,
    };
    let data = match fs::read(&args[1]) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("could not read {}: {error}", args[1].to_string_lossy());
            return ExitCode::FAILURE;
        }
    };
    let mut nes = match Nes::from_rom(&data) {
        Ok(nes) => nes,
        Err(error) => {
            eprintln!("could not load ROM: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut frame = None;
    for _ in 0..frames {
        match nes.run_frame() {
            Ok(value) => frame = Some(value),
            Err(error) => {
                eprintln!("could not run frame: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(frame) = frame else {
        eprintln!("no frames run");
        return ExitCode::FAILURE;
    };
    let mut ppm = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
    ppm.extend_from_slice(nes.framebuffer());
    if let Err(error) = fs::write(&args[2], ppm) {
        eprintln!("could not write {}: {error}", args[2].to_string_lossy());
        return ExitCode::FAILURE;
    }
    println!(
        "wrote {} after {} frames",
        args[2].to_string_lossy(),
        frames
    );
    ExitCode::SUCCESS
}
