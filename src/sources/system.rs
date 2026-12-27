//! Processor, temperatur, minne och disk, direkt från kärnan.

use crate::state::{System, Temperature, Update, Usage};
use calloop::channel::Sender;
use std::{
    ffi::CString,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DISK_EVERY: Duration = Duration::from_secs(30);
/// Leta inte igenom alla sensorer varje sekund om det inte finns någon.
const SENSOR_RETRY: Duration = Duration::from_secs(30);

/// Katalogen vars disk mäts. Kan bytas när inställningarna läses om.
pub type DiskPath = Arc<Mutex<PathBuf>>;

pub fn run(updates: &Sender<Update>, disk: &DiskPath) {
    let mut cpu = Cpu::default();
    let mut sensor = Sensor::default();
    let mut path = PathBuf::new();
    let mut free = (None, Instant::now());
    // Första mätningen behöver något att jämföra med, men baren ska inte stå tom en hel sekund.
    cpu.usage(&fs::read_to_string("/proc/stat").unwrap_or_default());
    let mut pause = Duration::from_millis(100);
    loop {
        thread::sleep(pause);
        let wanted = disk.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if wanted != path || free.1.elapsed() >= DISK_EVERY {
            free = (free_percent(&wanted), Instant::now());
            path = wanted;
        }
        let system = System {
            cpu: fs::read_to_string("/proc/stat").ok().and_then(|text| cpu.usage(&text)),
            temperature: sensor.read(),
            memory: fs::read_to_string("/proc/meminfo").ok().and_then(|text| memory(&text)),
            disk: free.0,
        };
        if updates.send(Update::Tick(system)).is_err() {
            return;
        }
        // Vakna strax efter hel sekund, så att klockan slår om i tid.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        pause = Duration::from_millis(1005 - u64::from(now.subsec_millis()));
    }
}

#[derive(Default)]
struct Cpu {
    idle: u64,
    total: u64,
}

impl Cpu {
    /// Andelen upptagen tid sedan förra anropet.
    fn usage(&mut self, stat: &str) -> Option<u32> {
        // user nice system idle iowait irq softirq steal. Gästtid ingår redan i user.
        let times: Vec<u64> = stat
            .lines()
            .next()?
            .strip_prefix("cpu ")?
            .split_whitespace()
            .take(8)
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        let idle = times.get(3)? + times.get(4)?;
        let total: u64 = times.iter().sum();
        let (idle_time, time) = (idle.saturating_sub(self.idle), total.saturating_sub(self.total));
        *self = Self { idle, total };
        Some((time.saturating_sub(idle_time) * 100).checked_div(time).unwrap_or(0).min(100) as u32)
    }
}

/// hwmon-numren byter plats mellan omstarter, så sensorn hittas på namnet.
#[derive(Default)]
struct Sensor {
    found: Option<(PathBuf, String)>,
    searched: Option<Instant>,
}

impl Sensor {
    fn read(&mut self) -> Option<Temperature> {
        if let Some(value) = self.value() {
            return Some(value);
        }
        if self.searched.is_some_and(|at| at.elapsed() < SENSOR_RETRY) {
            return None;
        }
        self.searched = Some(Instant::now());
        self.found = find_sensor(Path::new("/sys/class/hwmon"));
        self.value()
    }

    fn value(&self) -> Option<Temperature> {
        let (path, sensor) = self.found.as_ref()?;
        let millis: u32 = fs::read_to_string(path).ok()?.trim().parse().ok()?;
        Some(Temperature { celsius: millis / 1000, sensor: sensor.clone() })
    }
}

fn find_sensor(root: &Path) -> Option<(PathBuf, String)> {
    // Hela processorn, inte en enskild kärna.
    const WANTED: [(&str, &[&str]); 3] =
        [("coretemp", &["Package id 0"]), ("k10temp", &["Tdie", "Tctl"]), ("zenpower", &["Tdie", "Tctl"])];
    let read = |path: PathBuf| fs::read_to_string(path).map(|text| text.trim().to_owned()).ok();
    let chips: Vec<_> = fs::read_dir(root).ok()?.flatten().map(|entry| entry.path()).collect();
    for (driver, labels) in WANTED {
        for chip in chips.iter().filter(|chip| read(chip.join("name")).as_deref() == Some(driver)) {
            for wanted in labels {
                let hit =
                    (1..=64).find(|n| read(chip.join(format!("temp{n}_label"))).as_deref() == Some(*wanted));
                if let Some(n) = hit {
                    return Some((chip.join(format!("temp{n}_input")), format!("{driver}, {wanted}")));
                }
            }
        }
    }
    None
}

fn memory(meminfo: &str) -> Option<Usage> {
    let bytes = |key: &str| -> Option<u64> {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(key))?;
        Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
    };
    let total = bytes("MemTotal:")?;
    Some(Usage { used: total.saturating_sub(bytes("MemAvailable:")?), total })
}

/// Samma tal som `df` ger: det du kan använda, delat med hela disken.
fn free_percent(path: &Path) -> Option<u32> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` är nollavslutad och `stat` är giltigt minne för svaret.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        stat
    };
    percent_of(stat.f_bavail, stat.f_blocks)
}

fn percent_of(free: u64, total: u64) -> Option<u32> {
    let (free, total) = (u128::from(free), u128::from(total));
    (free * 200 + total).checked_div(total * 2).map(|percent| percent.min(100) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_is_measured_between_two_readings() {
        let mut cpu = Cpu::default();
        cpu.usage("cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 2 3");
        assert_eq!(cpu.usage("cpu  150 0 125 720 105 0 0 0 0 0\n"), Some(75));
        assert_eq!(cpu.usage("cpu  150 0 125 720 105 0 0 0 0 0\n"), Some(0));
        assert_eq!(cpu.usage("skräp"), None);
    }

    #[test]
    fn memory_counts_everything_not_available() {
        let text = "MemTotal:       1000 kB\nMemFree:         100 kB\nMemAvailable:    400 kB\n";
        assert_eq!(memory(text), Some(Usage { used: 600 * 1024, total: 1000 * 1024 }));
        assert_eq!(memory("MemTotal: 1000 kB"), None);
    }

    #[test]
    fn percent_rounds_to_nearest() {
        assert_eq!(percent_of(284, 1000), Some(28));
        assert_eq!(percent_of(285, 1000), Some(29));
        assert_eq!(percent_of(1, 0), None);
    }

    #[test]
    fn finds_the_cpu_and_not_the_memory_sticks() {
        let root = std::env::temp_dir().join(format!("topbar-hwmon-{}", std::process::id()));
        let write = |file: &str, text: &str| {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("hwmon4/name", "spd5118\n");
        write("hwmon4/temp1_input", "35250\n");
        write("hwmon7/name", "coretemp\n");
        write("hwmon7/temp1_label", "Package id 0\n");
        write("hwmon7/temp1_input", "61900\n");
        write("hwmon7/temp2_label", "Core 0\n");
        let found = find_sensor(&root);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, Some((root.join("hwmon7/temp1_input"), "coretemp, Package id 0".into())));
    }
}
