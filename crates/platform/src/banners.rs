//! Windows' own notification banners, in the corner of the screen, while Smooth shows notifications
//! itself. Windows 11 keeps each sender's "Show notification banners" in the database of its
//! notification service (`s:banner` in HandlerSettings); the old ShowBanner of the registry is no
//! longer read. That database can only be written with the service stopped, so Smooth stops it for
//! a moment, turns the banners off where they were on, writes down which in banners.txt, and starts
//! it again; later it puts back those, and nothing else. The notifications still reach the
//! notification centre, which is where Smooth reads them.
use crate::sqlite::Db;
use crate::util::data_dir;
use std::ffi::CString;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Services::*;

fn file() -> PathBuf {
    data_dir().join("banners.txt")
}
fn noted() -> Vec<String> {
    std::fs::read_to_string(file()).map(|t| t.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}
fn note(v: &[String]) {
    if v.is_empty() {
        let _ = std::fs::remove_file(file());
    } else {
        let _ = std::fs::write(file(), v.join("\n"));
    }
}
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The senders whose banners show.
fn showing() -> Vec<String> {
    let Some(db) = crate::notify::database().and_then(|p| Db::open(&p)) else { return vec![] };
    let sql = c"SELECT h.PrimaryId FROM HandlerSettings s JOIN NotificationHandler h ON h.RecordId = s.HandlerId WHERE s.SettingKey = 's:banner' AND s.Value = 1";
    db.rows(sql, 0).unwrap_or_default().into_iter().filter_map(|r| r.into_iter().next()).filter(|id| !id.is_empty()).collect()
}

/// Whether a sender's banners are off (or Windows does not know it yet).
pub fn hidden(aumid: &str) -> bool {
    !showing().iter().any(|id| id == aumid)
}

/// The user's own instance of the notification service: WpnUserService_ and a number.
fn service_names() -> Vec<String> {
    let mut out = vec![];
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!(r"SYSTEM\CurrentControlSet\Services"), None, KEY_READ, &mut k).is_err() {
            return out;
        }
        for i in 0.. {
            let (mut b, mut n) = ([0u16; 256], 256u32);
            if RegEnumKeyExW(k, i, Some(PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            let name = String::from_utf16_lossy(&b[..n as usize]);
            if name.starts_with("WpnUserService_") {
                out.push(name);
            }
        }
        let _ = RegCloseKey(k);
    }
    out
}

/// Stops the service, runs `change` on its database, and starts it again.
fn with_service_stopped(change: impl FnOnce(&Db)) -> bool {
    unsafe {
        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else { return false };
        let mut done = false;
        for name in service_names() {
            let Ok(s) = OpenServiceW(scm, &HSTRING::from(name.as_str()), SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START) else { continue };
            let mut st = SERVICE_STATUS::default();
            if QueryServiceStatus(s, &mut st).is_err() || st.dwCurrentState != SERVICE_RUNNING {
                let _ = CloseServiceHandle(s);
                continue;
            }
            let _ = ControlService(s, SERVICE_CONTROL_STOP, &mut st);
            let until = Instant::now() + Duration::from_secs(8);
            while QueryServiceStatus(s, &mut st).is_ok() && st.dwCurrentState != SERVICE_STOPPED && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            if st.dwCurrentState == SERVICE_STOPPED {
                if let Some(db) = crate::notify::database().and_then(|p| Db::open_rw(&p)) {
                    change(&db);
                    done = true;
                }
            }
            let _ = StartServiceW(s, None);
            let _ = CloseServiceHandle(s);
            break;
        }
        let _ = CloseServiceHandle(scm);
        done
    }
}

/// Turns the banners off for every sender that shows them.
pub fn hide() {
    let on = showing();
    if on.is_empty() {
        return;
    }
    let ids = on.iter().map(|i| quote(i)).collect::<Vec<_>>().join(",");
    let sql = format!("UPDATE HandlerSettings SET Value = 0 WHERE SettingKey = 's:banner' AND Value = 1 AND HandlerId IN (SELECT RecordId FROM NotificationHandler WHERE PrimaryId IN ({ids}))");
    let Ok(sql) = CString::new(sql) else { return };
    if with_service_stopped(|db| {
        db.exec(&sql);
    }) {
        let mut v = noted();
        v.extend(on.into_iter().filter(|i| !v.contains(i)).collect::<Vec<_>>());
        note(&v);
    }
}

/// Puts back what `hide` changed, and nothing else.
pub fn show() {
    let v = noted();
    if v.is_empty() {
        return;
    }
    let ids = v.iter().map(|i| quote(i)).collect::<Vec<_>>().join(",");
    let sql = format!("UPDATE HandlerSettings SET Value = 1 WHERE SettingKey = 's:banner' AND HandlerId IN (SELECT RecordId FROM NotificationHandler WHERE PrimaryId IN ({ids}))");
    let Ok(sql) = CString::new(sql) else { return };
    if with_service_stopped(|db| {
        db.exec(&sql);
    }) {
        note(&[]);
    }
}
