//! Texten i hjälprutorna, som Pango-uppmärkning.

use crate::{
    config::Config,
    render::Target,
    state::{Agents, Bluetooth, Holder, Kind, Meter, Queue, State},
    theme::{self, Color},
};
use chrono::{Datelike, NaiveDate};

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn span(text: &str, color: Color) -> String {
    format!("<span color='{}'>{}</span>", color.hex(), escape(text))
}

/// `None` när det inte finns något att berätta.
pub fn markup(target: &Target, state: &State, config: &Config, today: NaiveDate) -> Option<String> {
    let percent = |meter| state.percent(meter).map(|v| format!("{v}%"));
    Some(match target {
        Target::Workspace(_) => return None,
        Target::Agents => agents(state.agents?, !config.commands.agents.trim().is_empty()),
        Target::Clock => calendar(today),
        Target::Queue => queue(&state.queue),
        Target::Unload => match state.unload_blocked() {
            Some(why) => format!("{}\n{}", span("Unload model", theme::SUBTEXT0), span(why, theme::SUBTEXT0)),
            None => "Unload model".into(),
        },
        Target::Bluetooth => escape(&bluetooth(state, config)?),
        Target::Meter(Meter::Volume) => match percent(Meter::Volume) {
            Some(volume) => format!("Volume: {volume}"),
            None => "No default audio sink".into(),
        },
        Target::Meter(Meter::Disk) => match percent(Meter::Disk) {
            Some(free) if config.disk.path.as_os_str() == "/" => format!("Root free: {free}"),
            Some(free) => escape(&format!("{} free: {free}", config.disk.path.display())),
            None => escape(&format!("Unable to read {}", config.disk.path.display())),
        },
        Target::Meter(Meter::Temperature) => match &state.system.temperature {
            Some(t) => escape(&format!("Temperature: {}C ({})", t.celsius, t.sensor)),
            None => "No CPU temperature sensor found".into(),
        },
        Target::Meter(Meter::Cpu) => format!("CPU usage: {}", percent(Meter::Cpu)?),
        Target::Meter(Meter::Memory) => format!("Memory: {} used", percent(Meter::Memory)?),
        Target::Meter(meter @ (Meter::Gpu | Meter::Vram)) => match (percent(*meter), meter) {
            (Some(v), Meter::Gpu) => format!("GPU usage: {v}"),
            (Some(v), _) => format!("VRAM: {v} used"),
            (None, _) => "NVIDIA driver not answering".into(),
        },
    })
}

