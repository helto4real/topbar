//! NVIDIA-kortet genom NVML, samma bibliotek som `nvidia-smi` använder.

use super::Changes;
use crate::state::{Gpu, Update, Usage};
use calloop::channel::Sender;
use nvml_wrapper::{Nvml, error::NvmlError};
use std::{thread, time::Duration};

const EVERY: Duration = Duration::from_secs(1);
/// Drivrutinen kan saknas en stund, till exempel efter en uppdatering.
const RETRY: Duration = Duration::from_secs(15);

pub fn run(updates: &Sender<Update>) {
    let mut changes = Changes::new();
    loop {
        if let Err(e) = watch(updates, &mut changes) {
            if changes.last != Some(None) {
                eprintln!("topbar: grafikkortet går inte att läsa: {e}");
            }
            if !changes.send(updates, None, Update::Gpu) {
                return;
            }
            thread::sleep(RETRY);
        } else {
            return;
        }
    }
}

/// `Ok` när baren är borta, annars felet som avbröt.
fn watch(updates: &Sender<Update>, changes: &mut Changes<Option<Gpu>>) -> Result<(), NvmlError> {
    let nvml = Nvml::init()?;
    let device = nvml.device_by_index(0)?;
    loop {
        let memory = device.memory_info()?;
        let gpu = Gpu {
            usage: device.utilization_rates()?.gpu,
            memory: Usage { used: memory.used, total: memory.total },
        };
        if !changes.send(updates, Some(gpu), Update::Gpu) {
            return Ok(());
        }
        thread::sleep(EVERY);
    }
}
