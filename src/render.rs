//! Ritar baren och hjälprutorna. Vet inget om Wayland: samma läge ger alltid samma bild.
//!
//! Alla mått är logiska pixlar, samma som Waybar räknar i. Kanter avrundas till hela
//! skärmpixlar så att inget blir suddigt vid skala 1,25.

use crate::{
    config::Config,
    state::{HISTORY, Level, Meter, State},
    theme::{self, Color},
};
use cairo::{Antialias, Context, FontOptions, HintMetrics, HintStyle, LinearGradient};
use chrono::NaiveDateTime;
use pango::{FontDescription, Layout, Weight};
use std::f64::consts::{FRAC_PI_2, PI};

/// Samma höjd som Waybar hade.
pub const HEIGHT: u32 = 30;
/// Avståndet från baren till hjälprutan.
pub const TOOLTIP_GAP: u32 = 6;

/// Luften över och under modulerna.
const AIR: f64 = 3.0;
/// Modulernas underkant: linjen i botten är 1 px.
const FLOOR: f64 = HEIGHT as f64 - 1.0 - AIR;
const FONT_SIZE: f64 = 16.0;
/// Iosevka är exakt en halv kvadrat bred, så siffror kan få fast plats.
const DIGIT: f64 = FONT_SIZE / 2.0;
const GRAPH: f64 = 80.0;
const LEVEL_BOX: f64 = 32.0;
const VOLUME_ICON: f64 = 13.0;
const BUTTON: f64 = 22.0;

/// Det pekaren kan träffa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Workspace(i64),
    /// Agenterna i ttymux.
    Agents,
    Clock,
    /// Knappen som laddar ur modellen från GPU:n.
    Unload,
    Queue,
    Bluetooth,
    Meter(Meter),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub left: f64,
    pub right: f64,
    pub target: Target,
}

/// Vad som ligger under `x`. Hela höjden räknas, så det går att slå pekaren i skärmkanten.
pub fn target_at(hits: &[Hit], x: f64) -> Option<&Hit> {
    hits.iter().find(|hit| (hit.left..hit.right).contains(&x))
}

pub struct Scene<'a> {
    pub state: &'a State,
    pub config: &'a Config,
    pub now: NaiveDateTime,
    pub hover: Option<&'a Target>,
    /// Barens bredd i logiska pixlar.
    pub width: f64,
    pub scale: f64,
}

/// Modulerna till höger, i ordning från vänster.
#[derive(Clone, Copy)]
enum Module {
    Meter(Meter),
    Bluetooth,
    Gap,
    Unload,
    Queue,
}

const RIGHT: [Module; 12] = [
    Module::Meter(Meter::Volume),
    Module::Bluetooth,
    Module::Gap,
    Module::Meter(Meter::Disk),
    Module::Meter(Meter::Temperature),
    Module::Meter(Meter::Cpu),
    Module::Meter(Meter::Memory),
    Module::Gap,
    Module::Unload,
    Module::Queue,
    Module::Meter(Meter::Gpu),
    Module::Meter(Meter::Vram),
];

/// Ritar hela baren och berättar var allt hamnade.
pub fn bar(cr: &Context, scene: &Scene) -> Vec<Hit> {
    Bar { cr, scene, pen: Pen::new(cr, &scene.config.font, scene.scale) }.draw()
}

struct Bar<'a> {
    cr: &'a Context,
    scene: &'a Scene<'a>,
    pen: Pen<'a>,
}

