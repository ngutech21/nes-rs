use nes_core::Nes;
use std::env;
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    let Some(path) = args.get(1) else {
        eprintln!("usage: cargo run --example interrupts -- <rom.nes>");
        return Ok(());
    };
    let rom = fs::read(path)?;
    let mut nes = Nes::from_rom(&rom)?;
    let Some(prg) = rom.get(16..).filter(|prg| prg.len() >= 6) else {
        eprintln!("ROM too short for interrupt vectors");
        return Ok(());
    };
    let nmi = u16::from_le_bytes([prg[prg.len() - 6], prg[prg.len() - 5]]);
    let irq = u16::from_le_bytes([prg[prg.len() - 2], prg[prg.len() - 1]]);
    println!("vectors nmi={nmi:04X} irq={irq:04X}");
    let mut slots = 0;
    for instruction in 0..500_000 {
        let pc = nes.cpu.pc;
        if pc == nmi || pc == irq {
            println!(
                "interrupt at {instruction}: pc={pc:04X} A={:02X} X={:02X} Y={:02X} P={:02X} S={:02X}",
                nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp
            );
        }
        if pc == 0x03A0 {
            slots += 1;
            if slots <= 3 || slots % 100 == 0 {
                let opcode = nes.read_memory(pc);
                println!(
                    "slot {slots} at {instruction}: A={:02X} X={:02X} Y={:02X} P={:02X} S={:02X} op={:02X}",
                    nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp, opcode
                );
            }
        }
        nes.step()?;
        if nes.read_memory(0x6000) != 0x80 && nes.read_memory(0x6001) == 0xDE {
            break;
        }
    }
    Ok(())
}
