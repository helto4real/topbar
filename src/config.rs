//! Inställningar från `~/.config/topbar/config.toml`. Allt har ett förval, så filen behövs inte.

use serde::{Deserialize, Deserializer};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: String,
    /// Skrivbordets namn eller nummer, och vad det ska heta i baren.
    #[serde(deserialize_with = "add_to_defaults")]
    pub workspaces: BTreeMap<String, String>,
    pub commands: Commands,
    pub limits: Limits,
    pub disk: Disk,
    pub bluetooth: Bluetooth,
    pub agents: Agents,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Commands {
    pub volume: String,
    pub volume_up: String,
    pub volume_down: String,
    pub cpu: String,
    pub gpu: String,
    pub vram: String,
    pub bluetooth: String,
    /// Frigör GPU:n. Utan den visas ingen knapp.
    pub unload: String,
    /// Går till agenten som har väntat längst och skriver fönstrets process-id.
    pub agents: String,
}

/// Gult och rött läge i procent, för temperaturen i grader.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Ledigt utrymme, så här är lågt farligt.
    pub disk: [u32; 2],
    pub temperature: [u32; 2],
    pub cpu: [u32; 2],
    pub memory: [u32; 2],
    pub gpu: [u32; 2],
    pub vram: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Disk {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bluetooth {
    /// Enheten som klicket ansluter. Står bara i hjälprutan.
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Agents {
    /// Skriver en rad JSON varje gång antalet agenter ändras. Tom stänger av modulen.
    pub command: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font: "Iosevka Nerd Font".into(),
            workspaces: default_labels(),
            commands: Commands::default(),
            limits: Limits::default(),
            disk: Disk::default(),
            bluetooth: Bluetooth::default(),
            agents: Agents::default(),
        }
    }
}

fn default_labels() -> BTreeMap<String, String> {
    let names = ["dev", "www", "chat", "doc", "tasks", "noname", "ai", "vid", "gfx", "msc"];
    (1..).zip(names).map(|(id, label): (u32, _)| (id.to_string(), label.to_owned())).collect()
}

/// Den som bara vill döpa om ett skrivbord ska inte behöva räkna upp alla.
fn add_to_defaults<'de, D: Deserializer<'de>>(own: D) -> Result<BTreeMap<String, String>, D::Error> {
    let mut labels = default_labels();
    labels.extend(BTreeMap::deserialize(own)?);
    Ok(labels)
}

impl Default for Commands {
    fn default() -> Self {
        Self {
            volume: "ghostty --class=Wiremix -e wiremix".into(),
            volume_up: "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+".into(),
            volume_down: "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-".into(),
            cpu: "ghostty -e btop".into(),
            gpu: "ghostty -e nvtop".into(),
            vram: "ghostty -e nvtop".into(),
            bluetooth: String::new(),
            unload: String::new(),
            agents: "ttymux ctl next-agent".into(),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            disk: [30, 15],
            temperature: [65, 80],
            cpu: [65, 85],
            memory: [70, 85],
            gpu: [75, 90],
            vram: [75, 90],
        }
    }
}

impl Default for Disk {
    fn default() -> Self {
        Self { path: "/".into() }
    }
}

impl Default for Agents {
    fn default() -> Self {
        Self { command: "ttymux ctl agents --follow".into() }
    }
}

impl Config {
    pub fn default_path() -> Option<PathBuf> {
        let base = env::var_os("XDG_CONFIG_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(".config")))?;
        Some(base.join("topbar/config.toml"))
    }

    /// En fil som saknas ger förvalen. En trasig fil är ett fel.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Namnet går före numret, precis som i Waybars `format-icons`.
    pub fn label(&self, id: i64, name: &str) -> String {
        let found = self.workspaces.get(name).or_else(|| self.workspaces.get(&id.to_string()));
        found.map_or(name, String::as_str).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_wins_over_number_and_unknown_keeps_its_name() {
        let mut config = Config::default();
        config.workspaces.insert("CHAT".into(), "prat".into());
        assert_eq!(config.label(3, "CHAT"), "prat");
        assert_eq!(config.label(6, "6"), "noname");
        assert_eq!(config.label(1, "DEV"), "dev");
        assert_eq!(config.label(-1337, "musik"), "musik");
    }

    #[test]
    fn part_of_a_section_keeps_the_other_defaults() {
        let config: Config = toml::from_str("[commands]\ncpu = \"kitty btop\"").unwrap();
        assert_eq!(config.commands.cpu, "kitty btop");
        assert_eq!(config.commands.gpu, Commands::default().gpu);
        assert_eq!(config.limits, Limits::default());
    }

    #[test]
    fn agents_come_from_ttymux_and_can_be_turned_off() {
        let config = Config::default();
        assert_eq!(config.agents.command, "ttymux ctl agents --follow");
        assert_eq!(config.commands.agents, "ttymux ctl next-agent");
        let off: Config = toml::from_str("[agents]\ncommand = \"\"\n[commands]\nagents = \"\"").unwrap();
        assert_eq!((off.agents.command.as_str(), off.commands.agents.as_str()), ("", ""));
    }

    #[test]
    fn renaming_one_workspace_keeps_the_others() {
        let config: Config = toml::from_str("[workspaces]\n2 = \"webben\"").unwrap();
        assert_eq!([config.label(2, "WWW"), config.label(3, "CHAT")], ["webben", "chat"]);
    }

    #[test]
    fn misspelled_keys_are_errors() {
        assert!(toml::from_str::<Config>("[commands]\ncpuu = \"x\"").is_err());
    }

    #[test]
    fn example_file_is_valid() {
        let example = Config::load(Path::new("config.example.toml")).unwrap();
        assert_eq!(example.limits, Limits::default());
        assert_eq!(example.commands.volume, Commands::default().volume);
        assert_eq!(example.commands.agents, Commands::default().agents);
        assert_eq!(example.agents, Agents::default());
    }

    #[test]
    fn missing_file_gives_defaults() {
        assert_eq!(Config::load(Path::new("/finns/inte.toml")).unwrap(), Config::default());
    }
}
