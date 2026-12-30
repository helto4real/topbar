//! Allt baren vet, och hur det blir text, nivåer och färger.

use crate::{
    config::Limits,
    theme::{self, Color},
};
use serde::Deserialize;
use std::collections::VecDeque;

/// En punkt i sekunden ger en minut.
pub const HISTORY: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Meter {
    Volume,
    Disk,
    Temperature,
    Cpu,
    Memory,
    Gpu,
    Vram,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audio {
    pub percent: u32,
    pub muted: bool,
    /// Standardutgången är en Bluetooth-enhet.
    pub bluetooth: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub used: u64,
    pub total: u64,
}

impl Usage {
    pub fn percent(self) -> u32 {
        (self.used * 100).checked_div(self.total).unwrap_or(0).min(100) as u32
    }

    fn gib(self) -> String {
        let gib = |bytes: u64| bytes as f64 / f64::from(1 << 30);
        format!("{:.1}G/{:.1}G", gib(self.used), gib(self.total))
    }
}

/// Det som mäts en gång i sekunden utan att något kan hänga sig.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct System {
    pub cpu: Option<u32>,
    pub temperature: Option<Temperature>,
    pub memory: Option<Usage>,
    /// Ledigt utrymme i procent.
    pub disk: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Temperature {
    pub celsius: u32,
    /// Till exempel "coretemp, Package id 0".
    pub sensor: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gpu {
    pub usage: u32,
    pub memory: Usage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Bluetooth {
    #[default]
    NoController,
    Off,
    Disconnected,
    Connected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub active: bool,
    pub urgent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Imagine,
    Comfy,
    Llm,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Imagine => "Imagine",
            Kind::Comfy => "ComfyUI",
            Kind::Llm => "LLM",
        }
    }
}

/// Vem som har GPU:n enligt Imagines proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Free,
    Busy(Kind),
    Idle(Kind),
    LoadingLlm,
    UnloadingLlm,
    Switching,
    Failed,
    Stopped,
    Unavailable,
    /// Proxyn är inte igång.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    pub holder: Holder,
    pub age: u64,
    pub stalled: bool,
    pub waiting: u64,
    pub next: Vec<(Kind, u64)>,
}

impl Queue {
    pub fn plain(holder: Holder) -> Self {
        Self { holder, age: 0, stalled: false, waiting: 0, next: Vec::new() }
    }

    /// Ordet utan hänsyn till om det har stannat.
    pub fn word(&self) -> &'static str {
        match self.holder {
            Holder::Free => "Free",
            Holder::Busy(kind) => kind.word(),
            Holder::Idle(Kind::Imagine) => "Imagine idle",
            Holder::Idle(Kind::Comfy) => "ComfyUI idle",
            Holder::Idle(Kind::Llm) => "LLM idle",
            Holder::LoadingLlm => "Loading LLM",
            Holder::UnloadingLlm => "Unloading LLM",
            Holder::Switching => "Switching",
            Holder::Failed => "Handoff failed",
            Holder::Stopped => "Queue stopped",
            Holder::Unavailable => "Queue unavailable",
            Holder::Off => "Proxy off",
        }
    }

    /// Vad som får igång kön igen när den har stannat.
    pub fn recovery(&self) -> Option<&'static str> {
        match self.holder {
            Holder::Failed => Some("The next request tries again."),
            Holder::Stopped => Some("Restart the proxy."),
            Holder::Unavailable => Some("The proxy's coordinator socket does not answer."),
            Holder::Off => Some("Start it with ./start-proxy.sh"),
            _ => None,
        }
    }

    /// Varför det inte går att ladda ur modellen nu. Samma regler som knappen i Imagine: efter
    /// ett misslyckat byte kan något hålla kvar GPU:n, och då är det urladdningen som hjälper.
    fn unload_blocked(&self) -> Option<&'static str> {
        match self.holder {
            Holder::Free => Some("The GPU is free."),
            Holder::Busy(Kind::Imagine) => Some("Imagine is working on the GPU."),
            Holder::Busy(Kind::Comfy) => Some("ComfyUI is working on the GPU."),
            Holder::Busy(Kind::Llm) => Some("The LLM is answering."),
            Holder::LoadingLlm => Some("The LLM is loading."),
            Holder::UnloadingLlm => Some("Unloading now."),
            Holder::Switching => Some("The GPU is changing hands."),
            Holder::Off => Some("The proxy is off."),
            Holder::Stopped | Holder::Unavailable => self.recovery(),
            Holder::Idle(_) | Holder::Failed if self.waiting > 0 => Some("Work is waiting for the GPU."),
            Holder::Idle(_) | Holder::Failed => None,
        }
    }

    pub fn color(&self) -> Color {
        match self.holder {
            _ if self.stalled => theme::YELLOW,
            Holder::Free | Holder::Idle(_) | Holder::Off => theme::SUBTEXT0,
            Holder::Failed | Holder::Stopped | Holder::Unavailable => theme::RED,
            _ => theme::PEACH,
        }
    }

    /// Det som står i baren: ikon och ord.
    pub fn headline(&self) -> (char, &'static str) {
        if self.stalled {
            let comfy = self.holder == Holder::Busy(Kind::Comfy);
            return ('\u{f1acd}', if comfy { "ComfyUI stalled" } else { "Switch stalled" });
        }
        let icon = match self.holder {
            Holder::Free => '\u{f05e1}',
            Holder::Busy(Kind::Imagine) | Holder::Idle(Kind::Imagine) => '\u{f0674}',
            Holder::Busy(Kind::Comfy) | Holder::Idle(Kind::Comfy) => '\u{f104a}',
            Holder::Busy(Kind::Llm) | Holder::Idle(Kind::Llm) => '\u{f09d1}',
            Holder::LoadingLlm => '\u{f0120}',
            Holder::UnloadingLlm => '\u{f011d}',
            Holder::Switching => '\u{f04e1}',
            Holder::Failed | Holder::Unavailable => '\u{f05d6}',
            Holder::Stopped => '\u{f0667}',
            Holder::Off => '\u{f1424}',
        };
        (icon, self.word())
    }

    /// Färgen i bandet under GPU-grafen. Inget när kortet är ledigt.
    pub fn trace(&self) -> Option<Color> {
        match self.holder {
            _ if self.stalled => Some(theme::YELLOW),
            Holder::Busy(Kind::Llm) | Holder::LoadingLlm | Holder::UnloadingLlm => Some(theme::BLUE),
            Holder::Busy(Kind::Imagine) => Some(theme::PEACH),
            Holder::Busy(Kind::Comfy) => Some(theme::GREEN),
            Holder::Switching => Some(theme::MAUVE),
            Holder::Failed | Holder::Stopped | Holder::Unavailable => Some(theme::RED),
            Holder::Free | Holder::Idle(_) | Holder::Off => None,
        }
    }
}