fn bluetooth(state: &State, config: &Config) -> Option<String> {
    let (status, action) = match state.bluetooth {
        Bluetooth::NoController => return None,
        Bluetooth::Off => return Some("Bluetooth är avstängt".into()),
        Bluetooth::Disconnected => ("Ingen Bluetooth-enhet är ansluten", "anslut"),
        Bluetooth::Connected if state.bluetooth_is_output() => {
            ("Bluetooth används som standardutgång", "kontrollera anslutningen till")
        }
        Bluetooth::Connected => {
            ("Bluetooth är anslutet men inte standardutgång", "kontrollera anslutningen till")
        }
    };
    if config.commands.bluetooth.is_empty() || config.bluetooth.device.is_empty() {
        return Some(status.into());
    }
    Some(format!("{status}\nVänsterklick: {action} {}", config.bluetooth.device))
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

fn agents(agents: Agents, has_click: bool) -> String {
    let mut rows = vec![
        (agents.waiting, "waiting for you", theme::YELLOW),
        (agents.working, "working", theme::LAVENDER),
        (agents.subagents, "subagents working", theme::SUBTEXT0),
        (agents.done, "done, not seen yet", theme::GREEN),
        (agents.failed, "failed, not seen yet", theme::RED),
    ];
    rows.retain(|(count, ..)| *count > 0);
    let Some(most) = rows.iter().map(|(count, ..)| *count).max() else {
        return "No agent is working".into();
    };
    let digits = most.to_string().len().max(2);
    let mut lines: Vec<_> =
        rows.iter().map(|(count, what, color)| span(&format!("{count:>digits$}  {what}"), *color)).collect();
    if agents.waiting > 0 && has_click {
        lines.push(String::new());
        lines.push(span("Click to go to the one that has waited longest", theme::SUBTEXT0));
    }
    lines.join("\n")
}

fn queue(queue: &Queue) -> String {
    if let Some(recovery) = queue.recovery() {
        return format!("{}\n\n{}", span(queue.word(), queue.color()), span(recovery, theme::SUBTEXT0));
    }
    let label = |text: &str| span(&format!("{text:<6}"), theme::SUBTEXT0);
    let mut lines = vec![match queue.holder {
        Holder::Free => label("Now") + &span(queue.word(), queue.color()),
        _ => {
            let word = span(&format!("{:<16}", queue.word()), queue.color());
            label("Now") + &word + &span(&format!("{:>8}", clock(queue.age)), theme::SUBTEXT0)
        }
    }];
    let mut position = 0;
    for &(kind, count) in &queue.next {
        let first = position + 1;
        position += count;
        let place = if first == position { first.to_string() } else { format!("{first}–{position}") };
        let head = label(if first == 1 { "Next" } else { "" });
        lines.push(head + &span(&format!("{place}. {}", Kind::word(kind)), theme::TEXT));
    }
    if queue.waiting > position {
        lines.push(label("") + &span(&format!("+ {} more", queue.waiting - position), theme::SUBTEXT0));
    }
    lines.join("\n")
}

/// Veckan börjar på söndag, som i Waybar med `en_US`.
fn calendar(today: NaiveDate) -> String {
    let first = today.with_day(1).unwrap_or(today);
    let days = today.num_days_in_month();
    let offset = first.weekday().num_days_from_sunday();
    let mut grid = String::from("Su Mo Tu We Th Fr Sa\n");
    grid.push_str(&"   ".repeat(offset as usize));
    for day in 1..=u32::from(days) {
        if day == today.day() {
            grid.push_str(&format!("<span color='{}'><b><u>{day:2}</u></b></span>", theme::MAUVE.hex()));
        } else {
            grid.push_str(&format!("{day:2}"));
        }
        if day < u32::from(days) {
            grid.push(if (offset + day).is_multiple_of(7) { '\n' } else { ' ' });
        }
    }
    let title = today.format("%Y %B");
    format!("<span size='125%'>{title}</span>\n<span size='88%'>{grid}</span>")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(markup: &str) -> String {
        let (_, text, _) = pango::parse_markup(markup, '\0').expect("giltig uppmärkning");
        text.to_string()
    }

    #[test]
    fn calendar_for_december_2026() {
        let text = plain(&calendar(NaiveDate::from_ymd_opt(2026, 12, 27).unwrap()));
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], "2026 December");
        assert_eq!(lines[2], "       1  2  3  4  5");
        assert_eq!(lines[6], "27 28 29 30 31");
        assert_eq!(lines.len(), 7);
    }

    #[test]
    fn calendar_when_the_month_fills_its_last_week() {
        // Februari 2026 börjar på en söndag och har exakt fyra veckor.
        let text = plain(&calendar(NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()));
        assert_eq!(text.lines().count(), 6);
        assert_eq!(text.lines().last(), Some("22 23 24 25 26 27 28"));
    }

    #[test]
    fn queue_lists_who_is_next() {
        let status = Queue {
            holder: Holder::Busy(Kind::Llm),
            age: 63,
            stalled: false,
            waiting: 5,
            next: vec![(Kind::Comfy, 1), (Kind::Imagine, 2)],
        };
        let expected = "Now   LLM                 1:03\nNext  1. ComfyUI\n      2–3. Imagine\n      + 2 more";
        assert_eq!(plain(&queue(&status)), expected);
    }

    #[test]
    fn queue_says_how_to_recover() {
        assert_eq!(plain(&queue(&Queue::plain(Holder::Off))), "Proxy off\n\nStart it with ./start-proxy.sh");
    }

    #[test]
    fn bluetooth_mentions_the_click_only_if_there_is_one() {
        let state = State { bluetooth: Bluetooth::Disconnected, ..State::default() };
        let mut config = Config::default();
        assert_eq!(bluetooth(&state, &config).unwrap(), "Ingen Bluetooth-enhet är ansluten");
        config.commands.bluetooth = "x".into();
        config.bluetooth.device = "OpenRun Pro 2".into();
        assert!(bluetooth(&state, &config).unwrap().ends_with("Vänsterklick: anslut OpenRun Pro 2"));
    }

    #[test]
    fn agents_are_listed_only_where_there_are_some() {
        let some = Agents { waiting: 1, working: 3, subagents: 4, done: 1, failed: 0 };
        let rows = " 1  waiting for you\n 3  working\n 4  subagents working\n 1  done, not seen yet";
        let click = "\n\nClick to go to the one that has waited longest";
        assert_eq!(plain(&agents(some, true)), format!("{rows}{click}"));
        assert_eq!(plain(&agents(some, false)), rows);
        let failed = Agents { working: 120, failed: 2, ..Agents::default() };
        assert_eq!(plain(&agents(failed, true)), "120  working\n  2  failed, not seen yet");
        assert_eq!(plain(&agents(Agents::default(), true)), "No agent is working");
    }

    #[test]
    fn agents_have_a_tooltip_only_when_ttymux_runs() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let mut state =
            State { agents: Some(Agents { waiting: 1, ..Agents::default() }), ..State::default() };
        let mut config = Config::default();
        let text = |state: &State, config: &Config| markup(&Target::Agents, state, config, today);
        assert!(text(&state, &config).unwrap().contains("Click to go"));
        config.commands.agents = " ".into();
        assert!(!text(&state, &config).unwrap().contains("Click to go"));
        state.agents = None;
        assert_eq!(text(&state, &config), None);
    }

    #[test]
    fn long_waits_show_hours() {
        assert_eq!((clock(59), clock(3723)), ("0:59".into(), "1:02:03".into()));
    }
}