impl Bar<'_> {
    fn draw(&self) -> Vec<Hit> {
        let (cr, pen, width) = (self.cr, &self.pen, self.scene.width);
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);

        let bottom = pen.snap(f64::from(HEIGHT));
        let line = pen.thickness(1.0);
        pen.fill(theme::CRUST, 1.0);
        pen.rect(0.0, 0.0, width, bottom);
        pen.fill(theme::SURFACE1, 1.0);
        pen.rect(0.0, bottom - line, width, bottom);

        let mut hits = Vec::new();
        let left = self.workspaces(&mut hits);
        let widths = RIGHT.map(|module| self.width_of(module));
        let start = width - widths.iter().sum::<f64>();
        let limit = self.clock(start, &mut hits);
        self.agents(left, limit, &mut hits);
        let mut x = start;
        for (module, width) in RIGHT.into_iter().zip(widths) {
            if width > 0.0 {
                self.module(module, x, width, &mut hits);
                x += width;
            }
        }
        hits
    }

    /// Svarar var skrivborden slutar.
    fn workspaces(&self, hits: &mut Vec<Hit>) -> f64 {
        let pen = &self.pen;
        let mut x = 6.0;
        for workspace in &self.scene.state.workspaces {
            let target = Target::Workspace(workspace.id);
            let label = pen.text(&self.scene.config.label(workspace.id, &workspace.name), false);
            let (left, right) = (x + 1.0, x + 1.0 + label.width + 20.0);
            let color = if workspace.active {
                let glow = LinearGradient::new(0.0, AIR, 0.0, FLOOR);
                let (r, g, b) = theme::MAUVE.rgb();
                glow.add_color_stop_rgba(0.0, r, g, b, 0.02);
                glow.add_color_stop_rgba(1.0, r, g, b, 0.24);
                let _ = self.cr.save();
                pen.round(left, AIR, right, FLOOR, 4.0);
                self.cr.clip();
                let _ = self.cr.set_source(&glow);
                let _ = self.cr.paint();
                pen.fill(theme::MAUVE, 1.0);
                pen.rect(left, FLOOR - pen.thickness(2.0), right, FLOOR);
                let _ = self.cr.restore();
                theme::MAUVE
            } else {
                let hovered = self.scene.hover == Some(&target);
                if hovered {
                    pen.fill(theme::MANTLE, 1.0);
                    pen.round(left, AIR, right, FLOOR, 4.0);
                    let _ = self.cr.fill();
                }
                match (workspace.urgent, hovered) {
                    (true, _) => theme::PEACH,
                    (_, true) => theme::TEXT,
                    _ => theme::SUBTEXT0,
                }
            };
            pen.draw(&label, left + 10.0, color);
            hits.push(Hit { left: x, right: right + 1.0, target });
            x = right + 1.0;
        }
        x
    }

    /// Fyller luften mellan skrivborden och klockan. Ingen annan flyttar sig för agenternas skull,
    /// så när det är trångt är det de som får stå tillbaka.
    fn agents(&self, start: f64, limit: f64, hits: &mut Vec<Hit>) {
        let pen = &self.pen;
        let left = start + 6.0;
        let width_of = |parts: &[(Text, Color)]| {
            1.0 + 14.0 + parts.iter().map(|(text, _)| text.width).sum::<f64>() + 14.0
        };
        let fits = |parts: &Vec<_>| left + width_of(parts) <= limit;
        let Some(parts) = self.agent_texts().into_iter().find(fits) else { return };
        let right = left + width_of(&parts);
        pen.fill(theme::SURFACE0, 1.0);
        pen.rect(left, AIR, pen.snap(left) + pen.thickness(1.0), FLOOR);
        let mut x = left + 15.0;
        for (text, color) in &parts {
            pen.draw(text, x, *color);
            x += text.width;
        }
        hits.push(Hit { left, right, target: Target::Agents });
    }

    /// Det som helst ska stå, och sedan allt kortare. Roboten ensam säger ändå om någon väntar.
    fn agent_texts(&self) -> Vec<Vec<(Text, Color)>> {
        let Some(agents) = self.scene.state.agents else { return Vec::new() };
        let pen = &self.pen;
        let robot = || (pen.icon(ROBOT), agents.color());
        let working =
            (agents.working > 0).then(|| (pen.text(&format!(" {}", agents.working), false), theme::LAVENDER));
        let waiting = || {
            (agents.waiting > 0).then(|| (pen.text(&format!("  ? {}", agents.waiting), true), theme::YELLOW))
        };
        vec![
            [Some(robot()), working, waiting()].into_iter().flatten().collect(),
            [Some(robot()), waiting()].into_iter().flatten().collect(),
            vec![robot()],
        ]
    }

    /// Mitt på skärmen, men viker undan för modulerna när det är trångt. Svarar var den börjar.
    fn clock(&self, limit: f64, hits: &mut Vec<Hit>) -> f64 {
        let pen = &self.pen;
        let date = pen.text(&self.scene.now.format("%Y-%m-%d").to_string(), false);
        let time = pen.text(&self.scene.now.format("%H:%M").to_string(), true);
        let width = 14.0 + date.width + 12.0 + time.width + 14.0;
        let left = ((self.scene.width - width) / 2.0).min(limit - width - 8.0);
        pen.draw(&date, left + 14.0, theme::SUBTEXT0);
        pen.draw(&time, left + 14.0 + date.width + 12.0, theme::LAVENDER);
        hits.push(Hit { left, right: left + width, target: Target::Clock });
        left
    }

    /// Bredden inklusive strecket till vänster. Noll när modulen inte visas.
    fn width_of(&self, module: Module) -> f64 {
        match module {
            Module::Gap => 22.0,
            Module::Bluetooth if self.scene.state.bluetooth_color().is_none() => 0.0,
            Module::Bluetooth => 1.0 + 28.0 + self.pen.text(BLUETOOTH, false).width,
            Module::Unload if !self.has_unload() => 0.0,
            Module::Unload => 1.0 + 4.0 + BUTTON,
            Module::Queue => {
                self.queue_lead() + 14.0 + self.queue_text().iter().map(|(text, _)| text.width).sum::<f64>()
            }
            Module::Meter(meter) => {
                1.0 + 10.0
                    + self.label(meter).width
                    + 8.0
                    + self.value_width(meter)
                    + 8.0
                    + tail_width(meter)
                    + 10.0
            }
        }
    }

    fn module(&self, module: Module, x: f64, width: f64, hits: &mut Vec<Hit>) {
        let (pen, state) = (&self.pen, self.scene.state);
        // Knappen hör ihop med kön, så mellan dem går inget streck.
        if !(matches!(module, Module::Queue) && self.has_unload()) {
            pen.fill(theme::SURFACE0, 1.0);
            pen.rect(x, AIR, pen.snap(x) + pen.thickness(1.0), FLOOR);
        }
        let target = match module {
            Module::Gap => return,
            Module::Bluetooth => {
                if let Some(color) = state.bluetooth_color() {
                    pen.draw(&pen.text(BLUETOOTH, false), x + 15.0, color);
                }
                Target::Bluetooth
            }
            Module::Unload => {
                self.unload(x + 5.0);
                Target::Unload
            }
            Module::Queue => {
                let mut x = x + self.queue_lead();
                for (text, color) in self.queue_text() {
                    pen.draw(&text, x, color);
                    x += text.width;
                }
                Target::Queue
            }
            Module::Meter(meter) => {
                self.meter(meter, x + 11.0);
                Target::Meter(meter)
            }
        };
        hits.push(Hit { left: x, right: x + width, target });
    }

    fn has_unload(&self) -> bool {
        !self.scene.config.commands.unload.trim().is_empty()
    }

    /// Luften före köns text, och strecket om det är ett.
    fn queue_lead(&self) -> f64 {
        if self.has_unload() { 6.0 } else { 15.0 }
    }

    fn unload(&self, x: f64) {
        let (pen, state) = (&self.pen, self.scene.state);
        let ready = state.unload_blocked().is_none();
        let hovered = ready && self.scene.hover == Some(&Target::Unload);
        if hovered {
            pen.fill(theme::SURFACE0, 1.0);
            pen.round(x, AIR, x + BUTTON, FLOOR, 4.0);
            let _ = self.cr.fill();
        }
        let color = match (state.unloading, ready, hovered) {
            (true, ..) => theme::PEACH,
            (_, false, _) => theme::SURFACE1,
            (_, _, true) => theme::TEXT,
            _ => theme::SUBTEXT0,
        };
        let icon = pen.text(EJECT, false);
        let ink = icon.layout.extents().0;
        let middle = f64::from(ink.x()) + f64::from(ink.width()) / 2.0;
        pen.draw(&icon, x + BUTTON / 2.0 - middle / f64::from(pango::SCALE), color);
    }

    fn queue_text(&self) -> Vec<(Text, Color)> {
        let queue = &self.scene.state.queue;
        let (icon, word) = queue.headline();
        let mut parts = vec![
            (self.pen.text("GPU ", false), theme::SUBTEXT0),
            (self.pen.icon(&icon.to_string()), queue.color()),
            (self.pen.text(&format!(" {word}"), false), queue.color()),
        ];
        if queue.waiting > 0 {
            parts.push((self.pen.text(&format!(" · {} waiting", queue.waiting), false), theme::SUBTEXT0));
        }
        parts
    }

    fn label(&self, meter: Meter) -> Text {
        let word = match meter {
            Meter::Volume => {
                // Ikonen byts med läget, men platsen ska vara lika bred.
                let icon = self.pen.icon(&self.scene.state.volume_icon().to_string());
                return Text { width: icon.width.max(VOLUME_ICON), ..icon };
            }
            Meter::Disk => "DISK",
            Meter::Temperature | Meter::Cpu => "CPU",
            Meter::Memory => "RAM",
            Meter::Gpu => "GPU",
            Meter::Vram => "VRAM",
        };
        self.pen.text(word, false)
    }

    /// Fast bredd för det längsta vanliga värdet, så att grannarna står stilla.
    fn value_width(&self, meter: Meter) -> f64 {
        let digits = match meter {
            Meter::Volume | Meter::Cpu | Meter::Gpu => 4.0,
            Meter::Disk | Meter::Temperature => 3.0,
            Meter::Memory | Meter::Vram => 11.0,
        };
        self.pen.text(&self.scene.state.text(meter), false).width.max(digits * DIGIT)
    }

    fn meter(&self, meter: Meter, mut x: f64) {
        let (pen, state) = (&self.pen, self.scene.state);
        let limits = &self.scene.config.limits;
        let color = state.color(meter, limits);
        let label = self.label(meter);
        pen.draw(&label, x, theme::SUBTEXT0);
        x += label.width + 8.0;
        pen.draw(&pen.text(&state.text(meter), false), x, color);
        x += self.value_width(meter) + 8.0;
        match state.history.of(meter) {
            Some(history) => self.graph(meter, history.iter().copied(), history.len(), x, color),
            None => self.level_box(state.percent(meter).unwrap_or(0), x, color),
        }
        debug_assert!(state.percent(meter).is_some() || state.level(meter, limits) == Level::Muted);
    }

    /// Volym och disk har ingen kurva att visa, bara en nivå.
    fn level_box(&self, percent: u32, x: f64, color: Color) {
        let pen = &self.pen;
        pen.fill(theme::MANTLE, 1.0);
        pen.rect(x, AIR, x + LEVEL_BOX, FLOOR);
        if percent == 0 {
            return;
        }
        let edge = pen.thickness(2.0);
        let end = pen.snap(x + LEVEL_BOX * f64::from(percent.min(100)) / 100.0).max(pen.snap(x) + edge);
        let fade = LinearGradient::new(x, 0.0, end, 0.0);
        let (r, g, b) = color.rgb();
        fade.add_color_stop_rgba(0.0, r, g, b, 0.10);
        fade.add_color_stop_rgba(1.0, r, g, b, 0.34);
        let _ = self.cr.set_source(&fade);
        pen.rect(x, AIR, end - edge, FLOOR);
        pen.fill(color, 1.0);
        pen.rect(end - edge, AIR, end, FLOOR);
    }

    /// Senaste minuten, nyast till höger. Under GPU:n ett band med vem som hade den.
    fn graph(&self, meter: Meter, values: impl Iterator<Item = u32>, len: usize, x: f64, color: Color) {
        let (cr, pen) = (self.cr, &self.pen);
        let holders = &self.scene.state.history.holders;
        let (top, floor) = (AIR + 1.0, if meter == Meter::Gpu { FLOOR - 4.0 } else { FLOOR - 1.0 });
        if len > 1 {
            let step = GRAPH / (HISTORY - 1) as f64;
            let start = x + step * (HISTORY - len) as f64;
            let points: Vec<_> = values
                .enumerate()
                .map(|(i, value)| {
                    let up = f64::from(value.min(100)) / 100.0;
                    (start + step * i as f64, floor - up * (floor - top))
                })
                .collect();
            let trace = || points.iter().for_each(|&(x, y)| cr.line_to(x, y));
            let (r, g, b) = color.rgb();
            let fade = LinearGradient::new(0.0, top, 0.0, floor);
            fade.add_color_stop_rgba(0.0, r, g, b, 0.53);
            fade.add_color_stop_rgba(1.0, r, g, b, 0.13);
            cr.new_path();
            cr.move_to(start, floor);
            trace();
            cr.line_to(x + GRAPH, floor);
            cr.close_path();
            let _ = cr.set_source(&fade);
            let _ = cr.fill();
            trace();
            pen.fill(color, 1.0);
            cr.set_line_width(1.25);
            cr.set_line_join(cairo::LineJoin::Round);
            let _ = cr.stroke();
        }
        if meter == Meter::Gpu {
            let height = pen.thickness(2.0);
            pen.fill(theme::SURFACE0, 1.0);
            pen.rect(x, FLOOR - height, x + GRAPH, FLOOR);
            let step = GRAPH / HISTORY as f64;
            let start = x + step * (HISTORY - holders.len()) as f64;
            for (i, holder) in holders.iter().enumerate() {
                if let Some(color) = holder {
                    pen.fill(*color, 1.0);
                    let left = start + step * i as f64;
                    pen.rect(left, FLOOR - height, left + step, FLOOR);
                }
            }
        }
    }
}

