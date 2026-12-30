//! Wayland-delen: en yta per skärm, en hjälpruta, och pekaren.

use crate::{
    command,
    config::{Commands, Config},
    render::{self, HEIGHT, Hit, Scene, TOOLTIP_GAP, Target, Tooltip, target_at, whole_step},
    sources::{self, agents, hyprland, system::DiskPath},
    state::{Meter, State, Update},
    tooltip,
};
use cairo::{Context, Format, ImageSurface};
use calloop::{
    EventLoop, LoopHandle, LoopSignal, RegistrationToken,
    channel::{self, Event},
    signals::{Signal, Signals},
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use chrono::Local;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{
            AxisScroll, BTN_LEFT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec,
            ThemedPointer,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        xdg::{
            XdgPositioner, XdgShell,
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::{
    error::Error,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{
        wl_output::{self, WlOutput},
        wl_pointer::WlPointer,
        wl_seat::WlSeat,
        wl_shm,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
            wp_fractional_scale_v1::{self, WpFractionalScaleV1},
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::shell::client::xdg_positioner::{Anchor as PopupAnchor, Gravity},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HOVER_DELAY: Duration = Duration::from_millis(350);
/// En yta som compositorn stängde får en ny chans efter så här lång tid.
const REOPEN_AFTER: Duration = Duration::from_secs(1);
/// Skalan räknas i 120-delar i protokollet.
const SCALE_UNIT: u32 = 120;
/// Ett hack på hjulet i `value120`, och ungefär lika långt på en styrplatta.
const WHEEL_STEP: f64 = 120.0;
const TOUCH_STEP: f64 = 15.0;
/// Bredden på rutorna som jämförs för att hitta vad som har ändrats.
const TILE: usize = 64;

struct Bar {
    output: WlOutput,
    layer: LayerSurface,
    viewport: WpViewport,
    fractional: WpFractionalScaleV1,
    scale: u32,
    /// Okänd tills compositorn har svarat.
    width: Option<u32>,
    /// En bild är på väg och compositorn säger till när nästa får komma. Är baren skymd
    /// kommer inget besked, och då ritas inget i onödan.
    waiting: bool,
    dirty: bool,
    hits: Vec<Hit>,
    canvas: Option<Canvas>,
}

impl Bar {
    fn scale(&self) -> f64 {
        f64::from(self.scale) / f64::from(SCALE_UNIT)
    }

    /// Ytan görs lite högre än baren om det behövs för att den ska bli hela skärmpixlar.
    /// 30 vid skala 1,25 vore 37,5 och skulle bli suddigt. Det extra är genomskinligt.
    fn height(&self) -> u32 {
        HEIGHT.next_multiple_of(whole_step(self.scale()))
    }

    fn close(self) {
        self.fractional.destroy();
        self.viewport.destroy();
    }
}

struct Canvas {
    image: ImageSurface,
    size: (usize, usize),
    /// Det som syns på skärmen nu. Tomt tvingar fram en hel ny bild.
    shown: Vec<u8>,
}

struct Tip {
    popup: Popup,
    viewport: WpViewport,
    card: Card,
    /// Compositorn har svarat, så det går att rita.
    ready: bool,
}

/// Vad en hjälpruta ska visa, och var.
struct Card {
    target: Target,
    markup: String,
    content: Tooltip,
    place: (i32, i32),
    scale: f64,
}

impl Tip {
    fn close(self) {
        self.viewport.destroy();
    }
}

struct Hover {
    surface: WlSurface,
    x: f64,
    target: Option<Target>,
    /// Pekaren visar en hand.
    clickable: bool,
}

struct App {
    config: Config,
    config_path: PathBuf,
    disk: DiskPath,
    /// Når källan som räknar agenter.
    agents: agents::Control,
    /// Senaste klicket på roboten.
    visit: Option<agents::Visit>,
    state: State,

    bars: Vec<Bar>,
    /// Dold med SIGUSR1, som i Waybar.
    hidden: bool,
    tip: Option<Tip>,
    tip_timer: Option<RegistrationToken>,
    hover: Option<Hover>,
    scrolled: f64,
    pointer: Option<(WlSeat, ThemedPointer)>,

    updates: channel::Sender<Update>,
    signal: LoopSignal,
    handle: LoopHandle<'static, App>,
    qh: QueueHandle<App>,
    conn: Connection,
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    layers: LayerShell,
    xdg: XdgShell,
    shm: Shm,
    pool: SlotPool,
    viewporter: WpViewporter,
    fractional: WpFractionalScaleManagerV1,
}

pub fn run(config_path: PathBuf) -> Result<()> {
    let config = Config::load(&config_path).unwrap_or_else(|e| {
        complain(&format!("Fel i inställningarna, använder förvalen.\n{e}"));
        Config::default()
    });
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let mut events = EventLoop::<App>::try_new()?;
    let handle = events.handle();

    // Måste blockeras innan några trådar startas.
    let signals =
        Signals::new(&[Signal::SIGUSR1, Signal::SIGUSR2, Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP])?;
    handle.insert_source(signals, |event, _, app| match event.signal() {
        Signal::SIGUSR1 => app.toggle(),
        Signal::SIGUSR2 => app.reload(),
        _ => app.signal.stop(),
    })?;

    let shm = Shm::bind(&globals, &qh)?;
    let disk = Arc::new(Mutex::new(config.disk.path.clone()));
    let (agents, counting) = agents::source(&config.agents.command)?;
    let (updates, inbox) = channel::channel();
    let mut app = App {
        config,
        config_path,
        disk: Arc::clone(&disk),
        agents,
        visit: None,
        state: State::default(),
        bars: Vec::new(),
        hidden: false,
        tip: None,
        tip_timer: None,
        hover: None,
        scrolled: 0.0,
        pointer: None,
        updates: updates.clone(),
        signal: events.get_signal(),
        handle: handle.clone(),
        qh: qh.clone(),
        conn: conn.clone(),
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        layers: LayerShell::bind(&globals, &qh)?,
        xdg: XdgShell::bind(&globals, &qh)?,
        pool: SlotPool::new(4096 * 40 * 4 * 2, &shm)?,
        shm,
        viewporter: globals.bind(&qh, 1..=1, NoEvents)?,
        fractional: globals.bind(&qh, 1..=1, NoEvents)?,
    };

    handle.insert_source(inbox, |event, _, app| {
        if let Event::Msg(update) = event {
            app.state.apply(update);
            app.redraw();
        }
    })?;
    sources::start(&updates, disk, counting)?;

    // Skärmar och möss dyker upp som händelser, även de som redan finns.
    WaylandSource::new(conn, queue).insert(handle)?;
    events.run(None, &mut app, |_| {})?;
    Ok(())
}

/// Baren startas oftast utan terminal, så felet måste synas någon annanstans också.
fn complain(message: &str) {
    eprintln!("topbar: {message}");
    if let Ok(mut child) = Command::new("notify-send").args(["-u", "critical", "topbar", message]).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

impl App {
    fn reload(&mut self) {
        match Config::load(&self.config_path) {
            Ok(config) => {
                self.disk.lock().unwrap_or_else(PoisonError::into_inner).clone_from(&config.disk.path);
                self.agents.set(&config.agents.command);
                if config.commands.agents != self.config.commands.agents {
                    self.visit = None;
                }
                self.config = config;
                self.redraw();
            }
            Err(e) => complain(&format!("Fel i inställningarna, behåller de gamla.\n{e}")),
        }
    }

    fn toggle(&mut self) {
        self.hidden = !self.hidden;
        if self.hidden {
            self.hide_tip();
            self.hover = None;
            self.bars.drain(..).for_each(Bar::close);
        } else {
            self.add_missing_bars();
        }
    }

    fn add_missing_bars(&mut self) {
        for output in self.outputs.outputs().collect::<Vec<_>>() {
            self.add_bar(output);
        }
    }

    fn add_bar(&mut self, output: WlOutput) {
        if self.hidden || self.bars.iter().any(|bar| bar.output == output) {
            return;
        }
        // Compositorns egen siffra kommer strax. Det här slipper en första bild i fel storlek.
        let scale = self
            .outputs
            .info(&output)
            .and_then(|info| {
                let mode = info.modes.iter().find(|mode| mode.current)?.dimensions;
                let (w, h) = info.logical_size?;
                let ratio = f64::from(mode.0.max(mode.1)) / f64::from(w.max(h));
                Some((ratio * f64::from(SCALE_UNIT)).round() as u32)
            })
            .filter(|scale| (60..=960).contains(scale))
            .unwrap_or(SCALE_UNIT);
        let surface = self.compositor.create_surface(&self.qh);
        let viewport = self.viewporter.get_viewport(&surface, &self.qh, NoEvents);
        let fractional = self.fractional.get_fractional_scale(&surface, &self.qh, Scale(surface.clone()));
        if let Ok(region) = Region::new(&self.compositor) {
            region.add(0, 0, i32::MAX, HEIGHT as i32);
            surface.set_input_region(Some(region.wl_region()));
        }
        // Samma lager som Waybar: fönster i fullskärm täcker baren.
        let layer =
            self.layers.create_layer_surface(&self.qh, surface, Layer::Bottom, Some("topbar"), Some(&output));
        let bar = Bar {
            output,
            layer,
            viewport,
            fractional,
            scale,
            width: None,
            waiting: false,
            dirty: false,
            hits: Vec::new(),
            canvas: None,
        };
        bar.layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
        bar.layer.set_size(0, bar.height());
        bar.layer.set_exclusive_zone(HEIGHT as i32);
        bar.layer.commit();
        self.bars.push(bar);
    }

    fn remove_bar(&mut self, index: usize) {
        let bar = self.bars.remove(index);
        if self.hover.as_ref().is_some_and(|hover| hover.surface == *bar.layer.wl_surface()) {
            self.hide_tip();
            self.hover = None;
        }
        bar.close();
    }

    fn bar(&self, surface: &WlSurface) -> Option<usize> {
        self.bars.iter().position(|bar| bar.layer.wl_surface() == surface)
    }

    fn redraw(&mut self) {
        for index in 0..self.bars.len() {
            self.draw(index);
        }
        self.point();
        self.refresh_tip();
    }

    fn draw(&mut self, index: usize) {
        if self.bars[index].waiting {
            self.bars[index].dirty = true;
        } else if let Err(e) = self.try_draw(index) {
            eprintln!("topbar: kunde inte rita: {e}");
        }
    }

    fn try_draw(&mut self, index: usize) -> Result<()> {
        let bar = &mut self.bars[index];
        let Some(width) = bar.width else { return Ok(()) };
        bar.dirty = false;
        let (scale, height) = (bar.scale(), bar.height());
        let pixels = |v: u32| (f64::from(v) * scale).round() as usize;
        let size = (pixels(width), pixels(height));
        if bar.canvas.as_ref().is_none_or(|canvas| canvas.size != size) {
            let image = ImageSurface::create(Format::ARgb32, size.0 as i32, size.1 as i32)?;
            bar.canvas = Some(Canvas { image, size, shown: Vec::new() });
        }
        let Some(canvas) = &mut bar.canvas else { return Ok(()) };

        let surface = bar.layer.wl_surface();
        let hover = self.hover.as_ref().filter(|hover| hover.surface == *surface);
        let scene = Scene {
            state: &self.state,
            config: &self.config,
            now: Local::now().naive_local(),
            hover: hover.and_then(|hover| hover.target.as_ref()),
            width: f64::from(width),
            scale,
        };
        bar.hits = {
            let cr = Context::new(&canvas.image)?;
            cr.scale(scale, scale);
            render::bar(&cr, &scene)
        };
        let stride = canvas.image.stride() as usize;
        let data = canvas.image.data()?;
        let changed = changed_columns(&canvas.shown, &data, size, stride);
        if changed.is_empty() {
            return Ok(());
        }
        let (buffer, memory) =
            self.pool.create_buffer(size.0 as i32, size.1 as i32, stride as i32, wl_shm::Format::Argb8888)?;
        memory[..data.len()].copy_from_slice(&data);
        canvas.shown.clear();
        canvas.shown.extend_from_slice(&data);
        for (left, right) in changed {
            surface.damage_buffer(left as i32, 0, (right - left) as i32, size.1 as i32);
        }
        bar.viewport.set_destination(width as i32, height as i32);
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        buffer.attach_to(surface)?;
        surface.commit();
        bar.waiting = true;
        Ok(())
    }

    /// Ny storlek eller skala: allt ska ritas om direkt.
    fn resized(&mut self, index: usize) {
        self.bars[index].canvas = None;
        self.bars[index].waiting = false;
        self.draw(index);
    }

    // ---- Pekaren ----

    /// Räknar om vad som ligger under pekaren. Modulerna kan ha flyttat sig sedan sist.
    fn point(&mut self) {
        let Some(hover) = &self.hover else { return };
        let Some(index) = self.bar(&hover.surface) else { return };
        let target = target_at(&self.bars[index].hits, hover.x).map(|hit| hit.target.clone());
        let clickable = target.as_ref().is_some_and(|target| self.clickable(target));
        let (moved, changed) = (target != hover.target, clickable != hover.clickable);
        if let Some(hover) = &mut self.hover {
            hover.target.clone_from(&target);
            hover.clickable = clickable;
        }
        // Urladdningsknappen kan tändas och släckas medan pekaren står still.
        if moved || changed {
            self.set_cursor(clickable);
        }
        if !moved {
            return;
        }
        self.scrolled = 0.0;
        self.draw(index);
        self.cancel_timer();
        let tells = target.is_some_and(|target| self.markup(&target).is_some());
        if !tells {
            self.hide_tip();
        } else if self.tip.is_some() {
            self.refresh_tip();
        } else {
            let timer = self.handle.insert_source(Timer::from_duration(HOVER_DELAY), |_, _, app| {
                app.tip_timer = None;
                app.show_tip();
                TimeoutAction::Drop
            });
            self.tip_timer = timer.ok();
        }
    }

    fn set_cursor(&self, clickable: bool) {
        if let Some((_, pointer)) = &self.pointer {
            let icon = if clickable { CursorIcon::Pointer } else { CursorIcon::Default };
            let _ = pointer.set_cursor(&self.conn, icon);
        }
    }

    fn clickable(&self, target: &Target) -> bool {
        match target {
            Target::Workspace(_) => true,
            Target::Unload => self.state.unload_blocked().is_none(),
            _ => !click_command(target, &self.config.commands).trim().is_empty(),
        }
    }

    fn click(&mut self) {
        let Some(target) = self.hover.as_ref().and_then(|hover| hover.target.clone()) else { return };
        match target {
            Target::Workspace(id) => {
                let workspace = self.state.workspaces.iter().find(|workspace| workspace.id == id);
                if let Some(Err(e)) = workspace.map(hyprland::focus_workspace) {
                    eprintln!("topbar: kunde inte byta skrivbord: {e}");
                }
            }
            Target::Unload => self.unload(),
            Target::Agents => self.visit(),
            _ => command::run(click_command(&target, &self.config.commands)),
        }
    }

    /// Går till agenten som har väntat längst. Ett klick till medan det pågår gör ingenting.
    fn visit(&mut self) {
        let line = &self.config.commands.agents;
        if line.trim().is_empty() || self.visit.as_ref().is_some_and(|visit| !visit.is_over()) {
            return;
        }
        self.visit = agents::Visit::start(line, hyprland::focus_window)
            .inspect_err(|e| eprintln!("topbar: could not go to the agent: {e}"))
            .ok();
    }

    fn unload(&mut self) {
        if self.state.unload_blocked().is_some() {
            return;
        }
        self.state.unloading = true;
        let updates = self.updates.clone();
        command::run_then(&self.config.commands.unload, move |result| {
            if let Err(e) = result {
                complain(&format!("Modellen laddades inte ur.\n{e}"));
            }
            let _ = updates.send(Update::Unloaded);
        });
        self.redraw();
    }

    fn scroll(&mut self, axis: &AxisScroll) {
        let on_volume = self.hover.as_ref().is_some_and(|h| h.target == Some(Target::Meter(Meter::Volume)));
        if !on_volume {
            return;
        }
        for _ in 0..wheel_steps(&mut self.scrolled, axis).unsigned_abs() {
            let up = axis_length(axis) < 0.0;
            let commands = &self.config.commands;
            command::run(if up { &commands.volume_up } else { &commands.volume_down });
        }
    }

    // ---- Hjälprutan ----

    fn markup(&self, target: &Target) -> Option<String> {
        tooltip::markup(target, &self.state, &self.config, Local::now().date_naive())
    }

    fn cancel_timer(&mut self) {
        if let Some(timer) = self.tip_timer.take() {
            self.handle.remove(timer);
        }
    }

    fn hide_tip(&mut self) {
        self.cancel_timer();
        if let Some(tip) = self.tip.take() {
            tip.close();
        }
    }

    /// Hjälprutan för det som pekaren är på, och vilken bar den hör till.
    fn describe(&self) -> Option<(usize, Card)> {
        let hover = self.hover.as_ref()?;
        let index = self.bar(&hover.surface)?;
        let bar = &self.bars[index];
        let hit = target_at(&bar.hits, hover.x)?;
        let markup = self.markup(&hit.target)?;
        let scale = bar.scale();
        let content = Tooltip::new(markup.clone(), &self.config.font, scale);
        let place = tip_place(hit, content.width, bar.width?, scale);
        Some((index, Card { target: hit.target.clone(), markup, content, place, scale }))
    }

    fn positioner(&self, card: &Card) -> Result<XdgPositioner> {
        let positioner = XdgPositioner::new(&self.xdg)?;
        positioner.set_size(card.content.width as i32, card.content.height as i32);
        positioner.set_anchor_rect(card.place.0, 0, 1, 1);
        positioner.set_anchor(PopupAnchor::TopLeft);
        positioner.set_gravity(Gravity::BottomRight);
        positioner.set_offset(0, card.place.1);
        Ok(positioner)
    }

    fn show_tip(&mut self) {
        let Some((index, card)) = self.describe() else { return };
        let open = || -> Result<(Popup, WpViewport)> {
            let positioner = self.positioner(&card)?;
            let surface = self.compositor.create_surface(&self.qh);
            // Rutan får aldrig fånga pekaren.
            surface.set_input_region(Some(Region::new(&self.compositor)?.wl_region()));
            let viewport = self.viewporter.get_viewport(&surface, &self.qh, NoEvents);
            let popup = Popup::from_surface(None, &positioner, &self.qh, surface, &self.xdg)?;
            self.bars[index].layer.get_popup(popup.xdg_popup());
            popup.wl_surface().commit();
            Ok((popup, viewport))
        };
        match open() {
            Ok((popup, viewport)) => {
                self.hide_tip();
                self.tip = Some(Tip { popup, viewport, card, ready: false });
            }
            Err(e) => eprintln!("topbar: kunde inte visa hjälprutan: {e}"),
        }
    }

    /// Håller en öppen ruta färsk, och flyttar den om pekaren har bytt modul.
    fn refresh_tip(&mut self) {
        let Some(tip) = &self.tip else { return };
        let Some((_, card)) = self.describe() else {
            return self.hide_tip();
        };
        let old = &tip.card;
        if (&card.target, &card.markup, card.place) == (&old.target, &old.markup, old.place) {
            return;
        }
        let shape = |card: &Card| (card.content.width, card.content.height, card.place);
        let positioner = if shape(&card) == shape(old) { None } else { self.positioner(&card).ok() };
        let Some(tip) = &mut self.tip else { return };
        tip.card = card;
        match positioner {
            // Compositorn svarar med en ny storlek, och då ritas innehållet.
            Some(positioner) => tip.popup.reposition(&positioner, 0),
            None => self.draw_tip(),
        }
    }

    fn draw_tip(&mut self) {
        let Some(tip) = self.tip.as_ref().filter(|tip| tip.ready) else { return };
        let Card { content, scale, .. } = &tip.card;
        let pixels = |v: u32| (f64::from(v) * scale).round() as i32;
        let size = (pixels(content.width), pixels(content.height));
        let mut draw = || -> Result<()> {
            let mut image = ImageSurface::create(Format::ARgb32, size.0, size.1)?;
            {
                let cr = Context::new(&image)?;
                cr.scale(*scale, *scale);
                content.draw(&cr, *scale);
            }
            let stride = image.stride();
            let data = image.data()?;
            let (buffer, memory) =
                self.pool.create_buffer(size.0, size.1, stride, wl_shm::Format::Argb8888)?;
            memory[..data.len()].copy_from_slice(&data);
            let surface = tip.popup.wl_surface();
            tip.viewport.set_destination(content.width as i32, content.height as i32);
            surface.damage_buffer(0, 0, size.0, size.1);
            buffer.attach_to(surface)?;
            surface.commit();
            Ok(())
        };
        if let Err(e) = draw() {
            eprintln!("topbar: kunde inte rita hjälprutan: {e}");
        }
    }
}

fn click_command<'a>(target: &Target, commands: &'a Commands) -> &'a str {
    match target {
        Target::Meter(Meter::Volume) => &commands.volume,
        Target::Meter(Meter::Cpu) => &commands.cpu,
        Target::Meter(Meter::Gpu) => &commands.gpu,
        Target::Meter(Meter::Vram) => &commands.vram,
        Target::Bluetooth => &commands.bluetooth,
        Target::Unload => &commands.unload,
        Target::Agents => &commands.agents,
        Target::Meter(Meter::Disk | Meter::Temperature | Meter::Memory)
        | Target::Workspace(_)
        | Target::Clock
        | Target::Queue => "",
    }
}

/// Mitt under modulen, men aldrig utanför skärmen. På hela skärmpixlar, så att texten blir skarp.
fn tip_place(hit: &Hit, tip: u32, bar: u32, scale: f64) -> (i32, i32) {
    let step = whole_step(scale);
    let grid = |v: f64| ((v / f64::from(step)).round() * f64::from(step)) as i32;
    let margin = step.max(4);
    let last = f64::from(bar) - f64::from(tip) - f64::from(margin);
    let x = ((hit.left + hit.right - f64::from(tip)) / 2.0).min(last).max(f64::from(margin));
    (grid(x), (HEIGHT + TOOLTIP_GAP).next_multiple_of(step) as i32)
}

/// Hur långt det rullades, i hack. Negativt är uppåt.
fn axis_length(axis: &AxisScroll) -> f64 {
    if axis.value120 != 0 {
        f64::from(axis.value120) / WHEEL_STEP
    } else if axis.discrete != 0 {
        f64::from(axis.discrete)
    } else {
        axis.absolute / TOUCH_STEP
    }
}

/// Hela hack som har samlats ihop. Resten sparas till nästa gång, om riktningen är densamma.
fn wheel_steps(scrolled: &mut f64, axis: &AxisScroll) -> i32 {
    let length = axis_length(axis);
    if length * *scrolled < 0.0 {
        *scrolled = 0.0;
    }
    *scrolled += length;
    let whole = scrolled.trunc();
    *scrolled -= whole;
    if axis.stop {
        *scrolled = 0.0;
    }
    whole as i32
}

/// Vilka kolumner som skiljer sig från förra bilden, som [vänster, höger) i pixlar.
fn changed_columns(
    old: &[u8],
    new: &[u8],
    (width, height): (usize, usize),
    stride: usize,
) -> Vec<(usize, usize)> {
    if old.len() != new.len() {
        return vec![(0, width)];
    }
    let mut changed: Vec<(usize, usize)> = Vec::new();
    for left in (0..width).step_by(TILE) {
        let right = (left + TILE).min(width);
        let differs = (0..height).any(|row| {
            let part = row * stride + left * 4..row * stride + right * 4;
            old[part.clone()] != new[part]
        });
        match changed.last_mut() {
            Some(last) if differs && last.1 == left => last.1 = right,
            _ if differs => changed.push((left, right)),
            _ => {}
        }
    }
    changed
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(index) = self.bar(layer.wl_surface()) {
            self.remove_bar(index);
        }
        // Oftast försvann skärmen. Finns den kvar ska baren tillbaka.
        let _ = self.handle.insert_source(Timer::from_duration(REOPEN_AFTER), |_, _, app| {
            app.add_missing_bars();
            TimeoutAction::Drop
        });
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(index) = self.bar(layer.wl_surface()) else { return };
        let bar = &mut self.bars[index];
        let logical = self.outputs.info(&bar.output).and_then(|info| info.logical_size);
        bar.width = match configure.new_size.0 {
            0 => logical.map(|(width, _)| width as u32),
            width => Some(width),
        };
        self.resized(index);
    }
}

impl PopupHandler for App {
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup, _: PopupConfigure) {
        if let Some(tip) = self.tip.as_mut().filter(|tip| tip.popup == *popup) {
            tip.ready = true;
            self.draw_tip();
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.tip.as_ref().is_some_and(|tip| tip.popup == *popup) {
            self.hide_tip();
        }
    }
}

/// Krävs av verktygslådan för att få göra hjälprutor. Baren har inga vanliga fönster.
impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {}

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, _: WindowConfigure, _: u32) {}
}

impl CompositorHandler for App {
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        let Some(index) = self.bar(surface) else { return };
        self.bars[index].waiting = false;
        if self.bars[index].dirty {
            self.draw(index);
            self.point();
        }
    }

    // Skalan kommer genom fractional-scale i stället.
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: i32) {}

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.add_bar(output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        if let Some(index) = self.bars.iter().position(|bar| bar.output == output) {
            self.remove_bar(index);
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability != Capability::Pointer || self.pointer.is_some() {
            return;
        }
        let surface = self.compositor.create_surface(qh);
        let theme = ThemeSpec::default();
        match self.seats.get_pointer_with_theme::<_, ()>(qh, &seat, self.shm.wl_shm(), surface, theme) {
            Ok(pointer) => self.pointer = Some((seat, pointer)),
            Err(e) => eprintln!("topbar: musen går inte att läsa: {e}"),
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.as_ref().is_some_and(|(s, _)| *s == seat) {
            self.pointer = None;
            self.hover = None;
            self.hide_tip();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match &event.kind {
                PointerEventKind::Enter { .. } => {
                    self.set_cursor(false);
                    self.hover = Some(Hover {
                        surface: event.surface.clone(),
                        x: event.position.0,
                        target: None,
                        clickable: false,
                    });
                    self.point();
                }
                PointerEventKind::Motion { .. } => {
                    if let Some(hover) = self.hover.as_mut().filter(|h| h.surface == event.surface) {
                        hover.x = event.position.0;
                        self.point();
                    }
                }
                PointerEventKind::Leave { .. } => {
                    self.hide_tip();
                    self.hover = None;
                    if let Some(index) = self.bar(&event.surface) {
                        self.draw(index);
                    }
                }
                PointerEventKind::Press { button: BTN_LEFT, .. } => self.click(),
                PointerEventKind::Axis { vertical, .. } => self.scroll(vertical),
                _ => {}
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

/// För objekt som aldrig skickar några händelser.
struct NoEvents;

macro_rules! no_events {
    ($($proxy:ty),+) => {$(
        impl Dispatch2<$proxy, App> for NoEvents {
            fn event(
                &self,
                _: &mut App,
                _: &$proxy,
                _: <$proxy as Proxy>::Event,
                _: &Connection,
                _: &QueueHandle<App>,
            ) {
            }
        }
    )+};
}
no_events!(WpViewporter, WpViewport, WpFractionalScaleManagerV1);

struct Scale(WlSurface);

impl Dispatch2<WpFractionalScaleV1, App> for Scale {
    fn event(
        &self,
        app: &mut App,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(index) = app.bar(&self.0)
            && app.bars[index].scale != scale
            && scale > 0
        {
            let bar = &mut app.bars[index];
            bar.scale = scale;
            bar.layer.set_size(0, bar.height());
            app.hide_tip();
            app.resized(index);
        }
    }
}

smithay_client_toolkit::delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(value120: i32) -> AxisScroll {
        AxisScroll { value120, ..AxisScroll::default() }
    }

    #[test]
    fn one_notch_is_one_step_and_small_ones_add_up() {
        let mut rest = 0.0;
        assert_eq!(wheel_steps(&mut rest, &wheel(120)), 1);
        assert_eq!(wheel_steps(&mut rest, &wheel(-240)), -2);
        let steps: Vec<_> = (0..4).map(|_| wheel_steps(&mut rest, &wheel(-30))).collect();
        assert_eq!(steps, [0, 0, 0, -1]);
    }

    #[test]
    fn turning_back_starts_over() {
        let mut rest = 0.0;
        wheel_steps(&mut rest, &wheel(100));
        assert_eq!(wheel_steps(&mut rest, &wheel(-30)), 0);
        assert_eq!(wheel_steps(&mut rest, &wheel(-90)), -1);
    }

    #[test]
    fn tooltip_stays_on_screen_and_on_whole_pixels() {
        let hit = |left, right| Hit { left, right, target: Target::Clock };
        assert_eq!(tip_place(&hit(3000.0, 3072.0), 200, 3072, 1.25), (2868, 36));
        assert_eq!(tip_place(&hit(0.0, 20.0), 200, 3072, 1.25), (4, 36));
        let (x, _) = tip_place(&hit(1400.0, 1673.0), 100, 3072, 1.25);
        assert_eq!((x, x % 4), (1488, 0));
    }

    #[test]
    fn only_changed_tiles_are_redrawn() {
        let (width, height, stride) = (200, 2, 800);
        let old = vec![0; stride * height];
        let mut new = old.clone();
        assert_eq!(changed_columns(&old, &new, (width, height), stride), []);
        new[stride + 70 * 4] = 1;
        assert_eq!(changed_columns(&old, &new, (width, height), stride), [(64, 128)]);
        new[199 * 4] = 1;
        new[130 * 4] = 1;
        assert_eq!(changed_columns(&old, &new, (width, height), stride), [(64, 200)]);
        assert_eq!(changed_columns(&[], &new, (width, height), stride), [(0, 200)]);
    }

    #[test]
    fn same_clicks_as_in_waybar() {
        let commands = Commands { bluetooth: "bt".into(), ..Commands::default() };
        let command = |target| click_command(&target, &commands);
        assert!(command(Target::Meter(Meter::Volume)).contains("wiremix"));
        assert!(command(Target::Meter(Meter::Cpu)).contains("btop"));
        assert!(command(Target::Meter(Meter::Vram)).contains("nvtop"));
        assert_eq!(command(Target::Bluetooth), "bt");
        assert_eq!(command(Target::Meter(Meter::Memory)), "");
    }

    #[test]
    fn the_robot_can_be_clicked() {
        assert_eq!(click_command(&Target::Agents, &Commands::default()), "ttymux ctl next-agent");
    }
}
