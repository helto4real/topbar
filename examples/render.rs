//! Ritar baren i några lägen till PNG-filer, för att jämföra med `mockups/index.html`.
//!
//!     cargo run --features png --example render -- KATALOG [SKALA]

use cairo::{Context, Format, ImageSurface};
use chrono::NaiveDate;
use std::{env, error::Error, fs::File, path::PathBuf};
use topbar::{
    config::Config,
    render::{self, Scene, Target, Tooltip},
    state::{
        Agents, Audio, Bluetooth, Gpu, Holder, Kind, Meter, Queue, State, System, Temperature, Update, Usage,
        Workspace,
    },
    tooltip,
};

const WIDTH: f64 = 3072.0;

fn main() -> Result<(), Box<dyn Error>> {
    let dir = PathBuf::from(env::args_os().nth(1).ok_or("ange en katalog")?);
    let scale = env::args().nth(2).map_or(Ok(1.25), |scale| scale.parse())?;
    let mut config = Config::load("config.example.toml".as_ref())?;
    config.commands.unload = "true".into();
    let now = NaiveDate::from_ymd_opt(2026, 12, 27).and_then(|d| d.and_hms_opt(18, 44, 0)).ok_or("tid")?;

    let rest = Queue::plain(Holder::Free);
    let llm = Queue {
        holder: Holder::Busy(Kind::Llm),
        age: 63,
        stalled: false,
        waiting: 3,
        next: vec![(Kind::Comfy, 1), (Kind::Imagine, 2)],
    };
    let idle = Queue { age: 12, ..Queue::plain(Holder::Idle(Kind::Llm)) };
    let failed = Queue { waiting: 1, ..Queue::plain(Holder::Failed) };
    let nobody = Agents::default();
    let work = Agents { working: 3, subagents: 4, ..nobody };
    let asks = Agents { waiting: 1, done: 1, ..work };
    let stuck = Agents { waiting: 2, failed: 1, ..nobody };
    // cpu, temperatur, minne, gpu, vram, disk
    let calm = ([3, 34], 15.4, 0, 3.1, 28);
    let scenes = [
        ("vila", calm, rest.clone(), nobody, 1),
        ("llm", ([14, 48], 22.6, 87, 12.9, 28), llm, work, 2),
        ("urladdning", ([3, 34], 22.6, 0, 12.9, 28), idle, asks, 2),
        ("rott", ([99, 91], 58.9, 99, 15.6, 9), failed, stuck, 1),
    ];
    for (name, busy, queue, agents, active) in scenes {
        let mut state =
            State { bluetooth: Bluetooth::Disconnected, agents: Some(agents), ..State::default() };
        state.workspaces = ["DEV", "WWW", "CHAT", "DOC", "TASKS"]
            .iter()
            .zip(1..)
            .map(|(name, id)| Workspace {
                id,
                name: (*name).into(),
                active: id == active,
                urgent: id == 3 && active == 1 && busy != calm,
            })
            .collect();
        state.audio = Some(Audio { percent: 54, muted: false, bluetooth: false });
        for second in 0..60 {
            let late = second >= 46;
            feed(&mut state, if late { busy } else { calm }, second);
            state.queue = if late { queue.clone() } else { rest.clone() };
        }
        let hover = if name == "urladdning" { Target::Unload } else { Target::Workspace(4) };
        let scene = Scene { state: &state, config: &config, now, hover: Some(&hover), width: WIDTH, scale };
        save(&dir.join(format!("{name}.png")), (WIDTH, 32.0), scale, |cr| drop(render::bar(cr, &scene)))?;
        for (tip, target) in [
            ("agenter", Target::Agents),
            ("klocka", Target::Clock),
            ("ko", Target::Queue),
            ("knapp", Target::Unload),
            ("cpu", Target::Meter(Meter::Cpu)),
        ] {
            let markup = tooltip::markup(&target, &state, &config, now.date()).ok_or("text")?;
            let tooltip = Tooltip::new(markup, &config.font, scale);
            let size = (f64::from(tooltip.width), f64::from(tooltip.height));
            save(&dir.join(format!("{name}-{tip}.png")), size, scale, |cr| tooltip.draw(cr, scale))?;
        }
    }
    Ok(())
}

type Load = ([u32; 2], f64, u32, f64, u32);

fn feed(state: &mut State, ([cpu, celsius], memory, gpu, vram, disk): Load, second: u32) {
    let bytes = |gib: f64| (gib * f64::from(1 << 30)) as u64;
    let wobble = [0, 2, 1, 4, 1, 0, 3][second as usize % 7];
    state.apply(Update::Gpu(Some(Gpu {
        usage: if gpu > 0 { gpu.saturating_sub(wobble) } else { 0 },
        memory: Usage { used: bytes(vram), total: bytes(16.0) },
    })));
    state.apply(Update::Tick(System {
        cpu: Some(cpu.saturating_sub(wobble)),
        temperature: Some(Temperature { celsius, sensor: "coretemp, Package id 0".into() }),
        memory: Some(Usage { used: bytes(memory), total: bytes(62.2) }),
        disk: Some(disk),
    }));
}

fn save(
    path: &PathBuf,
    (width, height): (f64, f64),
    scale: f64,
    draw: impl FnOnce(&Context),
) -> Result<(), Box<dyn Error>> {
    let image = ImageSurface::create(Format::ARgb32, (width * scale) as i32, (height * scale) as i32)?;
    let cr = Context::new(&image)?;
    cr.scale(scale, scale);
    draw(&cr);
    drop(cr);
    image.write_to_png(&mut File::create(path)?)?;
    Ok(())
}
