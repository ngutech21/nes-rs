use nes_core::Nes;
use std::env;
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    let Some(path) = args.get(1) else {
        eprintln!("usage: cargo run --example debug_rom -- <rom.nes>");
        return Ok(());
    };
    let rom = fs::read(path)?;
    let mut nes = Nes::from_rom(&rom)?;
    let mut previous = 0;
    for instruction in 0..2_000_000 {
        let pc = nes.cpu.pc;
        if pc == 0x03A0 {
            let opcode = nes.read_memory(pc);
            println!(
                "slot at {instruction}: prev={previous:04X} before A={:02X} X={:02X} Y={:02X} P={:02X} S={:02X} op={:02X}",
                nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp, opcode
            );
            nes.step()?;
            println!(
                "  after A={:02X} X={:02X} Y={:02X} P={:02X} S={:02X} pc={:04X}",
                nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp, nes.cpu.pc
            );
            if instruction > 0 && nes.read_memory(0x6000) != 0x80 {
                break;
            }
        }
        previous = pc;
        nes.step()?;
        if nes.read_memory(0x6000) != 0x80 && nes.read_memory(0x6001) == 0xDE {
            break;
        }
    }
    Ok(())
}
