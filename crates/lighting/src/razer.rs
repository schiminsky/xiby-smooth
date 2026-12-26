//! Razer devices over HID, as openrazer documents them: a 90-byte report whose last byte is the
//! XOR of bytes 2–88. Light effects, brightness, sensitivity and polling rate.
use hidapi::{HidApi, HidDevice};
use std::time::Duration;

pub const VENDOR: u16 = 0x1532;
/// The ones known so far: (product, control interface, is a keyboard). Others are welcome.
pub const KNOWN: [(u16, i32, bool); 2] = [
    // Cynosa Chroma V2
    (0x025E, 2, true),
    // DeathAdder Essential V2 (2021)
    (0x0098, 0, false),
];

const NOSTORE: u8 = 0x00;
const VARSTORE: u8 = 0x01;
const GAME_LED: u8 = 0x08;
const LOGO_LED: u8 = 0x04;
const BACKLIGHT_LED: u8 = 0x05;
// The transaction id each kind of device expects.
const TX_DEFAULT: u8 = 0xFF;
const TX_KEYBOARD_LIGHT: u8 = 0x1F;
const TX_MOUSE_LIGHT: u8 = 0x3F;

/// One command at a time on all devices: interleaved feature reports would swap the answers.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Light {
    Off,
    Static,
    Breathing,
    Cycle,
    Wave,
    Reactive,
    Starlight,
}

pub struct Razer {
    dev: HidDevice,
    pub keyboard: bool,
}

impl Razer {
    /// The first known keyboard or mouse that answers commands.
    pub fn find(api: &HidApi, keyboard: bool) -> Option<Razer> {
        for (pid, interface, _) in KNOWN.iter().filter(|k| k.2 == keyboard) {
            for info in api.device_list().filter(|d| d.vendor_id() == VENDOR && d.product_id() == *pid && d.interface_number() == *interface) {
                if let Ok(dev) = info.open_device(api) {
                    let r = Razer { dev, keyboard };
                    // Only the collection that answers: it reads the firmware version.
                    if r.command(TX_DEFAULT, 0x00, 0x81, 0x02, &[]).is_ok() {
                        return Some(r);
                    }
                }
            }
        }
        None
    }

    /// Sends a command; the 80 bytes of arguments of the answer.
    fn command(&self, tx: u8, class: u8, id: u8, size: u8, args: &[u8]) -> Result<[u8; 80], String> {
        let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut req = [0u8; 91];
        req[2] = tx;
        req[6] = size;
        req[7] = class;
        req[8] = id;
        req[9..9 + args.len()].copy_from_slice(args);
        req[89] = req[3..89].iter().fold(0, |a, b| a ^ b);
        self.dev.send_feature_report(&req).map_err(|e| e.to_string())?;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(3));
            let mut resp = [0u8; 91];
            self.dev.get_feature_report(&mut resp).map_err(|e| e.to_string())?;
            match resp[1] {
                0x02 if resp[7] == class && resp[8] == id => {
                    let mut out = [0u8; 80];
                    out.copy_from_slice(&resp[9..89]);
                    return Ok(out);
                }
                // Busy, or no answer yet.
                0x01 | 0x00 => continue,
                0x05 => return Err("not supported".into()),
                s => return Err(format!("status 0x{s:02X}")),
            }
        }
        Err("no answer".into())
    }

    pub fn dpi(&self) -> Option<u16> {
        let a = self.command(TX_DEFAULT, 0x04, 0x85, 0x07, &[NOSTORE]).ok()?;
        Some(u16::from_be_bytes([a[1], a[2]]))
    }
    /// Kept in the mouse. 100 to 6400 on the DeathAdder Essential V2.
    pub fn set_dpi(&self, dpi: u16) -> Result<(), String> {
        let d = dpi.clamp(100, 6400).to_be_bytes();
        self.command(TX_DEFAULT, 0x04, 0x05, 0x07, &[VARSTORE, d[0], d[1], d[0], d[1], 0, 0]).map(|_| ())
    }
    pub fn polling(&self) -> Option<u16> {
        let a = self.command(TX_DEFAULT, 0x00, 0x85, 0x01, &[]).ok()?;
        match a[0] {
            0x01 => Some(1000),
            0x02 => Some(500),
            0x08 => Some(125),
            _ => None,
        }
    }
    pub fn set_polling(&self, hz: u16) -> Result<(), String> {
        let v = match hz {
            1000 => 0x01,
            125 => 0x08,
            _ => 0x02,
        };
        self.command(TX_DEFAULT, 0x00, 0x05, 0x01, &[v]).map(|_| ())
    }

    /// The keyboard's game mode light. Blocking the Windows key is the shell's job.
    pub fn set_game_led(&self, on: bool) -> Result<(), String> {
        self.command(TX_DEFAULT, 0x03, 0x00, 0x03, &[VARSTORE, GAME_LED, on as u8]).map(|_| ())
    }

    fn led(&self) -> (u8, u8) {
        if self.keyboard {
            (TX_KEYBOARD_LIGHT, BACKLIGHT_LED)
        } else {
            (TX_MOUSE_LIGHT, LOGO_LED)
        }
    }
    /// A light effect kept in the device. `speed` 0–100, 100 the fastest.
    pub fn set_light(&self, light: Light, [r, g, b]: [u8; 3], speed: u8) -> Result<(), String> {
        let (tx, led) = self.led();
        let v = speed.min(100) as u16;
        let args: Vec<u8> = match light {
            Light::Off => vec![VARSTORE, led, 0x00, 0, 0, 0],
            Light::Static => vec![VARSTORE, led, 0x01, 0, 0, 0x01, r, g, b],
            Light::Breathing => vec![VARSTORE, led, 0x02, 0x01, 0, 0x01, r, g, b],
            Light::Cycle => vec![VARSTORE, led, 0x03, 0, 0, 0],
            Light::Wave => vec![VARSTORE, led, 0x04, 0x01, 0x28, 0],
            // 1 (short) to 4 (long).
            Light::Reactive => vec![VARSTORE, led, 0x05, 0, (4 - (v * 3 + 50) / 100) as u8, 0x01, r, g, b],
            // 1 (fast) to 3 (slow).
            Light::Starlight => vec![VARSTORE, led, 0x07, 0, (3 - (v * 2 + 50) / 100) as u8, 0x01, r, g, b],
        };
        self.command(tx, 0x0F, 0x02, args.len() as u8, &args).map(|_| ())
    }
    /// 0–100.
    pub fn set_brightness(&self, brightness: u8) -> Result<(), String> {
        let (tx, led) = self.led();
        self.command(tx, 0x0F, 0x04, 0x03, &[VARSTORE, led, (brightness.min(100) as u16 * 255 / 100) as u8]).map(|_| ())
    }
}