const ROBOT: &str = "\u{f06a9}";
const BLUETOOTH: &str = "\u{f294}";
const EJECT: &str = "\u{f01ea}";

fn tail_width(meter: Meter) -> f64 {
    match meter {
        Meter::Volume | Meter::Disk => LEVEL_BOX,
        _ => GRAPH,
    }
}

struct Text {
    layout: Layout,
    width: f64,
}

/// Text och raka kanter i rätt skala.
struct Pen<'a> {
    cr: &'a Context,
    context: pango::Context,
    regular: FontDescription,
    bold: FontDescription,
    scale: f64,
}

impl<'a> Pen<'a> {
    fn new(cr: &'a Context, family: &str, scale: f64) -> Self {
        cr.set_antialias(Antialias::Default);
        let context = pangocairo::functions::create_context(cr);
        if let Ok(mut options) = FontOptions::new() {
            options.set_antialias(Antialias::Gray);
            options.set_hint_style(HintStyle::Slight);
            options.set_hint_metrics(HintMetrics::Off);
            pangocairo::functions::context_set_font_options(&context, Some(&options));
        }
        context.set_round_glyph_positions(false);
        let font = |weight| {
            let mut font = FontDescription::new();
            font.set_family(family);
            // Absolut storlek: varken DPI eller GNOMEs textskalning ska påverka baren.
            font.set_absolute_size(FONT_SIZE * f64::from(pango::SCALE));
            font.set_weight(weight);
            font
        };
        Self { cr, context, regular: font(Weight::Medium), bold: font(Weight::Bold), scale }
    }

