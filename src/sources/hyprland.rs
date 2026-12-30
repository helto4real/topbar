//! Skrivborden, genom Hyprlands två socklar: en för händelser och en för frågor.

use super::Changes;
use crate::state::{Update, Workspace};
use calloop::channel::Sender;
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::HashSet,
    env,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    thread,
    time::Duration,
};

const RETRY: Duration = Duration::from_secs(1);
const ANSWER_WAIT: Duration = Duration::from_secs(2);

pub fn run(updates: &Sender<Update>) {
    let mut changes = Changes::new();
    loop {
        match watch(updates, &mut changes) {
            Ok(()) => return,
            Err(e) => eprintln!("topbar: tappade kontakten med Hyprland: {e}"),
        }
        thread::sleep(RETRY);
    }
}

/// `Ok` när baren är borta, annars felet som avbröt.
fn watch(updates: &Sender<Update>, changes: &mut Changes<Vec<Workspace>>) -> io::Result<()> {
    // Lyssna först och fråga sedan, annars kan en ändring falla mellan stolarna.
    let events = BufReader::new(UnixStream::connect(socket(".socket2.sock")?)?);
    // Adresserna till fönster som pockar på.
    let mut calling: HashSet<String> = HashSet::new();
    let mut send = |calling: &mut HashSet<String>| -> io::Result<bool> {
        let list = workspaces(calling)?;
        Ok(changes.send(updates, list, Update::Workspaces))
    };
    if !send(&mut calling)? {
        return Ok(());
    }
    for line in events.lines() {
        let line = line?;
        let (event, data) = line.split_once(">>").unwrap_or((&line, ""));
        match event {
            // Ett fönster som just öppnas får inte plats i listan än och räknas inte. Annars skulle
            // allt som startas i bakgrunden pocka på.
            "urgent" if clients()?.iter().any(|client| client.address() == data) => {
                calling.insert(data.to_owned());
            }
            "closewindow" if calling.remove(data) => {}
            "movewindowv2" if data.split(',').next().is_some_and(|window| calling.contains(window)) => {}
            "workspacev2" | "focusedmonv2" | "createworkspacev2" | "destroyworkspacev2"
            | "moveworkspacev2" | "renameworkspace" | "monitoraddedv2" | "monitorremovedv2"
            | "configreloaded" => {}
            _ => continue,
        }
        if !send(&mut calling)? {
            return Ok(());
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

#[derive(Deserialize)]
struct RawWorkspace {
    id: i64,
    name: String,
}

#[derive(Deserialize)]
struct RawMonitor {
    focused: bool,
    #[serde(rename = "activeWorkspace")]
    active: RawWorkspace,
}

#[derive(Deserialize)]
struct RawClient {
    address: String,
    workspace: RawWorkspace,
    #[serde(default)]
    pid: i64,
    /// Noll är fönstret som har fokus, ett det som hade det förut.
    #[serde(default, rename = "focusHistoryID")]
    last_used: i64,
}

impl RawClient {
    /// Utan `0x`, som i händelserna.
    fn address(&self) -> &str {
        self.address.trim_start_matches("0x")
    }
}

fn clients() -> io::Result<Vec<RawClient>> {
    query("j/clients")
}

fn workspaces(calling: &mut HashSet<String>) -> io::Result<Vec<Workspace>> {
    let monitors: Vec<RawMonitor> = query("j/monitors")?;
    let active = monitors.iter().find(|m| m.focused).map(|m| m.active.id);
    let urgent =
        if calling.is_empty() { HashSet::new() } else { still_calling(calling, &clients()?, active) };
    Ok(arrange(query("j/workspaces")?, active, &urgent))
}

/// Skrivborden med fönster som pockar på. De som syns har fått sin uppmärksamhet och stryks.
fn still_calling(calling: &mut HashSet<String>, windows: &[RawClient], active: Option<i64>) -> HashSet<i64> {
    let hidden = |w: &&RawClient| calling.contains(w.address()) && Some(w.workspace.id) != active;
    let left: Vec<_> = windows.iter().filter(hidden).collect();
    calling.retain(|address| left.iter().any(|w| w.address() == address));
    left.iter().map(|w| w.workspace.id).collect()
}

fn arrange(raw: Vec<RawWorkspace>, active: Option<i64>, urgent: &HashSet<i64>) -> Vec<Workspace> {
    let mut list: Vec<Workspace> = raw
        .into_iter()
        .filter(|w| !w.name.starts_with("special"))
        .map(|w| {
            let active = active == Some(w.id);
            Workspace { active, urgent: urgent.contains(&w.id), id: w.id, name: w.name }
        })
        .collect();
    // Numrerade först, i ordning. Namngivna har negativa nummer och kommer sist.
    list.sort_by_key(|w| (w.id < 0, w.id.abs()));
    list
}

/// Byter skrivbord. Hyprland med Lua-konfiguration vill ha Lua, äldre vill ha det gamla kommandot.
pub fn focus_workspace(workspace: &Workspace) -> io::Result<()> {
    let target = if workspace.id > 0 { workspace.id.to_string() } else { format!("name:{}", workspace.name) };
    let lua = if workspace.id > 0 { target.clone() } else { lua_string(&target) };
    focus(&format!("workspace = {lua}"), &format!("workspace {target}"))
}

/// Ger fokus åt fönstret som processen har, och tar fram skrivbordet det ligger på.
pub fn focus_window(pid: u32) -> io::Result<()> {
    let clients = clients()?;
    let window = window_of(&clients, pid)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no window has pid {pid}")))?;
    let target = format!("address:0x{}", window.address());
    focus(&format!("window = {}", lua_string(&target)), &format!("focuswindow {target}"))
}

/// Har processen flera fönster är det senast använda bäst.
fn window_of(clients: &[RawClient], pid: u32) -> Option<&RawClient> {
    clients.iter().filter(|client| client.pid == i64::from(pid)).min_by_key(|client| client.last_used)
}

fn focus(lua: &str, old: &str) -> io::Result<()> {
    if request(&format!("dispatch hl.dsp.focus({{ {lua} }})"))?.trim() == "ok" {
        return Ok(());
    }
    match request(&format!("dispatch {old}"))?.trim() {
        "ok" => Ok(()),
        answer => Err(io::Error::other(answer.to_owned())),
    }
}

fn lua_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn query<T: DeserializeOwned>(question: &str) -> io::Result<T> {
    serde_json::from_str(&request(question)?).map_err(io::Error::other)
}

fn request(question: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket(".socket.sock")?)?;
    stream.set_read_timeout(Some(ANSWER_WAIT))?;
    stream.set_write_timeout(Some(ANSWER_WAIT))?;
    stream.write_all(question.as_bytes())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

fn socket(name: &str) -> io::Result<PathBuf> {
    let var = |name: &str| env::var_os(name).ok_or_else(|| io::Error::other(format!("{name} saknas")));
    let instance = var("HYPRLAND_INSTANCE_SIGNATURE")?;
    Ok(PathBuf::from(var("XDG_RUNTIME_DIR")?).join("hypr").join(instance).join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(list: &[(i64, &str)]) -> Vec<RawWorkspace> {
        list.iter().map(|&(id, name)| RawWorkspace { id, name: name.into() }).collect()
    }

    #[test]
    fn numbered_first_then_named_and_no_special() {
        let all = raw(&[(-1337, "musik"), (10, "10"), (2, "WWW"), (-98, "special:magic"), (1, "DEV")]);
        let list = arrange(all, Some(2), &HashSet::new());
        let names: Vec<_> = list.iter().map(|w| (w.name.as_str(), w.active)).collect();
        assert_eq!(names, [("DEV", false), ("WWW", true), ("10", false), ("musik", false)]);
    }

    #[test]
    fn urgent_follows_the_window_until_it_is_seen() {
        let window = |workspace| {
            [RawClient {
                address: "0xabc".into(),
                workspace: RawWorkspace { id: workspace, name: "".into() },
                pid: 7,
                last_used: 0,
            }]
        };
        let mut calling = HashSet::from(["abc".to_owned()]);
        assert_eq!(still_calling(&mut calling, &window(3), Some(1)), HashSet::from([3]));
        assert_eq!(still_calling(&mut calling, &window(4), Some(1)), HashSet::from([4]));
        assert_eq!(still_calling(&mut calling, &window(4), Some(4)), HashSet::new());
        // Sedd en gång räcker, även när skrivbordet göms igen.
        assert_eq!(still_calling(&mut calling, &window(4), Some(1)), HashSet::new());
        let list = arrange(raw(&[(1, "DEV"), (3, "CHAT")]), Some(1), &HashSet::from([3]));
        assert_eq!([list[0].urgent, list[1].urgent], [false, true]);
    }

    #[test]
    fn finds_the_window_of_a_process() {
        // Fälten som inte används, och ett fönster där de som används saknas.
        let clients: Vec<RawClient> = serde_json::from_str(
            r#"[
                {"address": "0xa", "workspace": {"id": 1, "name": "DEV"}, "pid": 40, "focusHistoryID": 0},
                {"address": "0xb", "workspace": {"id": 2, "name": "WWW"}, "pid": 41, "focusHistoryID": 3},
                {"address": "0xc", "workspace": {"id": 3, "name": "CHAT"}, "pid": 41, "focusHistoryID": 2},
                {"address": "0xd", "workspace": {"id": 3, "name": "CHAT"}, "pid": -1, "class": "x"},
                {"address": "0xe", "workspace": {"id": 3, "name": "CHAT"}}
            ]"#,
        )
        .unwrap();
        let address = |pid| window_of(&clients, pid).map(RawClient::address);
        assert_eq!(address(40), Some("a"));
        assert_eq!(address(41), Some("c"));
        assert_eq!([address(4), address(u32::MAX)], [None, None]);
    }

    #[test]
    fn names_are_quoted_for_lua() {
        assert_eq!(lua_string(r#"a"b\c"#), r#""a\"b\\c""#);
    }
}
