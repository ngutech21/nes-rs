use nes_core::Nes;
use std::env;
use std::fs;

fn main() -> Result<(), nes_core::cpu::CpuError> {
    let args: Vec<String> = env::args().collect();
    if args.len() != 2 {
        eprintln!("usage: cargo run --example test_rom -- <rom.nes>");
        return Ok(());
    }
    let rom = fs::read(&args[1]).expect("read ROM");
    let mut nes = Nes::from_rom(&rom).expect("load ROM");
    for instruction in 0..10_000_000 {
        if instruction % 1000 == 0 {
            let status = nes.read_memory(0x6000);
            let signature = [
                nes.read_memory(0x6001),
                nes.read_memory(0x6002),
                nes.read_memory(0x6003),
            ];
            if signature == [0xDE, 0xB0, 0x61] && status != 0x80 {
                let mut text = Vec::new();
                for addr in 0x6004..=0x7FFF {
                    let byte = nes.read_memory(addr);
                    if byte == 0 {
                        break;
                    }
                    text.push(byte);
                }
                let checksum = [
                    nes.read_memory(0x12),
                    nes.read_memory(0x13),
                    nes.read_memory(0x14),
                    nes.read_memory(0x15),
                ];
                println!(
                    "instruction {instruction}: status={status:02X} text={} checksum={:02X}{:02X}{:02X}{:02X}",
                    String::from_utf8_lossy(&text),
                    checksum[3],
                    checksum[2],
                    checksum[1],
                    checksum[0]
                );
                if status == 0 {
                    return Ok(());
                }
                std::process::exit(1);
            }
        }
        nes.step()?;
    }
    let pc = nes.cpu.pc;
    let status = nes.read_memory(0x6000);
    let signature = [
        nes.read_memory(0x6001),
        nes.read_memory(0x6002),
        nes.read_memory(0x6003),
    ];
    let checksum = [
        nes.read_memory(0x12),
        nes.read_memory(0x13),
        nes.read_memory(0x14),
        nes.read_memory(0x15),
    ];
    println!(
        "timeout: pc={pc:04X} status={status:02X} signature={:02X} {:02X} {:02X} checksum={:02X}{:02X}{:02X}{:02X}",
        signature[0],
        signature[1],
        signature[2],
        checksum[3],
        checksum[2],
        checksum[1],
        checksum[0]
    );
    std::process::exit(2)
}