    fn snap(&self, v: f64) -> f64 {
        (v * self.scale).round() / self.scale
    }

    /// Minst en hel skärmpixel.
    fn thickness(&self, v: f64) -> f64 {
        (v * self.scale).round().max(1.0) / self.scale
    }

    fn fill(&self, color: Color, alpha: f64) {
        let (r, g, b) = color.rgb();
        self.cr.set_source_rgba(r, g, b, alpha);
    }

    fn rect(&self, left: f64, top: f64, right: f64, bottom: f64) {
        let (x, y) = (self.snap(left), self.snap(top));
        self.cr.rectangle(x, y, (self.snap(right) - x).max(0.0), self.snap(bottom) - y);
        let _ = self.cr.fill();
    }

    fn round(&self, left: f64, top: f64, right: f64, bottom: f64, radius: f64) {
        let (l, t, r, b) = (self.snap(left), self.snap(top), self.snap(right), self.snap(bottom));
        self.cr.new_sub_path();
        self.cr.arc(r - radius, t + radius, radius, -FRAC_PI_2, 0.0);
        self.cr.arc(r - radius, b - radius, radius, 0.0, FRAC_PI_2);
        self.cr.arc(l + radius, b - radius, radius, FRAC_PI_2, PI);
        self.cr.arc(l + radius, t + radius, radius, PI, PI + FRAC_PI_2);
        self.cr.close_path();
    }