/// Hur många agenter i ttymux som gör vad. Ett antal som saknas är noll.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Agents {
    /// Har en fråga till användaren.
    pub waiting: u32,
    pub working: u32,
    pub subagents: u32,
    /// Klara, men ingen har tittat än.
    pub done: u32,
    pub failed: u32,
}

impl Agents {
    /// Robotens färg. En fråga går före allt annat.
    pub fn color(&self) -> Color {
        if self.waiting > 0 {
            theme::YELLOW
        } else if self.working > 0 {
            theme::LAVENDER
        } else {
            theme::SURFACE2
        }
    }
}

/// Nyheter från källorna till händelseloopen.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    /// Kommer varje hel sekund och driver klockan och graferna.
    Tick(System),
    Gpu(Option<Gpu>),
    Audio(Option<Audio>),
    Bluetooth(Bluetooth),
    Queue(Queue),
    /// Kommandot bakom urladdningsknappen är klart, oavsett hur det gick.
    Unloaded,
    Workspaces(Vec<Workspace>),
    /// `None` när ttymux inte är igång.
    Agents(Option<Agents>),
}

#[derive(Debug, Clone, Default)]
pub struct History {
    temperature: VecDeque<u32>,
    cpu: VecDeque<u32>,
    memory: VecDeque<u32>,
    gpu: VecDeque<u32>,
    vram: VecDeque<u32>,
    pub holders: VecDeque<Option<Color>>,
}

impl History {
    pub fn of(&self, meter: Meter) -> Option<&VecDeque<u32>> {
        match meter {
            Meter::Temperature => Some(&self.temperature),
            Meter::Cpu => Some(&self.cpu),
            Meter::Memory => Some(&self.memory),
            Meter::Gpu => Some(&self.gpu),
            Meter::Vram => Some(&self.vram),
            Meter::Volume | Meter::Disk => None,
        }
    }
}

fn push<T>(line: &mut VecDeque<T>, value: T) {
    if line.len() == HISTORY {
        line.pop_front();
    }
    line.push_back(value);
}

#[derive(Debug, Clone)]
pub struct State {
    pub system: System,
    pub gpu: Option<Gpu>,
    pub audio: Option<Audio>,
    pub bluetooth: Bluetooth,
    pub queue: Queue,
    /// Urladdningsknappen är tryckt och kommandot är inte klart.
    pub unloading: bool,
    pub workspaces: Vec<Workspace>,
    /// `None` när ttymux inte är igång, då visas ingenting.
    pub agents: Option<Agents>,
    pub history: History,
}

