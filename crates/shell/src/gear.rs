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
    let text = smooth_platform::sensors::hardware()?;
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
/// The side buttons that run macros: (modifiers, button 4 or 5, number in the list).
static BUTTONS: Mutex<Vec<(u32, u8, usize)>> = Mutex::new(Vec::new());
/// The window that hears the mouse's buttons, once made.
static EARS: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The mouse's side buttons are heard as raw input: Windows sends a copy of what the mouse does and
/// never waits for us. A hook on the mouse (WH_MOUSE_LL) could keep the button from the window below,
/// but made every click wait on Smooth, and froze the whole screen at times. The click still goes
/// to the window below, as it would without Smooth.
fn listen_to_mouse(on: bool) {
    use windows::Win32::UI::Input::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let mut h = EARS.load(Relaxed);
        if on && h == 0 {
            if let Ok(w) = CreateWindowExW(Default::default(), windows::core::w!("Message"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) {
                h = w.0 as isize;
                EARS.store(h, Relaxed);
            }
        }
        if h == 0 {
            return;
        }
        let device = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            hwndTarget: if on { windows::Win32::Foundation::HWND(h as _) } else { Default::default() },
        };
        let _ = RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
    }
}

/// A side button pressed: the macro it has, if the modifiers held are the ones it wants.
fn heard(l: windows::Win32::Foundation::LPARAM) -> Option<usize> {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::Input::*;
    unsafe {
        let mut raw = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let n = GetRawInputData(HRAWINPUT(l.0 as _), RID_INPUT, Some(&mut raw as *mut _ as _), &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32);
        if n == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
            return None;
        }
        // RI_MOUSE_BUTTON_4_DOWN and RI_MOUSE_BUTTON_5_DOWN.
        let flags = raw.data.mouse.Anonymous.Anonymous.usButtonFlags as u32;
        let button = if flags & 0x0040 != 0 {
            4
        } else if flags & 0x0100 != 0 {
            5
        } else {
            return None;
        };
        let held = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
        let mut mods = 0;
        if held(VK_CONTROL) {
            mods |= macros::CTRL;
        }
        if held(VK_MENU) {
            mods |= macros::ALT;
        }
        if held(VK_SHIFT) {
            mods |= macros::SHIFT;
        }
        if held(VK_LWIN) || held(VK_RWIN) {
            mods |= macros::WIN;
        }
        BUTTONS.lock().ok()?.iter().find(|x| x.1 == button && x.0 == mods).map(|x| x.2)
    }
}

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
                WM_INPUT => {
                    if let Some(i) = heard(m.lParam) {
                        let text = MACROS.lock().ok().and_then(|l| l.get(i).map(|m| m.text.clone()));
                        if let Some(t) = text {
                            std::thread::spawn(move || run(&t));
                        }
                    }
                    // So that Windows lets go of what it kept for it.
                    let _ = DefWindowProcW(m.hwnd, m.message, m.wParam, m.lParam);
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
        // The mouse is watched only while a side button has a macro.
        let buttons: Vec<_> = list.iter().enumerate().filter_map(|(i, m)| macros::mouse(&m.keys).map(|(mods, b)| (mods, b, i))).collect();
        let want = !buttons.is_empty();
        if let Ok(mut b) = BUTTONS.lock() {
            *b = buttons;
        }
        listen_to_mouse(want);
    }
}

/// Types the macro, once the keys of its shortcut are let go: a Ctrl still down would mix in.
pub fn run(text: &str) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let held = || [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0);
    // Up to three seconds: Ctrl+Mouse4 is often let go only after the click.
    for _ in 0..300 {
        if !held() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, dwExtraInfo: smooth_platform::keys::OURS, ..Default::default() } },
    };
    let unicode = |c: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wScan: c, dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { Default::default() }, dwExtraInfo: smooth_platform::keys::OURS, ..Default::default() },
        },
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
            // Win+Down and Win+Up are done to the window itself: a Win pressed by a program can be
            // kept back by whoever watches the keyboard, and stay down for every click after it.
            Step::Press(mods, k) if mods == [macros::VK_LWIN] && (k == VK_DOWN.0 || k == VK_UP.0) => {
                smooth_platform::wins::resize(smooth_platform::wins::foreground(), k == VK_UP.0);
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