    fn text(&self, text: &str, bold: bool) -> Text {
        let layout = Layout::new(&self.context);
        layout.set_font_description(Some(if bold { &self.bold } else { &self.regular }));
        layout.set_text(text);
        let width = f64::from(layout.extents().1.width()) / f64::from(pango::SCALE);
        Text { layout, width }
    }

    /// Typsnittets ikoner är bredare än platsen de säger sig ta. Räkna med hela bilden, annars
    /// hamnar texten efter ovanpå dem.
    fn icon(&self, icon: &str) -> Text {
        let Text { layout, width } = self.text(icon, false);
        let ink = layout.extents().0;
        let end = f64::from(ink.x() + ink.width()) / f64::from(pango::SCALE);
        Text { layout, width: width.max(end) }
    }

    /// Centrerar i modulernas höjd, med grundlinjen på en hel skärmpixel.
    fn draw(&self, text: &Text, x: f64, color: Color) {
        let unit = f64::from(pango::SCALE);
        let height = f64::from(text.layout.extents().1.height()) / unit;
        let baseline = f64::from(text.layout.baseline()) / unit;
        let top = AIR + (FLOOR - AIR - height) / 2.0;
        self.fill(color, 1.0);
        self.cr.move_to(self.snap(x), self.snap(top + baseline) - baseline);
        pangocairo::functions::show_layout(self.cr, &text.layout);
    }
}

