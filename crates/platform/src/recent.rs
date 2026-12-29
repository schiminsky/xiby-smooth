//! What an app was last used for, to offer on its right-click menu: the folders and files
//! Windows lists for it, and for Visual Studio Code, which keeps its own list, the projects.
//!
//! Read only when the menu opens; nothing of it is kept.
use std::path::{Path, PathBuf};
use windows::core::HSTRING;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub name: String,
    pub path: String,
    pub folder: bool,
}

/// How many the menu shows.
pub const MOST: usize = 6;

/// Visual Studio Code, by its Store-like id or its program.
pub fn is_code(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    id == "microsoft.visualstudiocode" || id.ends_with("\\code.exe") || id.contains("vscode")
}

pub fn of(id: &str) -> Vec<Recent> {
    if is_code(id) {
        return code();
    }
    // Windows keeps the lists by app id; a program known only by its path has one of its own
    // making, which cannot be asked for from outside.
    if id.contains(":\\") || id.starts_with("steam:") {
        return vec![];
    }
    windows_list(id).unwrap_or_default()
}

/// The program to open a project of Visual Studio Code with.
pub fn code_exe(running: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = running.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    [env("LOCALAPPDATA").map(|d| d.join(r"Programs\Microsoft VS Code\Code.exe")), env("ProgramFiles").map(|d| d.join(r"Microsoft VS Code\Code.exe"))].into_iter().flatten().find(|p| p.is_file())
}

fn code() -> Vec<Recent> {
    let Some(user) = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(r"Code\User")) else { return vec![] };
    // Older versions keep a list of their own.
    let db = user.join(r"globalStorage\state.vscdb");
    let rows = crate::sqlite::Db::open(&db).and_then(|db| db.rows(c"SELECT value FROM ItemTable WHERE key = 'history.recentlyOpenedPathsList'", 0));
    if let Some(v) = rows.as_ref().and_then(|r| r.first()?.first()).map(|json| parse_code(json)).filter(|v| !v.is_empty()) {
        return v;
    }
    // Newer ones a folder for each project opened, touched whenever it is used.
    let mut seen: Vec<(std::time::SystemTime, String)> = vec![];
    for d in std::fs::read_dir(user.join("workspaceStorage")).into_iter().flatten().flatten() {
        let Ok(text) = std::fs::read_to_string(d.path().join("workspace.json")) else { continue };
        let when = std::fs::metadata(d.path().join("state.vscdb")).or_else(|_| d.metadata()).and_then(|m| m.modified());
        if let Ok(when) = when {
            seen.push((when, text));
        }
    }
    seen.sort_by_key(|s| std::cmp::Reverse(s.0));
    let mut out: Vec<Recent> = vec![];
    for (_, text) in seen {
        let Some(r) = workspace(&text) else { continue };
        if !out.iter().any(|o| o.path.eq_ignore_ascii_case(&r.path)) && Path::new(&r.path).exists() {
            out.push(r);
        }
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// A `workspace.json` of Visual Studio Code: the folder or workspace a window had open.
fn workspace(json: &str) -> Option<Recent> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let (uri, folder) = match (v["folder"].as_str(), v["workspace"].as_str()) {
        (Some(u), _) => (u, true),
        (_, Some(u)) => (u, false),
        _ => return None,
    };
    let path = file_path(uri)?;
    Some(Recent { name: name_of(&path), path, folder })
}

/// The list as Visual Studio Code writes it: folders, files and workspaces, by address.
pub fn parse_code(json: &str) -> Vec<Recent> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return vec![] };
    let mut out = vec![];
    for e in v["entries"].as_array().into_iter().flatten() {
        let (uri, folder) = match (e["folderUri"].as_str(), e["fileUri"].as_str(), e["workspace"]["configPath"].as_str()) {
            (Some(u), ..) => (u, true),
            (_, Some(u), _) => (u, false),
            (.., Some(u)) => (u, false),
            _ => continue,
        };
        // Only what is on this computer: not other machines, containers or WSL.
        let Some(path) = file_path(uri) else { continue };
        out.push(Recent { name: name_of(&path), path, folder });
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// `file:///c%3A/Projetos/x` → `C:\Projetos\x`.
fn file_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file:///")?;
    let mut bytes = vec![];
    let mut it = rest.bytes();
    while let Some(b) = it.next() {
        if b == b'%' {
            let hex = [it.next()?, it.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    let mut s = String::from_utf8(bytes).ok()?.replace('/', "\\");
    if s.as_bytes().get(1) == Some(&b':') {
        s[..1].make_ascii_uppercase();
    }
    Some(s)
}

fn name_of(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

/// The recent list Windows keeps for an app id: what its jump list shows under "Recent".
fn windows_list(id: &str) -> windows::core::Result<Vec<Recent>> {
    unsafe {
        let lists: IApplicationDocumentLists = CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER)?;
        lists.SetAppID(&HSTRING::from(id))?;
        let items: IObjectArray = lists.GetList(ADLT_RECENT, MOST as u32 * 2)?;
        let mut out = vec![];
        for i in 0..items.GetCount()? {
            let Ok(item) = items.GetAt::<IShellItem>(i) else { continue };
            let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
            let path = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
            // Gone since: nothing to open.
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            out.push(Recent { name: name_of(&path), folder: meta.is_dir(), path });
            if out.len() == MOST {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_the_list_of_visual_studio_code() {
        let json = r#"{"entries":[
            {"folderUri":"file:///c%3A/Projetos/pessoal/smooth"},
            {"folderUri":"vscode-remote://wsl%2Bubuntu/home/x"},
            {"fileUri":"file:///c%3A/Users/a/notas%20boas.md"},
            {"workspace":{"id":"1","configPath":"file:///d%3A/w/time.code-workspace"}}
        ]}"#;
        let v = parse_code(json);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], Recent { name: "smooth".into(), path: r"C:\Projetos\pessoal\smooth".into(), folder: true });
        assert_eq!(v[1].path, r"C:\Users\a\notas boas.md");
        assert!(!v[1].folder);
        assert_eq!(v[2].name, "time.code-workspace");
    }
    #[test]
    fn reads_a_window_of_visual_studio_code() {
        assert_eq!(workspace(r#"{"folder": "file:///c%3A/Projetos/trabalho/caasp"}"#).unwrap().path, r"C:\Projetos\trabalho\caasp");
        assert!(workspace(r#"{"folder": "vscode-remote://wsl%2Bubuntu/home"}"#).is_none());
    }
    #[test]
    fn knows_visual_studio_code() {
        assert!(is_code("Microsoft.VisualStudioCode"));
        assert!(is_code(r"C:\Users\a\AppData\Local\Programs\Microsoft VS Code\Code.exe"));
        assert!(!is_code("MSEdge"));
    }
}
