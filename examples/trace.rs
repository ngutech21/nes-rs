use nes_core::Nes;
use std::env;
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    let Some(path) = args.get(1) else {
        eprintln!("usage: cargo run --example trace -- <rom.nes> [count]");
        return Ok(());
    };
    let rom = fs::read(path)?;
    let count: usize = match args.get(2) {
        Some(value) => value.to_str().ok_or("count must be UTF-8")?.parse()?,
        None => 100,
    };
    let mut nes = Nes::from_rom(&rom)?;
    nes.cpu.pc = 0xC000;
    for _ in 0..count {
        let pc = nes.cpu.pc;
        let opcode = nes.read_memory(pc);
        println!(
            "{:04X} {:02X} {:02X} {:02X} {:02X} {:02X} {:02X}",
            pc, opcode, nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp
        );
        nes.step()?;
    }
    Ok(())
}