/// En färdig hjälpruta: mät först, rita sedan.
pub struct Tooltip {
    markup: String,
    font: String,
    pub width: u32,
    pub height: u32,
}

impl Tooltip {
    const PAD: (f64, f64) = (10.0, 6.0);

    pub fn new(markup: String, font: &str, scale: f64) -> Self {
        let mut tooltip = Self { markup, font: font.into(), width: 1, height: 1 };
        let size = cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None)
            .and_then(|surface| Context::new(&surface))
            .map(|cr| tooltip.layout(&cr, scale).pixel_size());
        if let Ok((width, height)) = size {
            let step = whole_step(scale);
            let grid = |v: f64| (v.ceil() as u32).next_multiple_of(step);
            tooltip.width = grid(f64::from(width) + 2.0 * Self::PAD.0);
            tooltip.height = grid(f64::from(height) + 2.0 * Self::PAD.1);
        }
        tooltip
    }

    fn layout(&self, cr: &Context, scale: f64) -> Layout {
        let pen = Pen::new(cr, &self.font, scale);
        let layout = Layout::new(&pen.context);
        layout.set_font_description(Some(&pen.regular));
        // Inte `set_line_spacing`: Pango gångrar den med skärmskalan, och då spricker måtten.
        layout.set_spacing(2 * pango::SCALE);
        layout.set_markup(&self.markup);
        layout
    }

    pub fn draw(&self, cr: &Context, scale: f64) {
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);
        let pen = Pen::new(cr, &self.font, scale);
        let line = pen.thickness(1.0);
        pen.fill(theme::SURFACE1, 1.0);
        pen.round(0.0, 0.0, width, height, 6.0);
        let _ = cr.fill();
        // Hålet i ramen fylls genomskinligt, inte ovanpå ramens färg.
        cr.set_operator(cairo::Operator::Source);
        pen.fill(theme::BASE, 0.97);
        pen.round(line, line, width - line, height - line, 6.0 - line);
        let _ = cr.fill();
        cr.set_operator(cairo::Operator::Over);
        pen.fill(theme::TEXT, 1.0);
        cr.move_to(Self::PAD.0, Self::PAD.1);
        pangocairo::functions::show_layout(cr, &self.layout(cr, scale));
    }
}

