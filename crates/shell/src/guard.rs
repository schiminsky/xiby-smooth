//! A second, tiny process that waits for the first one to end. However that happens, the
//! Windows taskbar comes back.
use smooth_platform::{taskbar, util};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;

/// What a program that has panicked ends with.
pub const PANIC: u32 = 101;

fn spawn(how: &str, pid: u32) {
    if let Ok(exe) = std::env::current_exe() {
        // Its own process group, so closing a console does not take it along; and out of any job,
        // so that whatever ends Smooth's job (a terminal, WSL going to sleep) does not end the guard too.
        let flags = CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0;
        let out = Command::new(&exe).args([how, &pid.to_string()]).creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB.0).spawn();
        if out.is_err() {
            let _ = Command::new(exe).args([how, &pid.to_string()]).creation_flags(flags).spawn();
        }
    }
}

/// Started inside a job (by a terminal, WSL, an editor), Smooth would end when the job does, the
/// guard with it, and the taskbar would stay hidden. Then it starts again outside, and this copy ends.
pub fn leave_job() -> bool {
    use windows::Win32::System::JobObjects::*;
    let mut inside = windows::core::BOOL(0);
    if unsafe { IsProcessInJob(GetCurrentProcess(), None, &mut inside) }.is_err() || !inside.as_bool() {
        return false;
    }
    // Most jobs are harmless: Explorer puts each program it opens in one of its own. A job shared
    // with other programs is not: whoever made it (an app that runs tools, a terminal) ends
    // everything in it when it closes or updates.
    #[repr(C)]
    struct Ids {
        assigned: u32,
        listed: u32,
        ids: [usize; 64],
    }
    let mut l = Ids { assigned: 0, listed: 0, ids: [0; 64] };
    let _ = unsafe { QueryInformationJobObject(None, JobObjectBasicProcessIdList, &mut l as *mut _ as _, std::mem::size_of::<Ids>() as u32, None) };
    let me = std::env::current_exe().ok();
    let others = l.ids[..l.listed.min(64) as usize].iter().any(|p| util::process_path(*p as u32).map(std::path::PathBuf::from) != me);
    if !others && l.assigned <= l.listed {
        return false;
    }
    // Not in circles: when the new copy is in a job too, it stays there.
    let mark = util::data_dir().join("leaving-job");
    let recent = std::fs::metadata(&mark).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() < Duration::from_secs(20));
    if recent {
        return false;
    }
    let _ = std::fs::write(&mark, b"");
    let Ok(exe) = std::env::current_exe() else { return false };
    let flags = CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0;
    // A job that lets its programs out; else Explorer starts it, as if it were opened from there.
    Command::new(&exe).creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB.0).spawn().is_ok() || Command::new("explorer.exe").arg(&exe).spawn().is_ok()
}

pub fn start() {
    spawn("--guard", std::process::id());
}
/// The guard is started by a process that ends at once. That way it belongs to nobody, and
/// "End process tree" in Task Manager does not reach it.
pub fn detach(pid: u32) {
    spawn("--watch", pid);
}

/// The guard itself.
pub fn watch(pid: u32) {
    let code = unsafe {
        let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return taskbar::restore();
        };
        // Holds almost nothing in memory while it waits.
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        let started = util::now();
        WaitForSingleObject(p, INFINITE);
        let mut code = 0;
        let _ = GetExitCodeProcess(p, &mut code);
        let _ = CloseHandle(p);
        (code, util::now() - started)
    };
    // The next copy may be there already. It looks after the taskbar itself.
    if !running() {
        taskbar::restore();
    }
    let second = Duration::from_secs(1);
    std::thread::sleep(second * 2);
    taskbar::settle();
    // Come back after a crash, but not in circles, and not when somebody ended it on purpose.
    let (code, lived) = code;
    if (code == PANIC || code >= 0xC000_0000) && lived > 60 {
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe).spawn();
        }
        return;
    }
    // Explorer itself may be down, or just starting. Wait until there is a taskbar to give back,
    // unless another copy has taken over.
    for _ in 0..600 {
        if !taskbar::hidden() || running() {
            break;
        }
        std::thread::sleep(second);
        taskbar::restore();
        if !taskbar::hidden() {
            std::thread::sleep(second * 2);
            taskbar::settle();
        }
    }
}

/// Each data folder has its own instance.
fn name() -> HSTRING {
    let id = util::data_dir().to_string_lossy().to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    HSTRING::from(format!("Local\\SmoothShell-{id:016x}"))
}
fn running() -> bool {
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name()).map(|m| CloseHandle(m)).is_ok() }
}
/// `true` when this is the only instance using this data folder.
pub fn alone() -> bool {
    unsafe {
        let Ok(m) = CreateMutexW(None, false, &name()) else { return false };
        // Kept open until the process ends, but not if it belongs to somebody else: it would outlive them.
        let ours = GetLastError() != ERROR_ALREADY_EXISTS;
        if !ours {
            let _ = CloseHandle(m);
        }
        ours
    }
}
/// Wait for a process to end, but not for longer than that.
pub fn ended(pid: u32, time: Duration) -> bool {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return true };
        let gone = WaitForSingleObject(p, time.as_millis() as u32) == WAIT_OBJECT_0;
        let _ = CloseHandle(p);
        gone
    }
}
