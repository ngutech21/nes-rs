use nes_rs::Nes;
use std::env;
use std::fs;

fn main() -> Result<(), nes_rs::cpu::CpuError> {
    let args: Vec<String> = env::args().collect();
    let rom = fs::read(&args[1]).expect("read ROM");
    let count: usize = args.get(2).map(|v| v.parse().unwrap()).unwrap_or(100);
    let mut nes = Nes::from_rom(&rom).expect("load ROM");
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