/// Minsta antal logiska pixlar som blir hela skärmpixlar: 4 vid skala 1,25.
pub fn whole_step(scale: f64) -> u32 {
    let whole = |n: &u32| {
        let pixels = f64::from(*n) * scale;
        (pixels - pixels.round()).abs() < 1e-6
    };
    (1..=8).find(whole).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        Agents, Audio, Bluetooth, Gpu, Holder, Queue, System, Temperature, Update, Usage, Workspace,
    };
    use cairo::{Format, ImageSurface};
    use chrono::NaiveDate;

    const GIB: u64 = 1 << 30;

    fn state(cpu: u32) -> State {
        let mut state = State { bluetooth: Bluetooth::Disconnected, ..State::default() };
        state.workspaces = ["DEV", "WWW", "CHAT"]
            .iter()
            .zip(1..)
            .map(|(name, id)| Workspace { id, name: (*name).into(), active: id == 1, urgent: false })
            .collect();
        state.queue = Queue::plain(Holder::Free);
        state.audio = Some(Audio { percent: 54, muted: false, bluetooth: false });
        state.gpu = Some(Gpu { usage: 0, memory: Usage { used: 3 * GIB, total: 16 * GIB } });
        for _ in 0..3 {
            state.apply(Update::Tick(System {
                cpu: Some(cpu),
                temperature: Some(Temperature { celsius: 40, sensor: "x".into() }),
                memory: Some(Usage { used: 15 * GIB, total: 62 * GIB }),
                disk: Some(28),
            }));
        }
        state
    }

    fn draw(state: &State, width: f64, scale: f64) -> (Vec<Hit>, Vec<u8>) {
        draw_with(&Config::default(), state, width, scale)
    }

    fn draw_with(config: &Config, state: &State, width: f64, scale: f64) -> (Vec<Hit>, Vec<u8>) {
        let now = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(18, 44, 0).unwrap();
        let mut image =
            ImageSurface::create(Format::ARgb32, (width * scale) as i32, (32.0 * scale) as i32).unwrap();
        let hits = {
            let cr = Context::new(&image).unwrap();
            cr.scale(scale, scale);
            bar(&cr, &Scene { state, config, now, hover: None, width, scale })
        };
        let data = image.data().unwrap().to_vec();
        (hits, data)
    }

    fn place(hits: &[Hit], target: &Target) -> (f64, f64) {
        let hit = hits.iter().find(|hit| hit.target == *target).expect("ska synas");
        (hit.left, hit.right)
    }

    #[test]
    fn everything_from_waybar_is_there_and_nothing_overlaps() {
        let (mut hits, _) = draw(&state(3), 3072.0, 1.25);
        assert_eq!(hits.len(), 3 + 1 + 7 + 2);
        hits.sort_by(|a, b| a.left.total_cmp(&b.left));
        for pair in hits.windows(2) {
            assert!(pair[0].right <= pair[1].left + 1e-6, "{pair:?}");
        }
        assert!((hits.last().unwrap().right - 3072.0).abs() < 1e-6);
    }

    #[test]
    fn neighbours_stand_still_when_a_number_grows() {
        let (low, _) = draw(&state(3), 3072.0, 1.25);
        let (high, _) = draw(&state(100), 3072.0, 1.25);
        assert_eq!(low, high);
    }

    #[test]
    fn clock_is_centred_and_gives_way_when_it_is_narrow() {
        let (hits, _) = draw(&state(3), 3072.0, 1.25);
        let (left, right) = place(&hits, &Target::Clock);
        assert!(((left + right) / 2.0 - 1536.0).abs() < 0.5);
        let (hits, _) = draw(&state(3), 1920.0, 1.0);
        let (_, right) = place(&hits, &Target::Clock);
        assert!(right <= place(&hits, &Target::Meter(Meter::Volume)).0);
    }

    #[test]
    fn no_bluetooth_controller_means_no_icon() {
        let mut state = state(3);
        state.bluetooth = Bluetooth::NoController;
        let (hits, _) = draw(&state, 3072.0, 1.25);
        assert!(!hits.iter().any(|hit| hit.target == Target::Bluetooth));
    }

    #[test]
    fn unload_button_sits_left_of_the_queue_when_there_is_a_command() {
        let mut state = state(3);
        assert!(!draw(&state, 3072.0, 1.25).0.iter().any(|hit| hit.target == Target::Unload));
        let mut config = Config::default();
        config.commands.unload = "x".into();
        let (hits, _) = draw_with(&config, &state, 3072.0, 1.25);
        let button = place(&hits, &Target::Unload);
        assert!((button.1 - place(&hits, &Target::Queue).0).abs() < 1e-6);
        // Den står kvar medan den är tryckt, så att den inte hoppar undan under pekaren.
        state.unloading = true;
        assert_eq!(place(&draw_with(&config, &state, 3072.0, 1.25).0, &Target::Unload), button);
    }

    /// Alla lägen som ser olika ut, och vilka färger de ska ha.
    fn agent_scenes() -> Vec<(Agents, Vec<Color>)> {
        let none = Agents::default();
        vec![
            (none, vec![theme::SURFACE2]),
            (Agents { subagents: 2, done: 1, failed: 1, ..none }, vec![theme::SURFACE2]),
            (Agents { working: 3, ..none }, vec![theme::LAVENDER]),
            (Agents { working: 3, waiting: 1, ..none }, vec![theme::LAVENDER, theme::YELLOW]),
            (Agents { waiting: 2, ..none }, vec![theme::YELLOW]),
        ]
    }

    /// Bilden mellan två logiska kolumner.
    fn columns(data: &[u8], width: f64, scale: f64, (left, right): (f64, f64)) -> Vec<Vec<[u8; 4]>> {
        let pixel = |v: f64| (v * scale).round() as usize;
        data.chunks((width * scale) as usize * 4)
            .map(|row| {
                let part = &row[pixel(left) * 4..(pixel(right) * 4).min(row.len())];
                part.chunks(4).map(|p| p.try_into().unwrap()).collect()
            })
            .collect()
    }

    fn has(pixels: &[Vec<[u8; 4]>], color: Color) -> bool {
        let [blue, green, red, _] = color.0.to_le_bytes();
        pixels.iter().flatten().any(|pixel| *pixel == [blue, green, red, 255])
    }

    #[test]
    fn agents_show_their_state_and_nobody_else_moves() {
        for scale in [1.25, 2.5] {
            let mut state = state(3);
            let (plain, before) = draw(&state, 3072.0, scale);
            assert!(!plain.iter().any(|hit| hit.target == Target::Agents));
            let end = plain.iter().find(|hit| hit.target == Target::Workspace(3)).unwrap().right;
            for (agents, colors) in agent_scenes() {
                state.agents = Some(agents);
                let (mut hits, data) = draw(&state, 3072.0, scale);
                let (left, right) = place(&hits, &Target::Agents);
                assert!(end < left && right < place(&hits, &Target::Clock).0);
                hits.retain(|hit| hit.target != Target::Agents);
                assert_eq!(hits, plain);
                for part in [(0.0, left), (right, 3072.0)] {
                    assert!(
                        columns(&data, 3072.0, scale, part) == columns(&before, 3072.0, scale, part),
                        "{agents:?} ritar utanför sin plats"
                    );
                }
                let pixels = columns(&data, 3072.0, scale, (left, right));
                for color in [theme::SURFACE2, theme::LAVENDER, theme::YELLOW] {
                    assert_eq!(has(&pixels, color), colors.contains(&color), "{agents:?} {color:?}");
                }
            }
        }
    }

    #[test]
    fn agents_give_way_to_the_clock_when_it_is_narrow() {
        let mut state = state(3);
        state.agents = Some(Agents { working: 3, waiting: 1, ..Agents::default() });
        let mut widths = Vec::new();
        for width in (1200..2400).rev().step_by(5).map(f64::from) {
            let (hits, _) = draw(&state, width, 1.25);
            let clock = place(&hits, &Target::Clock).0;
            let Some(hit) = hits.iter().find(|hit| hit.target == Target::Agents) else {
                widths.push(0);
                continue;
            };
            assert!(place(&hits, &Target::Workspace(3)).1 <= hit.left && hit.right <= clock, "{width}");
            widths.push((hit.right - hit.left) as i32);
        }
        // Allt, utan antalet som arbetar, bara roboten, och till sist ingenting.
        assert!(widths.is_sorted_by(|a, b| a >= b), "{widths:?}");
        widths.dedup();
        assert_eq!((widths.len(), widths.last()), (4, Some(&0)), "{widths:?}");
    }

    #[test]
    fn absurd_numbers_stay_in_their_place() {
        let mut state = state(3);
        state.agents = Some(Agents { working: u32::MAX, waiting: u32::MAX, ..Agents::default() });
        for width in [1280.0, 1920.0, 3072.0] {
            let (hits, _) = draw(&state, width, 1.25);
            if let Some(hit) = hits.iter().find(|hit| hit.target == Target::Agents) {
                assert!(hit.right <= place(&hits, &Target::Clock).0);
            }
        }
    }

    #[test]
    fn same_state_gives_the_same_picture() {
        assert!(draw(&state(3), 3072.0, 1.25).1 == draw(&state(3), 3072.0, 1.25).1);
    }

    #[test]
    fn draws_without_any_values() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            draw(&State::default(), 1280.0, scale);
        }
    }

    #[test]
    fn pointer_hits_what_it_sees() {
        let (hits, _) = draw(&state(3), 3072.0, 1.25);
        assert_eq!(target_at(&hits, 8.0).map(|hit| &hit.target), Some(&Target::Workspace(1)));
        assert_eq!(target_at(&hits, 3071.9).map(|hit| &hit.target), Some(&Target::Meter(Meter::Vram)));
        assert_eq!(target_at(&hits, 900.0), None);
    }

    #[test]
    fn whole_pixels_at_common_scales() {
        assert_eq!([1.0, 1.25, 1.5, 2.0].map(whole_step), [1, 4, 2, 1]);
        // Går inte jämnt ut: då får det bli som det blir.
        assert_eq!(whole_step(1.0666667), 1);
    }

    /// Varje rad ska få plats, oavsett skala.
    #[test]
    fn tooltip_is_as_high_as_its_text() {
        let text = ["rad"; 8].join("\n");
        for scale in [1.0, 1.2, 1.25, 2.0] {
            let tooltip = Tooltip::new(text.clone(), "Iosevka Nerd Font", scale);
            let image = ImageSurface::create(Format::ARgb32, 10, 10).unwrap();
            let cr = Context::new(&image).unwrap();
            cr.scale(scale, scale);
            let height = f64::from(tooltip.layout(&cr, scale).pixel_size().1) + 2.0 * Tooltip::PAD.1;
            let spare = f64::from(tooltip.height) - height;
            assert!((0.0..=f64::from(whole_step(scale))).contains(&spare), "skala {scale}: {spare}");
        }
    }
}
