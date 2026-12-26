//! The PawnIO driver: loads signed modules and runs their functions. Needs an administrator.
//! Ported from Xiby Shield (MIT), by the same author.
use std::ffi::{c_void, CStr};
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask};

type Handle = *mut c_void;
type FnOpen = unsafe extern "system" fn(*mut Handle) -> i32;
type FnLoad = unsafe extern "system" fn(Handle, *const u8, usize) -> i32;
type FnExec = unsafe extern "system" fn(Handle, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type FnClose = unsafe extern "system" fn(Handle) -> i32;

/// Why there are no numbers; the shell turns these into words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    /// The driver is not installed.
    Missing,
    /// It would not open: not running as administrator.
    Denied,
    /// The module was refused, or the processor answers nothing: not an Intel one.
    Unsupported,
}
impl Problem {
    pub fn code(self) -> &'static str {
        match self {
            Problem::Missing => "pawnio-missing",
            Problem::Denied => "pawnio-denied",
            Problem::Unsupported => "cpu-unsupported",
        }
    }
}

struct Lib {
    open: FnOpen,
    load: FnLoad,
    exec: FnExec,
    close: FnClose,
}

fn lib() -> Result<&'static Lib, Problem> {
    static LIB: OnceLock<Result<Lib, Problem>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let path: Vec<u16> = r"C:\Program Files\PawnIO\PawnIOLib.dll".encode_utf16().chain([0]).collect();
        let dll = LoadLibraryW(path.as_ptr());
        if dll.is_null() {
            return Err(Problem::Missing);
        }
        let f = |name: &[u8]| GetProcAddress(dll, name.as_ptr());
        match (f(b"pawnio_open\0"), f(b"pawnio_load\0"), f(b"pawnio_execute\0"), f(b"pawnio_close\0")) {
            (Some(o), Some(l), Some(e), Some(c)) => Ok(Lib {
                open: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnOpen>(o),
                load: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnLoad>(l),
                exec: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnExec>(e),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnClose>(c),
            }),
            _ => Err(Problem::Missing),
        }
    })
    .as_ref()
    .map_err(|e| *e)
}

/// One module loaded in the driver; each has a handle of its own.
pub struct Module {
    h: Handle,
}

impl Module {
    pub fn open(blob: &[u8]) -> Result<Self, Problem> {
        let l = lib()?;
        unsafe {
            let mut h: Handle = std::ptr::null_mut();
            if (l.open)(&mut h) < 0 {
                return Err(Problem::Denied);
            }
            if (l.load)(h, blob.as_ptr(), blob.len()) < 0 {
                (l.close)(h);
                return Err(Problem::Unsupported);
            }
            Ok(Module { h })
        }
    }
    /// Runs a function of the module; how many values came out.
    pub fn run(&self, function: &CStr, input: &[u64], output: &mut [u64]) -> Option<usize> {
        let l = lib().ok()?;
        let mut read = 0usize;
        let hr = unsafe { (l.exec)(self.h, function.as_ptr() as *const u8, input.as_ptr(), input.len(), output.as_mut_ptr(), output.len(), &mut read) };
        (hr >= 0).then_some(read)
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        if let Ok(l) = lib() {
            unsafe {
                (l.close)(self.h);
            }
        }
    }
}

const INTEL_MSR: &[u8] = include_bytes!("../modules/IntelMSR.bin");
const MSR_THERM_STATUS: u64 = 0x19C;
const MSR_TEMPERATURE_TARGET: u64 = 0x1A2;
const MSR_PACKAGE_THERM_STATUS: u64 = 0x1B1;
const MSR_RAPL_POWER_UNIT: u64 = 0x606;
const MSR_PKG_ENERGY_STATUS: u64 = 0x611;

pub struct Reading {
    /// Degrees Celsius of the package and of the hottest core; 0 when unread.
    pub package: i32,
    pub hottest: i32,
    pub watts: Option<f32>,
    /// Each logical processor, in the order Windows counts them; 0 when unread.
    pub cores: Vec<i32>,
}

pub struct Intel {
    m: Module,
    tjmax: i32,
    energy_unit: f64,
    last_energy: Option<(u32, Instant)>,
    cores: usize,
}

impl Intel {
    pub fn open() -> Result<Self, Problem> {
        let m = Module::open(INTEL_MSR)?;
        let mut cpu = Intel { m, tjmax: 100, energy_unit: 0.0, last_energy: None, cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(64) };
        match cpu.msr(MSR_TEMPERATURE_TARGET) {
            Some(v) => {
                let t = ((v >> 16) & 0xFF) as i32;
                if t > 0 {
                    cpu.tjmax = t;
                }
            }
            // Not even this one: the processor is not one the module knows.
            None => return Err(Problem::Unsupported),
        }
        if let Some(v) = cpu.msr(MSR_RAPL_POWER_UNIT) {
            cpu.energy_unit = 1.0 / (1u64 << ((v >> 8) & 0x1F)) as f64;
        }
        Ok(cpu)
    }
    fn msr(&self, msr: u64) -> Option<u64> {
        let mut out = [0u64; 1];
        self.m.run(c"ioctl_read_msr", &[msr], &mut out).map(|_| out[0])
    }
    pub fn read(&mut self) -> Reading {
        let package = self.msr(MSR_PACKAGE_THERM_STATUS).map_or(0, |v| self.tjmax - ((v >> 16) & 0x7F) as i32);
        // The register is per core, so the thread visits each one.
        let mut hottest = 0;
        let mut cores = vec![0; self.cores];
        unsafe {
            let th = GetCurrentThread();
            for (i, slot) in cores.iter_mut().enumerate() {
                if SetThreadAffinityMask(th, 1usize << i) == 0 {
                    continue;
                }
                if let Some(v) = self.msr(MSR_THERM_STATUS).filter(|v| v & (1 << 31) != 0) {
                    let t = self.tjmax - ((v >> 16) & 0x7F) as i32;
                    *slot = t;
                    hottest = hottest.max(t);
                }
            }
            SetThreadAffinityMask(th, usize::MAX >> (usize::BITS as usize - self.cores));
        }
        // Power of the package, from the energy counter.
        let mut watts = None;
        if self.energy_unit > 0.0 {
            if let Some(v) = self.msr(MSR_PKG_ENERGY_STATUS) {
                let now = Instant::now();
                let e = v as u32;
                if let Some((before, t0)) = self.last_energy {
                    let dt = now.duration_since(t0).as_secs_f64();
                    if dt > 0.05 {
                        watts = Some((e.wrapping_sub(before) as f64 * self.energy_unit / dt) as f32);
                    }
                }
                self.last_energy = Some((e, now));
            }
        }
        Reading { package, hottest, watts, cores }
    }
}
