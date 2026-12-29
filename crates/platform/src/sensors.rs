//! The graphics card, through the NVIDIA driver's own libraries: no administrator needed. The
//! processor's temperatures need one; a helper of ours reads those (see `smooth-hardware`).
//!
//! Two libraries, by weight. NvAPI is already in the process for the lights and costs almost
//! nothing: it gives the temperature and the load the bar shows all the time. NVML knows the
//! rest (power, fan, clocks, memory) but keeps some 18 MB of its own and cannot be unloaded, so a
//! small process of ours reads it only while the temperatures panel is open.
use crate::util::reg_text;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use smooth_core::sensors::Temps;
use std::ffi::c_void;
use windows::core::{s, w};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Sensor {
    controller: i32,
    min: i32,
    max: i32,
    current: i32,
    target: i32,
}
#[repr(C)]
#[derive(Default)]
struct Thermal {
    version: u32,
    count: u32,
    sensors: [Sensor; 3],
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Domain {
    present: u32,
    percent: u32,
}
#[repr(C)]
#[derive(Default)]
struct Pstates {
    version: u32,
    flags: u32,
    domains: [Domain; 8],
}

/// The light one.
struct NvApi {
    gpu: Handle,
    thermal: unsafe extern "C" fn(Handle, u32, *mut Thermal) -> i32,
    pstates: unsafe extern "C" fn(Handle, *mut Pstates) -> i32,
    name: unsafe extern "C" fn(Handle, *mut [u8; 64]) -> i32,
}
// Used by the one thread that reads.
unsafe impl Send for NvApi {}

impl NvApi {
    fn open() -> Option<NvApi> {
        unsafe {
            let dll = LoadLibraryW(w!("nvapi64.dll")).ok()?;
            let query: unsafe extern "C" fn(u32) -> *const c_void = std::mem::transmute(GetProcAddress(dll, s!("nvapi_QueryInterface"))?);
            let get = |id: u32| Some(query(id)).filter(|p| !p.is_null());
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(get(0x0150E828)?);
            let list: unsafe extern "C" fn(*mut [Handle; 64], *mut u32) -> i32 = std::mem::transmute(get(0xE5AC921F)?);
            if init() != 0 {
                return None;
            }
            let mut gpus = [std::ptr::null_mut(); 64];
            let mut n = 0;
            if list(&mut gpus, &mut n) != 0 || n == 0 {
                return None;
            }
            Some(NvApi {
                gpu: gpus[0],
                thermal: std::mem::transmute::<*const c_void, unsafe extern "C" fn(Handle, u32, *mut Thermal) -> i32>(get(0xE3640A56)?),
                pstates: std::mem::transmute::<*const c_void, unsafe extern "C" fn(Handle, *mut Pstates) -> i32>(get(0x60DED2ED)?),
                name: std::mem::transmute::<*const c_void, unsafe extern "C" fn(Handle, *mut [u8; 64]) -> i32>(get(0xCEEE8E9F)?),
            })
        }
    }
    fn temperature(&self) -> Option<f32> {
        let mut t = Thermal { version: size_of::<Thermal>() as u32 | 2 << 16, ..Default::default() };
        // 15: every sensor. The first is the chip's own.
        (unsafe { (self.thermal)(self.gpu, 15, &mut t) } == 0 && t.count > 0).then(|| t.sensors[0].current as f32)
    }
    fn load(&self) -> Option<f32> {
        let mut p = Pstates { version: size_of::<Pstates>() as u32 | 1 << 16, ..Default::default() };
        // The first domain is the graphics engine.
        (unsafe { (self.pstates)(self.gpu, &mut p) } == 0 && p.domains[0].present & 1 == 1).then(|| p.domains[0].percent as f32 / 100.0)
    }
    fn name(&self) -> String {
        let mut b = [0u8; 64];
        if unsafe { (self.name)(self.gpu, &mut b) } != 0 {
            return String::new();
        }
        String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(64)]).into_owned()
    }
}

fn short(name: &str) -> String {
    name.replace("NVIDIA ", "").replace("GeForce ", "").trim().to_string()
}

/// The heavy readings, in a small process of our own that lives only while the temperatures panel
/// is open: NVML cannot be unloaded once loaded, so the process that loaded it has to end.
struct Child {
    proc: std::process::Child,
    last: std::sync::Arc<std::sync::Mutex<Option<Temps>>>,
}
impl Child {
    fn start() -> Option<Child> {
        use std::io::BufRead;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let exe = std::env::current_exe().ok()?;
        // No window.
        let mut proc = Command::new(exe).arg("--gpu").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000).spawn().ok()?;
        let out = proc.stdout.take()?;
        let last = std::sync::Arc::new(std::sync::Mutex::new(None));
        let to = last.clone();
        let _ = std::thread::Builder::new().name("gpu-reader".into()).stack_size(64 * 1024).spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(mut l) = to.lock() {
                    *l = from_line(&line);
                }
            }
        });
        Some(Child { proc, last })
    }
    fn read(&self) -> Option<Temps> {
        self.last.lock().ok()?.clone()
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.proc.kill();
        let _ = self.proc.wait();
    }
}

