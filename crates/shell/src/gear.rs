//! The computer's parts with lights and buttons, set right on the hardware, and the macros.
//! The graphics card and Razer devices are set from here, on a thread of their own; the memory
//! sticks by the helper, which may reach their bus: it reads `memory-lights.txt`.
use crate::jobs::{Link, Msg};
use smooth_core::lighting::{self, Device, Lighting, Setting};
use smooth_core::macros::{self, Macro, Step};
use smooth_platform::util::{data_dir, thread};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;

pub enum Cmd {
    /// Look for the parts again.
    Find,
    /// `true`: kept in the parts too.
    Apply(Vec<Setting>, bool),
    Dpi(u16),
    Polling(u16),
    GameLight(bool),
}

/// What was found, and how the mouse is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub devices: Vec<Device>,
    pub dpi: Option<u16>,
    pub polling: Option<u16>,
    /// Memory sticks with lights, as the helper saw them; `None` before it has looked.
    pub memory: Option<usize>,
    pub error: String,
}

/// How many memory sticks the helper found.
fn memory() -> Option<usize> {
    let text = std::fs::read_to_string(data_dir().join("hardware.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("memory_lights")?.as_u64().map(|n| n as usize)
}

/// What the memory sticks should show, for the helper.
pub fn memory_file(l: &Lighting) {
    let file = data_dir().join("memory-lights.txt");
    let text = lighting::memory_lines(l);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        let _ = std::fs::write(file, text);
    }
}

pub fn start(link: &Link, l: &Lighting) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    let link = link.clone();
    let l = l.clone();
    memory_file(&l);
    thread("gear", move || {
        let mut gear = smooth_lighting::Gear::find();
        let mut error = String::new();
        // What was chosen, again: some parts forget it when the computer starts.
        for d in gear.found() {
            if let Err(e) = gear.apply(&l.get(d), false) {
                error = e;
            }
        }
        if l.game_mode {
            if let Some(k) = gear.keyboard() {
                let _ = k.set_game_led(true);
            }
        }
        let tell = |gear: &smooth_lighting::Gear, error: String| {
            let mouse = gear.mouse();
            link.send(Msg::Gear(Found { devices: gear.found(), dpi: mouse.and_then(|m| m.dpi()), polling: mouse.and_then(|m| m.polling()), memory: memory(), error }));
        };
        tell(&gear, error);
        while let Ok(first) = rx.recv() {
            // Dragging a slider sends many: only the last of each part counts.
            std::thread::sleep(Duration::from_millis(30));
            let mut all = vec![first];
            all.extend(rx.try_iter());
            let mut settings: Vec<(Setting, bool)> = vec![];
            let (mut find, mut dpi, mut polling, mut game) = (false, None, None, None);
            for c in all {
                match c {
                    Cmd::Find => find = true,
                    Cmd::Apply(v, save) => {
                        for s in v {
                            settings.retain(|x| x.0.device != s.device);
                            settings.push((s, save));
                        }
                    }
                    Cmd::Dpi(d) => dpi = Some(d),
                    Cmd::Polling(p) => polling = Some(p),
                    Cmd::GameLight(on) => game = Some(on),
                }
            }
            if find {
                drop(gear);
                gear = smooth_lighting::Gear::find();
            }
            let mut error = String::new();
            for (s, save) in &settings {
                if !s.device.memory() && gear.found().contains(&s.device) {
                    if let Err(e) = gear.apply(s, *save) {
                        error = e;
                    }
                }
            }
            if let Some(m) = gear.mouse() {
                if let Some(Err(e)) = dpi.map(|d| m.set_dpi(d)) {
                    error = e;
                }
                if let Some(Err(e)) = polling.map(|p| m.set_polling(p)) {
                    error = e;
                }
            }
            if let (Some(on), Some(k)) = (game, gear.keyboard()) {
                let _ = k.set_game_led(on);
            }
            tell(&gear, error);
        }
    });
    tx
}

// ---------------------------------------------------------------- macros

static MACROS: Mutex<Vec<Macro>> = Mutex::new(Vec::new());
static KEYS: AtomicU32 = AtomicU32::new(0);
const RELOAD: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 7;

/// Shortcuts that type: on a thread of their own, which waits for them.
pub fn macros(list: &[Macro]) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;
    if let Ok(mut m) = MACROS.lock() {
        *m = list.to_vec();
    }
    let t = KEYS.load(Relaxed);
    if t != 0 {
        unsafe {
            let _ = PostThreadMessageW(t, RELOAD, WPARAM(0), LPARAM(0));
        }
        return;
    }
    if list.is_empty() {
        return;
    }
    thread("macros", || unsafe {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let mut m = MSG::default();
        // The queue must be there before anyone posts to it.
        let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
        KEYS.store(GetCurrentThreadId(), Relaxed);
        register();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            match m.message {
                WM_HOTKEY => {
                    let i = m.wParam.0;
                    let text = MACROS.lock().ok().and_then(|l| l.get(i.wrapping_sub(1)).map(|m| m.text.clone()));
                    if let Some(t) = text {
                        std::thread::spawn(move || run(&t));
                    }
                }
                RELOAD => register(),
                _ => {}
            }
        }
    });
}

fn register() {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    unsafe {
        for id in 1..=64 {
            let _ = UnregisterHotKey(None, id);
        }
        let list = MACROS.lock().map(|l| l.clone()).unwrap_or_default();
        for (i, m) in list.iter().enumerate().take(64) {
            if let Some((mods, vk)) = macros::hotkey(&m.keys) {
                let _ = RegisterHotKey(None, i as i32 + 1, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk as u32);
            }
        }
    }
}

/// Types the macro, once the keys of its shortcut are let go: a Ctrl still down would mix in.
pub fn run(text: &str) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let held = || [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0);
    for _ in 0..100 {
        if !held() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let unicode = |c: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wScan: c, dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let send = |v: &[INPUT]| {
        if !v.is_empty() {
            unsafe { SendInput(v, std::mem::size_of::<INPUT>() as i32) };
        }
    };
    for step in macros::steps(text) {
        match step {
            Step::Type(s) => {
                let mut v = vec![];
                for c in s.encode_utf16() {
                    if c == '\n' as u16 {
                        v.extend([key(0x0D, false), key(0x0D, true)]);
                    } else if c != '\r' as u16 {
                        v.extend([unicode(c, false), unicode(c, true)]);
                    }
                }
                send(&v);
            }
            Step::Press(mods, k) => {
                let mut v: Vec<INPUT> = mods.iter().map(|m| key(*m, false)).collect();
                v.extend([key(k, false), key(k, true)]);
                v.extend(mods.iter().rev().map(|m| key(*m, true)));
                send(&v);
            }
            Step::Wait(ms) => std::thread::sleep(Duration::from_millis(ms)),
        }
    }
}
