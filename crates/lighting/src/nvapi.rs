//! The I2C bus of an NVIDIA graphics card through NvAPI, as OpenRGB's i2c_smbus_nvapi. The LED
//! chip of ASUS cards sits at 0x67 on port 1. No administrator needed.
use crate::ene::{Bus, Ene};
use std::ffi::c_void;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

pub const ENE_ADDRESS: u8 = 0x67;

#[repr(C)]
struct I2cInfoV3 {
    version: u32,
    display_mask: u32,
    is_ddc_port: u8,
    i2c_dev_address: u8,
    i2c_reg_address: *mut u8,
    reg_addr_size: u32,
    data: *mut u8,
    size: u32,
    i2c_speed: u32,
    i2c_speed_khz: u32,
    port_id: u8,
    is_port_id_set: u32,
}

type Handle = *mut c_void;
type FnQuery = unsafe extern "C" fn(u32) -> *const c_void;
type FnInit = unsafe extern "C" fn() -> i32;
type FnEnum = unsafe extern "C" fn(*mut [Handle; 64], *mut u32) -> i32;
type FnI2c = unsafe extern "C" fn(Handle, *mut I2cInfoV3, *mut u32) -> i32;

pub struct GpuI2c {
    gpu: Handle,
    write: FnI2c,
    read: FnI2c,
}
// Used by one thread at a time.
unsafe impl Send for GpuI2c {}

impl GpuI2c {
    pub fn open() -> Option<Self> {
        unsafe {
            let name: Vec<u16> = "nvapi64.dll".encode_utf16().chain([0]).collect();
            let dll = LoadLibraryW(name.as_ptr());
            if dll.is_null() {
                return None;
            }
            let query: FnQuery = std::mem::transmute(GetProcAddress(dll, c"nvapi_QueryInterface".as_ptr() as *const u8)?);
            let get = |id: u32| {
                let p = query(id);
                (!p.is_null()).then_some(p)
            };
            let init: FnInit = std::mem::transmute(get(0x0150E828)?);
            let list: FnEnum = std::mem::transmute(get(0xE5AC921F)?);
            let write: FnI2c = std::mem::transmute(get(0x283AC65A)?);
            let read: FnI2c = std::mem::transmute(get(0x4D7B0709)?);
            if init() != 0 {
                return None;
            }
            let mut gpus: [Handle; 64] = [std::ptr::null_mut(); 64];
            let mut n = 0u32;
            if list(&mut gpus, &mut n) != 0 || n == 0 {
                return None;
            }
            Some(GpuI2c { gpu: gpus[0], write, read })
        }
    }
    fn xfer(&self, write: bool, dev: u8, command: u8, data: &mut [u8]) -> bool {
        let mut reg = command;
        let mut info = I2cInfoV3 {
            version: std::mem::size_of::<I2cInfoV3>() as u32 | (3 << 16),
            display_mask: 0,
            is_ddc_port: 0,
            i2c_dev_address: dev << 1,
            i2c_reg_address: &mut reg,
            reg_addr_size: 1,
            data: data.as_mut_ptr(),
            size: data.len() as u32,
            i2c_speed: 0xFFFF,
            i2c_speed_khz: 0,
            port_id: 1,
            is_port_id_set: 1,
        };
        let mut unknown = 0u32;
        unsafe { (if write { self.write } else { self.read })(self.gpu, &mut info, &mut unknown) == 0 }
    }
}

impl Bus for GpuI2c {
    fn read_byte_data(&self, dev: u8, command: u8) -> Option<u8> {
        let mut b = [0u8];
        self.xfer(false, dev, command, &mut b).then_some(b[0])
    }
    fn write_byte_data(&self, dev: u8, command: u8, value: u8) -> bool {
        self.xfer(true, dev, command, &mut [value])
    }
    fn write_word(&self, dev: u8, command: u8, value: u16) -> bool {
        self.xfer(true, dev, command, &mut value.to_le_bytes())
    }
    fn write_block(&self, dev: u8, command: u8, data: &[u8]) -> bool {
        // An SMBus block starts with its length.
        let mut buf = Vec::with_capacity(data.len() + 1);
        buf.push(data.len() as u8);
        buf.extend_from_slice(data);
        self.xfer(true, dev, command, &mut buf)
    }
}

/// A graphics card ready for colours.
pub struct GpuLeds {
    pub bus: GpuI2c,
    pub chip: Ene,
}
impl GpuLeds {
    pub fn open() -> Option<Self> {
        let bus = GpuI2c::open()?;
        let chip = Ene::open(&bus, ENE_ADDRESS)?;
        Some(GpuLeds { bus, chip })
    }
}
