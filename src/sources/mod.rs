//! Källorna lever i egna trådar och skickar nyheter till händelseloopen.
//! En källa som hänger sig eller dör får aldrig stoppa baren.

pub mod agents;
pub mod audio;
pub mod bluetooth;
pub mod gpu;
pub mod hyprland;
pub mod queue;
pub mod system;

use crate::state::Update;
use calloop::channel::Sender;
use std::thread;

/// Startar alla. Signaler måste vara blockerade innan, annars kan de hamna i en tråd.
pub fn start(
    updates: &Sender<Update>,
    disk: system::DiskPath,
    agents: agents::Source,
) -> std::io::Result<()> {
    let spawn = |name: &str, run: Box<dyn FnOnce(Sender<Update>) + Send>| {
        let updates = updates.clone();
        thread::Builder::new().name(name.into()).spawn(move || run(updates)).map(drop)
    };
    spawn("system", Box::new(move |updates| system::run(&updates, &disk)))?;
    spawn("gpu", Box::new(|updates| gpu::run(&updates)))?;
    spawn("audio", Box::new(audio::run))?;
    spawn("bluetooth", Box::new(|updates| bluetooth::run(&updates)))?;
    spawn("agents", Box::new(move |updates| agents::run(&updates, &agents)))?;
    spawn("queue", Box::new(|updates| queue::run(&updates)))?;
    spawn("hyprland", Box::new(|updates| hyprland::run(&updates)))
}

/// Skickar bara när något har ändrats. `false` när baren är borta och tråden ska sluta.
struct Changes<T> {
    last: Option<T>,
}

impl<T: Clone + PartialEq> Changes<T> {
    fn new() -> Self {
        Self { last: None }
    }

    fn send(&mut self, updates: &Sender<Update>, value: T, wrap: fn(T) -> Update) -> bool {
        if self.last.as_ref() == Some(&value) {
            return true;
        }
        self.last = Some(value.clone());
        updates.send(wrap(value)).is_ok()
    }
}