/// One reading per line: numbers in a fixed order, `-` where there is none, the name last.
fn to_line(t: &Temps) -> String {
    let n = |v: Option<f32>| v.map_or("-".to_string(), |v| v.to_string());
    let (used, total) = t.vram.map_or((None, None), |(u, a)| (Some(u), Some(a)));
    [t.gpu, t.gpu_load, t.gpu_watts, t.gpu_limit, t.fan, t.gpu_clock, t.memory_clock, used, total].map(n).join(" ") + " " + &t.gpu_name
}
fn from_line(line: &str) -> Option<Temps> {
    let mut parts = line.splitn(10, ' ');
    let mut v = [None; 9];
    for slot in &mut v {
        *slot = parts.next()?.parse::<f32>().ok();
    }
    Some(Temps {
        gpu: v[0],
        gpu_load: v[1],
        gpu_watts: v[2],
        gpu_limit: v[3],
        fan: v[4],
        gpu_clock: v[5],
        memory_clock: v[6],
        vram: v[7].zip(v[8]).filter(|v| v.1 > 0.0),
        gpu_name: parts.next().unwrap_or_default().to_string(),
        ..Default::default()
    })
}

fn nvml_read(nvml: &nvml_wrapper::Nvml) -> Option<Temps> {
    let d = nvml.device_by_index(0).ok()?;
    let memory = d.memory_info().ok();
    Some(Temps {
        gpu: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
        gpu_load: d.utilization_rates().ok().map(|u| u.gpu as f32 / 100.0),
        gpu_watts: d.power_usage().ok().map(|mw| mw as f32 / 1000.0),
        gpu_limit: d.enforced_power_limit().ok().map(|mw| mw as f32 / 1000.0).filter(|w| *w > 0.0),
        fan: d.fan_speed(0).ok().map(|f| f as f32 / 100.0),
        gpu_clock: d.clock_info(Clock::Graphics).ok().map(|c| c as f32),
        memory_clock: d.clock_info(Clock::Memory).ok().map(|c| c as f32),
        vram: memory.map(|m| ((m.used >> 20) as f32, (m.total >> 20) as f32)).filter(|v| v.1 > 0.0),
        gpu_name: short(&d.name().ok().unwrap_or_default()),
        ..Default::default()
    })
}

/// `smooth --gpu`: a reading a second until whoever started it goes away.
pub fn serve() {
    use std::io::Write;
    let Ok(nvml) = nvml_wrapper::Nvml::init() else { return };
    let mut out = std::io::stdout().lock();
    loop {
        let line = nvml_read(&nvml).map_or_else(String::new, |t| to_line(&t));
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(900));
    }
}

/// Opened the first time it is needed; nothing at all without an NVIDIA card.
#[derive(Default)]
pub struct Gpu {
    nvapi: Option<NvApi>,
    /// Only where NvAPI is missing: then NVML stays, there is nothing lighter.
    nvml: Option<nvml_wrapper::Nvml>,
    child: Option<Child>,
    tried: bool,
    name: String,
}

impl Gpu {
    /// `full`: everything the temperatures panel shows; otherwise what the bar needs.
    pub fn read(&mut self, full: bool) -> Option<Temps> {
        if !std::mem::replace(&mut self.tried, true) {
            self.nvapi = NvApi::open();
            match &self.nvapi {
                Some(n) => self.name = short(&n.name()),
                None => self.nvml = nvml_wrapper::Nvml::init().ok(),
            }
        }
        if let Some(n) = &self.nvml {
            return nvml_read(n);
        }
        let n = self.nvapi.as_ref()?;
        let light = Temps { gpu: n.temperature(), gpu_load: n.load(), gpu_name: self.name.clone(), ..Default::default() };
        if !full {
            self.child = None;
            return Some(light);
        }
        if self.child.as_mut().is_none_or(|c| c.proc.try_wait().ok().flatten().is_some()) {
            self.child = Child::start();
        }
        // Until the first heavy reading arrives, the light one.
        let heavy = self.child.as_ref().and_then(Child::read);
        Some(heavy.map(|h| Temps { gpu: light.gpu.or(h.gpu), gpu_load: light.gpu_load.or(h.gpu_load), ..h }).unwrap_or(light))
    }
}

/// The processor's name as Windows keeps it, shortened.
/// What the elevated helper read last (processor temperatures, memory sticks), from the shared
/// memory it keeps. Older helpers wrote `hardware.json` instead.
pub fn hardware() -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ};
    unsafe {
        if let Ok(h) = OpenFileMappingW(FILE_MAP_READ.0, false, w!("Local\\SmoothHardware")) {
            let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 4096);
            let text = (!v.Value.is_null()).then(|| {
                let p = v.Value as *const u8;
                let n = (std::ptr::read_volatile(p as *const u32) as usize).min(4092);
                String::from_utf8_lossy(std::slice::from_raw_parts(p.add(4), n)).into_owned()
            });
            if !v.Value.is_null() {
                let _ = UnmapViewOfFile(v);
            }
            let _ = CloseHandle(h);
            return text.filter(|t| !t.is_empty());
        }
    }
    std::fs::read_to_string(crate::util::data_dir().join("hardware.json")).ok()
}

pub fn cpu_name() -> String {
    reg_text(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").map_or(String::new(), |n| smooth_core::sensors::cpu_name(&n))
}
