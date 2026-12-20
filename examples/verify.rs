use nes_core::Nes;
use std::env;
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    if args.len() != 2 {
        eprintln!("usage: cargo run --example verify -- <rom.nes>");
        return Ok(());
    }
    let rom = fs::read(&args[1])?;
    let mut nes = Nes::from_rom(&rom)?;
    // nestest's automated mode starts at C000 rather than its reset vector.
    nes.cpu.pc = 0xC000;
    for instruction in 0..30_000 {
        if instruction % 1000 == 0 {
            println!(
                "instruction {instruction}: pc={:04X} a={:02X} x={:02X} y={:02X} p={:02X} sp={:02X}",
                nes.cpu.pc, nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp
            );
        }
        nes.step()?;
    }
    let result02 = nes.read_memory(2);
    let result03 = nes.read_memory(3);
    println!(
        "final: pc={:04X} result02={:02X} result03={:02X} cycles={}",
        nes.cpu.pc, result02, result03, nes.cpu.cycles
    );
    Ok(())
}
