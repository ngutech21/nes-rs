use nes_core::Nes;
use std::env;
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().collect();
    let rom = fs::read(&args[1])?;
    let count: usize = match args.get(2) {
        Some(value) => value.parse()?,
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
