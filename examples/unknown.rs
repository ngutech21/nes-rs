use nes_core::Nes;
use std::env;
use std::error::Error;
use std::fs;

// The opcode table is intentionally kept as one exhaustive match.
#[allow(clippy::too_many_lines)]
const fn official(opcode: u8) -> bool {
    matches!(
        opcode,
        0x00 | 0x01
            | 0x05
            | 0x06
            | 0x08
            | 0x09
            | 0x0A
            | 0x0D
            | 0x0E
            | 0x10
            | 0x11
            | 0x15
            | 0x16
            | 0x18
            | 0x19
            | 0x1D
            | 0x1E
            | 0x20
            | 0x21
            | 0x24
            | 0x25
            | 0x26
            | 0x28
            | 0x29
            | 0x2A
            | 0x2C
            | 0x2D
            | 0x2E
            | 0x30
            | 0x31
            | 0x35
            | 0x36
            | 0x38
            | 0x39
            | 0x3D
            | 0x3E
            | 0x40
            | 0x41
            | 0x45
            | 0x46
            | 0x48
            | 0x49
            | 0x4A
            | 0x4C
            | 0x4D
            | 0x4E
            | 0x50
            | 0x51
            | 0x55
            | 0x56
            | 0x58
            | 0x59
            | 0x5D
            | 0x5E
            | 0x60
            | 0x61
            | 0x65
            | 0x66
            | 0x68
            | 0x69
            | 0x6A
            | 0x6C
            | 0x6D
            | 0x6E
            | 0x70
            | 0x71
            | 0x75
            | 0x76
            | 0x78
            | 0x79
            | 0x7D
            | 0x7E
            | 0x81
            | 0x84
            | 0x85
            | 0x86
            | 0x88
            | 0x8A
            | 0x8C
            | 0x8D
            | 0x8E
            | 0x90
            | 0x91
            | 0x94
            | 0x95
            | 0x96
            | 0x98
            | 0x99
            | 0x9A
            | 0x9D
            | 0xA0
            | 0xA1
            | 0xA2
            | 0xA4
            | 0xA5
            | 0xA6
            | 0xA8
            | 0xA9
            | 0xAA
            | 0xAC
            | 0xAD
            | 0xAE
            | 0xB0
            | 0xB1
            | 0xB4
            | 0xB5
            | 0xB6
            | 0xB8
            | 0xB9
            | 0xBA
            | 0xBC
            | 0xBD
            | 0xBE
            | 0xC0
            | 0xC1
            | 0xC4
            | 0xC5
            | 0xC6
            | 0xC8
            | 0xC9
            | 0xCA
            | 0xCC
            | 0xCD
            | 0xCE
            | 0xD0
            | 0xD1
            | 0xD5
            | 0xD6
            | 0xD8
            | 0xD9
            | 0xDD
            | 0xDE
            | 0xE0
            | 0xE1
            | 0xE4
            | 0xE5
            | 0xE6
            | 0xE8
            | 0xE9
            | 0xEA
            | 0xEC
            | 0xED
            | 0xEE
            | 0xF0
            | 0xF1
            | 0xF5
            | 0xF6
            | 0xF8
            | 0xF9
            | 0xFD
            | 0xFE
    ) || matches!(
        opcode,
        0x04 | 0x0C
            | 0x14
            | 0x1A
            | 0x1C
            | 0x34
            | 0x3A
            | 0x3C
            | 0x44
            | 0x54
            | 0x5A
            | 0x5C
            | 0x64
            | 0x74
            | 0x7A
            | 0x7C
            | 0x80
            | 0x82
            | 0x89
            | 0xC2
            | 0xD4
            | 0xDA
            | 0xDC
            | 0xE2
            | 0xF4
            | 0xFA
            | 0xFC
    ) || matches!(
        opcode,
        // RMW+ALU, LAX, SAX, EB (SBC immediate), and ANC/ALR/AXS
        0x03 | 0x07
            | 0x0B
            | 0x0F
            | 0x13
            | 0x17
            | 0x1B
            | 0x1F
            | 0x23
            | 0x27
            | 0x2B
            | 0x2F
            | 0x33
            | 0x37
            | 0x3B
            | 0x3F
            | 0x43
            | 0x47
            | 0x4B
            | 0x4F
            | 0x53
            | 0x57
            | 0x5B
            | 0x5F
            | 0x63
            | 0x67
            | 0x6F
            | 0x73
            | 0x77
            | 0x7B
            | 0x7F
            | 0x83
            | 0x87
            | 0x8F
            | 0x97
            | 0xA3
            | 0xA7
            | 0xAB
            | 0xAF
            | 0xB3
            | 0xB7
            | 0xBF
            | 0xC3
            | 0xC7
            | 0xCB
            | 0xCF
            | 0xD3
            | 0xD7
            | 0xDB
            | 0xDF
            | 0xE3
            | 0xE7
            | 0xEB
            | 0xEF
            | 0xF3
            | 0xF7
            | 0xFB
            | 0xFF
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<std::ffi::OsString> = env::args_os().collect();
    let Some(path) = args.get(1) else {
        eprintln!("usage: cargo run --example unknown -- <rom.nes>");
        return Ok(());
    };
    let rom = fs::read(path)?;
    let mut nes = Nes::from_rom(&rom)?;
    for instruction in 0..2_000_000 {
        let pc = nes.cpu.pc;
        let opcode = nes.read_memory(pc);
        if !official(opcode) {
            println!(
                "undocumented at {instruction}: pc={pc:04X} op={opcode:02X} A={:02X} X={:02X} Y={:02X} P={:02X} S={:02X}",
                nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.status, nes.cpu.sp
            );
            return Ok(());
        }
        nes.step()?;
        if nes.read_memory(0x6000) != 0x80 && nes.read_memory(0x6001) == 0xDE {
            break;
        }
    }
    println!("no undocumented opcode executed");
    Ok(())
}
