//! The ENE LED chip (as ASUS Aura uses) on memory sticks and graphics cards. Same protocol as
//! OpenRGB's ENESMBusController: the 16-bit register goes, bytes swapped, as a word to command
//! 0x00; values come out at 0x81, go in at 0x01, and blocks at 0x03.

/// A bus the chip sits on: the memory's SMBus or the graphics card's I2C.
pub trait Bus {
    fn read_byte_data(&self, dev: u8, command: u8) -> Option<u8>;
    fn write_byte_data(&self, dev: u8, command: u8, value: u8) -> bool;
    fn write_word(&self, dev: u8, command: u8, value: u16) -> bool;
    fn write_block(&self, dev: u8, command: u8, data: &[u8]) -> bool;
}

pub const REG_DEVICE_NAME: u16 = 0x1000;
pub const REG_CONFIG_TABLE: u16 = 0x1C00;
const REG_COLOURS_V1: u16 = 0x8010;
const REG_DIRECT: u16 = 0x8020;
const REG_MODE: u16 = 0x8021;
const REG_SPEED: u16 = 0x8022;
const REG_APPLY: u16 = 0x80A0;
pub const REG_SLOT_INDEX: u16 = 0x80F8;
pub const REG_I2C_ADDRESS: u16 = 0x80F9;
const REG_COLOURS_V2: u16 = 0x8160;
const APPLY: u8 = 0x01;
const SAVE: u8 = 0xAA;
const BLOCK: usize = 30;

pub fn read(bus: &impl Bus, dev: u8, reg: u16) -> Option<u8> {
    bus.write_word(dev, 0x00, reg.swap_bytes()).then(|| bus.read_byte_data(dev, 0x81))?
}
pub fn write(bus: &impl Bus, dev: u8, reg: u16, value: u8) -> bool {
    bus.write_word(dev, 0x00, reg.swap_bytes()) && bus.write_byte_data(dev, 0x01, value)
}
fn write_block(bus: &impl Bus, dev: u8, reg: u16, data: &[u8]) -> bool {
    // OpenRGB's fallback when a block is refused: one byte at a time.
    bus.write_word(dev, 0x00, reg.swap_bytes()) && (bus.write_block(dev, 0x03, data) || data.iter().all(|b| bus.write_byte_data(dev, 0x01, *b)))
}

/// OpenRGB's test: registers 0xA0–0xAF of an ENE chip read 0–15.
pub fn looks_like_ene(bus: &impl Bus, dev: u8) -> bool {
    (0xA0u8..0xB0).all(|i| bus.read_byte_data(dev, i) == Some(i - 0xA0))
}

/// Versions with the colours at the second address, from OpenRGB's table.
const V2: [&str; 11] = [
    "AUDA0-E6K5-0101",
    "AUMA0-E6K5-0104",
    "AUMA0-E6K5-0105",
    "AUMA0-E6K5-0106",
    "AUMA0-E6K5-0107",
    "AUMA0-E6K5-1110",
    "AUMA0-E6K5-1111",
    "AUMA0-E6K5-1107",
    "AUMA0-E6K5-0008",
    "AUMA0-E6K5-1113",
    "AUMA0-E6K5-1114",
];

/// One ENE chip at an address of a bus.
pub struct Ene {
    pub dev: u8,
    pub version: String,
    pub leds: usize,
    colours: u16,
}

impl Ene {
    pub fn open(bus: &impl Bus, dev: u8) -> Option<Ene> {
        if !looks_like_ene(bus, dev) {
            return None;
        }
        let name: Vec<u8> = (0..16).map(|i| read(bus, dev, REG_DEVICE_NAME + i).unwrap_or(0)).collect();
        let version = String::from_utf8_lossy(&name).trim_end_matches('\0').to_string();
        // OpenRGB leaves Micron's alone as well.
        if version.starts_with("Micron") {
            return None;
        }
        let config: Vec<u8> = (0..4).map(|i| read(bus, dev, REG_CONFIG_TABLE + i).unwrap_or(0)).collect();
        let v2 = V2.contains(&version.as_str());
        // The newer ones count their LEDs in the fourth byte.
        let fourth = v2 && version != "AUDA0-E6K5-0101" && !["AUMA0-E6K5-0104", "AUMA0-E6K5-0105", "AUMA0-E6K5-0106"].contains(&version.as_str());
        let leds = config[if fourth { 3 } else { 2 }] as usize;
        Some(Ene { dev, version, leds, colours: if v2 { REG_COLOURS_V2 } else { REG_COLOURS_V1 } })
    }