impl Default for State {
    fn default() -> Self {
        Self {
            system: System::default(),
            gpu: None,
            audio: None,
            bluetooth: Bluetooth::default(),
            queue: Queue::plain(Holder::Off),
            unloading: false,
            workspaces: Vec::new(),
            agents: None,
            history: History::default(),
        }
    }
}

impl State {
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Tick(system) => {
                self.system = system;
                self.remember();
            }
            Update::Gpu(gpu) => self.gpu = gpu,
            Update::Audio(audio) => self.audio = audio,
            Update::Bluetooth(bluetooth) => self.bluetooth = bluetooth,
            Update::Queue(queue) => self.queue = queue,
            Update::Unloaded => self.unloading = false,
            Update::Workspaces(workspaces) => self.workspaces = workspaces,
            Update::Agents(agents) => self.agents = agents,
        }
    }

    pub fn unload_blocked(&self) -> Option<&'static str> {
        if self.unloading { Some("Unloading now.") } else { self.queue.unload_blocked() }
    }

    fn remember(&mut self) {
        // En mätare som inte svarar ritas som noll. Då står det också "n/a" bredvid.
        let now = |meter| self.percent(meter).unwrap_or(0);
        let [temperature, cpu, memory, gpu, vram] =
            [Meter::Temperature, Meter::Cpu, Meter::Memory, Meter::Gpu, Meter::Vram].map(now);
        let history = &mut self.history;
        push(&mut history.temperature, temperature);
        push(&mut history.cpu, cpu);
        push(&mut history.memory, memory);
        push(&mut history.gpu, gpu);
        push(&mut history.vram, vram);
        push(&mut history.holders, self.queue.trace());
    }

    /// Mätarens läge mellan 0 och 100. Volymen kan vara högre.
    pub fn percent(&self, meter: Meter) -> Option<u32> {
        match meter {
            Meter::Volume => self.audio.map(|a| a.percent),
            Meter::Disk => self.system.disk,
            Meter::Temperature => self.system.temperature.as_ref().map(|t| t.celsius),
            Meter::Cpu => self.system.cpu,
            Meter::Memory => self.system.memory.map(Usage::percent),
            Meter::Gpu => self.gpu.map(|g| g.usage),
            Meter::Vram => self.gpu.map(|g| g.memory.percent()),
        }
    }

    pub fn text(&self, meter: Meter) -> String {
        let text = match meter {
            Meter::Memory => self.system.memory.map(Usage::gib),
            Meter::Vram => self.gpu.map(|g| g.memory.gib()),
            Meter::Temperature => self.percent(meter).map(|v| format!("{v}C")),
            _ => self.percent(meter).map(|v| format!("{v}%")),
        };
        text.unwrap_or_else(|| "n/a".into())
    }

    pub fn level(&self, meter: Meter, limits: &Limits) -> Level {
        let Some(value) = self.percent(meter) else { return Level::Muted };
        let above = |[warning, critical]: [u32; 2]| match value {
            v if v >= critical => Level::Critical,
            v if v >= warning => Level::Warning,
            _ => Level::Normal,
        };
        match meter {
            Meter::Volume if self.audio.is_some_and(|a| a.muted) => Level::Muted,
            Meter::Volume => Level::Normal,
            Meter::Disk => match value {
                v if v < limits.disk[1] => Level::Critical,
                v if v < limits.disk[0] => Level::Warning,
                _ => Level::Normal,
            },
            Meter::Temperature => above(limits.temperature),
            Meter::Cpu => above(limits.cpu),
            Meter::Memory => above(limits.memory),
            Meter::Gpu => above(limits.gpu),
            Meter::Vram => above(limits.vram),
        }
    }

    pub fn color(&self, meter: Meter, limits: &Limits) -> Color {
        match self.level(meter, limits) {
            Level::Warning => theme::YELLOW,
            Level::Critical => theme::RED,
            Level::Muted => theme::OVERLAY0,
            Level::Normal => match meter {
                Meter::Volume | Meter::Temperature => theme::PEACH,
                Meter::Disk => theme::GREEN,
                Meter::Cpu => theme::MAUVE,
                Meter::Memory => theme::BLUE,
                Meter::Gpu => theme::SAPPHIRE,
                Meter::Vram => theme::LAVENDER,
            },
        }
    }

    pub fn volume_icon(&self) -> char {
        match self.audio {
            Some(a) if a.muted => '\u{f0581}',
            Some(a) if a.percent >= 70 => '\u{f028}',
            Some(a) if a.percent >= 35 => '\u{f027}',
            _ => '\u{f026}',
        }
    }

    /// `None` när datorn saknar Bluetooth, då visas ingen ikon.
    pub fn bluetooth_color(&self) -> Option<Color> {
        match self.bluetooth {
            Bluetooth::NoController => None,
            Bluetooth::Off => Some(theme::RED),
            Bluetooth::Disconnected => Some(theme::SURFACE2),
            Bluetooth::Connected if self.bluetooth_is_output() => Some(theme::TEAL),
            Bluetooth::Connected => Some(theme::BLUE),
        }
    }

    pub fn bluetooth_is_output(&self) -> bool {
        self.audio.is_some_and(|a| a.bluetooth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(cpu: u32) -> State {
        let mut state = State::default();
        state.apply(Update::Tick(System { cpu: Some(cpu), disk: Some(28), ..System::default() }));
        state
    }

    #[test]
    fn limits_match_the_old_script() {
        let limits = Limits::default();
        assert_eq!(state(64).level(Meter::Cpu, &limits), Level::Normal);
        assert_eq!(state(65).level(Meter::Cpu, &limits), Level::Warning);
        assert_eq!(state(85).level(Meter::Cpu, &limits), Level::Critical);
        let mut disk = state(0);
        assert_eq!(disk.level(Meter::Disk, &limits), Level::Warning);
        disk.system.disk = Some(30);
        assert_eq!(disk.level(Meter::Disk, &limits), Level::Normal);
        disk.system.disk = Some(14);
        assert_eq!(disk.level(Meter::Disk, &limits), Level::Critical);
    }

    #[test]
    fn memory_reads_like_waybar() {
        let gib = 1 << 30;
        let usage = Usage { used: 154 * gib / 10, total: 622 * gib / 10 };
        assert_eq!(usage.gib(), "15.4G/62.2G");
        assert_eq!(usage.percent(), 24);
        assert_eq!(Usage { used: 0, total: 0 }.percent(), 0);
    }

    #[test]
    fn missing_values_say_so() {
        let state = State::default();
        assert_eq!(state.text(Meter::Gpu), "n/a");
        assert_eq!(state.level(Meter::Gpu, &Limits::default()), Level::Muted);
    }

    #[test]
    fn history_is_one_minute() {
        let mut state = State::default();
        for cpu in 0..90 {
            state.apply(Update::Tick(System { cpu: Some(cpu), ..System::default() }));
        }
        let cpu = state.history.of(Meter::Cpu).unwrap();
        assert_eq!((cpu.len(), cpu[0], cpu[59]), (60, 30, 89));
    }

    #[test]
    fn bluetooth_is_teal_only_as_output() {
        let mut state = State { bluetooth: Bluetooth::Connected, ..State::default() };
        assert_eq!(state.bluetooth_color(), Some(theme::BLUE));
        state.audio = Some(Audio { percent: 50, muted: false, bluetooth: true });
        assert_eq!(state.bluetooth_color(), Some(theme::TEAL));
        state.bluetooth = Bluetooth::NoController;
        assert_eq!(state.bluetooth_color(), None);
    }

    /// Samma regler som knappen i Imagine.
    #[test]
    fn the_model_can_be_unloaded_only_while_the_gpu_rests() {
        let ready = |holder| Queue::plain(holder).unload_blocked().is_none();
        for kind in [Kind::Imagine, Kind::Comfy, Kind::Llm] {
            assert!(ready(Holder::Idle(kind)) && !ready(Holder::Busy(kind)));
        }
        assert!(ready(Holder::Failed));
        for holder in [
            Holder::Free,
            Holder::LoadingLlm,
            Holder::UnloadingLlm,
            Holder::Switching,
            Holder::Stopped,
            Holder::Unavailable,
            Holder::Off,
        ] {
            assert!(!ready(holder), "{holder:?}");
        }
        let queue = Queue { waiting: 1, ..Queue::plain(Holder::Idle(Kind::Llm)) };
        assert_eq!(queue.unload_blocked(), Some("Work is waiting for the GPU."));
    }

    #[test]
    fn unloading_can_not_be_asked_for_twice() {
        let queue = Queue::plain(Holder::Idle(Kind::Llm));
        let mut state = State { queue, unloading: true, ..State::default() };
        assert_eq!(state.unload_blocked(), Some("Unloading now."));
        state.apply(Update::Unloaded);
        assert_eq!(state.unload_blocked(), None);
    }

    #[test]
    fn stalled_queue_is_named_after_what_stopped() {
        let mut queue = Queue::plain(Holder::Busy(Kind::Comfy));
        queue.stalled = true;
        assert_eq!(queue.headline().1, "ComfyUI stalled");
        queue.holder = Holder::Switching;
        assert_eq!(queue.headline().1, "Switch stalled");
        assert_eq!(queue.color(), theme::YELLOW);
    }
}
