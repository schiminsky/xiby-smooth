//! smooth-hardware: started elevated at sign-in by a task that Smooth sets up when asked, it
//! reads the processor through the PawnIO driver every two seconds and leaves the numbers in
//! shared memory (`Local\SmoothHardware`), never on the disk. Smooth itself never runs as administrator.
//! It also sets the lights of the memory sticks, which sit on a bus only it may reach: Smooth
//! leaves what they should show in `memory-lights.txt`.
#![windows_subsystem = "windows"]
mod pawnio;
mod smbus;

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;

const EVERY: Duration = Duration::from_secs(2);
/// How often the memory's lights file is looked at.
const TICK: Duration = Duration::from_millis(250);
/// After a problem, how long until the next try: the driver may be installed meanwhile.
const RETRY: Duration = Duration::from_secs(60);

fn folder() -> PathBuf {
    if let Some(p) = std::env::var_os("SMOOTH_HOME") {
        return p.into();
    }
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Smooth")
}

/// What Smooth reads: the names Xiby Shield uses, so that one reader takes both.
fn json(r: Option<&pawnio::Reading>, problem: Option<pawnio::Problem>, sticks: Option<usize>, at: u64) -> String {
    let t = |v: i32| if v > 0 { v.to_string() } else { "null".into() };
    let mut s = format!("{{\"momento\": {at}");
    if let Some(r) = r {
        let cores: Vec<String> = r.cores.iter().filter(|c| **c > 0).map(|c| c.to_string()).collect();
        let watts = r.watts.filter(|w| w.is_finite() && *w >= 0.0).map_or("null".into(), |w| format!("{w:.1}"));
        s += &format!(", \"cpu\": {}, \"cpu_max\": {}, \"cpu_w\": {watts}, \"nucleos\": [{}]", t(r.package), t(r.hottest), cores.join(", "));
    }
    if let Some(p) = problem {
        s += &format!(", \"erro\": \"{}\"", p.code());
    }
    if let Some(n) = sticks {
        s += &format!(", \"memory_lights\": {n}");
    }
    s + "}"
}

/// Room for the numbers in memory: their length, then the text.
const SHARED: usize = 4096;

/// Shared memory that Smooth reads, so that nothing is written to the disk every two seconds.
/// It is made by an administrator, so it says that a program without rights may read it.
struct Shared(*mut u8);
impl Shared {
    fn open() -> Option<Shared> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_WRITE, PAGE_READWRITE};
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // Read by the signed-in user's programs; marked low, so a program not elevated may open it.
        let sddl = w("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;IU)S:(ML;;NW;;;LW)");
        let mut sd = std::ptr::null_mut();
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sd, std::ptr::null_mut()) == 0 {
                return None;
            }
            let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
            let name = w("Local\\SmoothHardware");
            let h = CreateFileMappingW(INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, SHARED as u32, name.as_ptr());
            if h.is_null() {
                return None;
            }
            let v = MapViewOfFile(h, FILE_MAP_WRITE, 0, 0, SHARED).Value as *mut u8;
            (!v.is_null()).then_some(Shared(v))
        }
    }
    /// The text first, its length last: a reader that comes in between finds the old length.
    fn write(&self, text: &str) {
        let b = &text.as_bytes()[..text.len().min(SHARED - 4)];
        unsafe {
            std::ptr::copy_nonoverlapping(b.as_ptr(), self.0.add(4), b.len());
            std::ptr::write_volatile(self.0 as *mut u32, b.len() as u32);
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The memory's lights, set when Smooth changes what they should show.
#[derive(Default)]
struct Lights {
    memory: Option<smbus::Memory>,
    seen: Option<SystemTime>,
    tried: bool,
}
impl Lights {
    fn look(&mut self) {
        let file = folder().join("memory-lights.txt");
        let Ok(changed) = std::fs::metadata(&file).and_then(|m| m.modified()) else { return };
        if self.seen == Some(changed) {
            return;
        }
        // The first time is the start of the day: what was chosen, not kept in the chips again.
        let save = self.seen.is_some();
        self.seen = Some(changed);
        if self.memory.is_none() && !self.tried {
            self.tried = true;
            self.memory = smbus::Memory::open().ok();
        }
        let (Some(m), Ok(text)) = (&self.memory, std::fs::read_to_string(&file)) else { return };
        for (stick, mode, colour, speed) in text.lines().filter_map(smooth_core::lighting::read_memory_line) {
            let _ = m.apply(stick, mode, colour, speed, save);
        }
    }
    fn sticks(&self) -> Option<usize> {
        self.memory.as_ref().map(|m| m.sticks.len())
    }
}

fn main() {
    // One is enough.
    let name: Vec<u16> = "Local\\smooth-hardware".encode_utf16().chain([0]).collect();
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    // The file of earlier versions: nothing writes it any more.
    let _ = std::fs::remove_file(folder().join("hardware.json"));
    let Some(shared) = Shared::open() else { return };
    let mut lights = Lights::default();
    let mut cpu: Option<pawnio::Intel> = None;
    let mut next = SystemTime::now();
    let mut problem = None;
    loop {
        lights.look();
        if SystemTime::now() >= next {
            if cpu.is_none() {
                match pawnio::Intel::open() {
                    Ok(c) => (cpu, problem) = (Some(c), None),
                    Err(p) => problem = Some(p),
                }
            }
            let r = cpu.as_mut().map(|c| c.read());
            shared.write(&json(r.as_ref(), problem, lights.sticks(), now()));
            next = SystemTime::now() + if cpu.is_some() { EVERY } else { RETRY };
        }
        std::thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_smooth_reads() {
        let r = pawnio::Reading { package: 58, hottest: 64, watts: Some(42.3), cores: vec![56, 0, 64] };
        assert_eq!(json(Some(&r), None, None, 7), r#"{"momento": 7, "cpu": 58, "cpu_max": 64, "cpu_w": 42.3, "nucleos": [56, 64]}"#);
        assert_eq!(json(None, Some(pawnio::Problem::Missing), Some(2), 7), r#"{"momento": 7, "erro": "pawnio-missing", "memory_lights": 2}"#);
    }
}
