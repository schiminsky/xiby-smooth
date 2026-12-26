//! The SMBus of Intel chipsets, where the memory sticks are, through PawnIO and the signed module
//! SmbusI801.bin. Same protocol as OpenRGB's i2c_smbus_pawnio: input [address, read?, command,
//! kind, data…]. Ported from Xiby Shield (MIT), by the same author.
use crate::pawnio::{Module, Problem};
use smooth_lighting::ene::{self, Bus, Ene};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexA, ReleaseMutex, WaitForSingleObject};

const SMBUS_I801: &[u8] = include_bytes!("../modules/SmbusI801.bin");

const READ: u64 = 1;
const WRITE: u64 = 0;
const BYTE: u64 = 1;
const BYTE_DATA: u64 = 2;
const WORD_DATA: u64 = 3;
const BLOCK: u64 = 5;

pub struct Smbus {
    m: Module,
    /// The mutex every lighting and sensor program takes before touching the SMBus.
    lock: HANDLE,
}

impl Smbus {
    pub fn open() -> Result<Self, Problem> {
        let m = Module::open(SMBUS_I801)?;
        let lock = unsafe { CreateMutexA(std::ptr::null(), 0, c"Global\\Access_SMBUS.HTP.Method".as_ptr() as *const u8) };
        Ok(Smbus { m, lock })
    }

    /// `data` as Linux's i2c_smbus_data: a byte, a word, or a block with its length first.
    fn xfer(&self, address: u8, read: bool, command: u8, kind: u64, data: &mut [u8; 40]) -> bool {
        let mut input = [0u64; 9];
        input[0] = address as u64;
        input[1] = if read { READ } else { WRITE };
        input[2] = command as u64;
        input[3] = kind;
        for (i, part) in data.chunks(8).enumerate() {
            input[4 + i] = u64::from_le_bytes(part.try_into().unwrap_or_default());
        }
        let mut output = [0u64; 5];
        let held = !self.lock.is_null() && {
            let r = unsafe { WaitForSingleObject(self.lock, 2000) };
            r == WAIT_OBJECT_0 || r == WAIT_ABANDONED
        };
        let r = self.m.run(c"ioctl_smbus_xfer", &input, &mut output);
        if held {
            unsafe { ReleaseMutex(self.lock) };
        }
        if r.is_none() {
            return false;
        }
        if read {
            for (i, v) in output.iter().enumerate() {
                data[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        true
    }

    /// A byte with no command: whether anything answers at an address.
    pub fn read_byte(&self, address: u8) -> Option<u8> {
        let mut d = [0u8; 40];
        self.xfer(address, true, 0, BYTE, &mut d).then_some(d[0])
    }
}

impl Bus for Smbus {
    fn read_byte_data(&self, dev: u8, command: u8) -> Option<u8> {
        let mut d = [0u8; 40];
        self.xfer(dev, true, command, BYTE_DATA, &mut d).then_some(d[0])
    }
    fn write_byte_data(&self, dev: u8, command: u8, value: u8) -> bool {
        let mut d = [0u8; 40];
        d[0] = value;
        self.xfer(dev, false, command, BYTE_DATA, &mut d)
    }
    fn write_word(&self, dev: u8, command: u8, value: u16) -> bool {
        let mut d = [0u8; 40];
        d[..2].copy_from_slice(&value.to_le_bytes());
        self.xfer(dev, false, command, WORD_DATA, &mut d)
    }
    fn write_block(&self, dev: u8, command: u8, data: &[u8]) -> bool {
        let n = data.len().min(32);
        let mut d = [0u8; 40];
        d[0] = n as u8;
        d[1..1 + n].copy_from_slice(&data[..n]);
        self.xfer(dev, false, command, BLOCK, &mut d)
    }
}

impl Drop for Smbus {
    fn drop(&mut self) {
        if !self.lock.is_null() {
            unsafe { CloseHandle(self.lock) };
        }
    }
}

/// Where the memory's ENE chips may sit (OpenRGB's list).
pub const MEMORY: [u8; 16] = [0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x4F, 0x66, 0x67, 0x39, 0x3A, 0x3B, 0x3C, 0x3D];

/// After power-on every ENE stick answers at 0x77. As OpenRGB: each one still there is sent to
/// the next free address of the list.
fn remap(bus: &Smbus) {
    let mut at = 0usize;
    for slot in 0..8u8 {
        if bus.read_byte(0x77).is_none() {
            break;
        }
        while at < MEMORY.len() && bus.read_byte(MEMORY[at]).is_some() {
            at += 1;
        }
        if at >= MEMORY.len() {
            break;
        }
        ene::write(bus, 0x77, ene::REG_SLOT_INDEX, slot);
        ene::write(bus, 0x77, ene::REG_I2C_ADDRESS, MEMORY[at] << 1);
        at += 1;
    }
}

/// The memory sticks with lights, in the order of their addresses.
pub struct Memory {
    bus: Smbus,
    pub sticks: Vec<Ene>,
}

impl Memory {
    pub fn open() -> Result<Memory, Problem> {
        let bus = Smbus::open()?;
        remap(&bus);
        let mut sticks: Vec<Ene> = MEMORY.iter().filter_map(|a| Ene::open(&bus, *a)).filter(|e| e.leds > 0).collect();
        sticks.sort_by_key(|e| e.dev);
        Ok(Memory { bus, sticks })
    }
    /// `stick` counts from 1.
    pub fn apply(&self, stick: usize, mode: u8, colour: [u8; 3], speed: u8, save: bool) -> Result<(), String> {
        let chip = self.sticks.get(stick.wrapping_sub(1)).ok_or("no such memory stick")?;
        chip.apply(&self.bus, mode, colour, speed, save)
    }
}