    /// OpenRGB's order: direct off, mode, speed, colours, apply; `save` keeps it in the chip.
    /// `speed` 0–100 (100 the fastest); the chip counts 4 (slow) to 0 (fast).
    pub fn apply(&self, bus: &impl Bus, mode: u8, [r, g, b]: [u8; 3], speed: u8, save: bool) -> Result<(), String> {
        let d = self.dev;
        let n = self.leds.clamp(1, 40);
        // The chip takes red, blue, green.
        let colours: Vec<u8> = (0..n).flat_map(|_| [r, b, g]).collect();
        let pace = chip_speed(speed);
        let mut ok = write(bus, d, REG_DIRECT, 0) && write(bus, d, REG_APPLY, APPLY) && write(bus, d, REG_MODE, mode) && write(bus, d, REG_SPEED, pace) && write(bus, d, REG_APPLY, APPLY);
        for (i, part) in colours.chunks(BLOCK).enumerate() {
            ok = ok && write_block(bus, d, self.colours + (i * BLOCK) as u16, part);
        }
        if !(ok && write(bus, d, REG_APPLY, APPLY)) {
            return Err("the LED chip refused".into());
        }
        if save {
            write(bus, d, REG_APPLY, SAVE);
        }
        Ok(())
    }
}

/// 0–100, 100 the fastest, as the chip counts: 4 (slow) to 0 (fast).
pub fn chip_speed(speed: u8) -> u8 {
    4 - ((speed.min(100) as u16 * 4 + 50) / 100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A pretend chip: answers the identity test, keeps what is written to its registers.
    #[derive(Default)]
    struct Fake {
        pointer: RefCell<u16>,
        regs: RefCell<HashMap<u16, u8>>,
        blocks: RefCell<Vec<(u16, Vec<u8>)>>,
    }
    impl Bus for Fake {
        fn read_byte_data(&self, _: u8, c: u8) -> Option<u8> {
            match c {
                0xA0..=0xAF => Some(c - 0xA0),
                0x81 => self.regs.borrow().get(&self.pointer.borrow()).copied().or(Some(0)),
                _ => None,
            }
        }
        fn write_byte_data(&self, _: u8, c: u8, v: u8) -> bool {
            if c == 0x01 {
                self.regs.borrow_mut().insert(*self.pointer.borrow(), v);
            }
            true
        }
        fn write_word(&self, _: u8, _: u8, v: u16) -> bool {
            *self.pointer.borrow_mut() = v.swap_bytes();
            true
        }
        fn write_block(&self, _: u8, _: u8, d: &[u8]) -> bool {
            self.blocks.borrow_mut().push((*self.pointer.borrow(), d.to_vec()));
            true
        }
    }

    #[test]
    fn a_chip_takes_mode_speed_and_colours() {
        let bus = Fake::default();
        for (i, b) in b"AUMA0-E6K5-0107".iter().enumerate() {
            bus.regs.borrow_mut().insert(REG_DEVICE_NAME + i as u16, *b);
        }
        bus.regs.borrow_mut().insert(REG_CONFIG_TABLE + 3, 8);
        let chip = Ene::open(&bus, 0x70).unwrap();
        assert_eq!((chip.leds, chip.colours), (8, REG_COLOURS_V2));
        chip.apply(&bus, 5, [10, 20, 30], 100, false).unwrap();
        assert_eq!(bus.regs.borrow()[&REG_MODE], 5);
        assert_eq!(bus.regs.borrow()[&REG_SPEED], 0);
        let blocks = bus.blocks.borrow();
        assert_eq!(blocks[0].0, REG_COLOURS_V2);
        assert_eq!(&blocks[0].1[..3], &[10, 30, 20]);
        assert_eq!(blocks.iter().map(|b| b.1.len()).sum::<usize>(), 24);
        assert_ne!(bus.regs.borrow()[&REG_APPLY], SAVE);
    }
    #[test]
    fn speeds() {
        assert_eq!([chip_speed(0), chip_speed(50), chip_speed(100)], [4, 2, 0]);
    }
}
