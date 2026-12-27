//! Catppuccin Mocha.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u32);

impl Color {
    /// Röd, grön och blå mellan 0 och 1.
    pub fn rgb(self) -> (f64, f64, f64) {
        let part = |shift: u32| f64::from((self.0 >> shift) & 0xff) / 255.0;
        (part(16), part(8), part(0))
    }

    /// Som Pango vill ha den.
    pub fn hex(self) -> String {
        format!("#{:06x}", self.0)
    }
}

pub const PEACH: Color = Color(0xfab387);
pub const PINK: Color = Color(0xf5c2e7);
pub const MAUVE: Color = Color(0xcba6f7);
pub const RED: Color = Color(0xf38ba8);
pub const YELLOW: Color = Color(0xf9e2af);
pub const GREEN: Color = Color(0xa6e3a1);
pub const TEAL: Color = Color(0x94e2d5);
pub const SAPPHIRE: Color = Color(0x74c7ec);
pub const BLUE: Color = Color(0x89b4fa);
pub const LAVENDER: Color = Color(0xb4befe);
pub const TEXT: Color = Color(0xcdd6f4);
pub const SUBTEXT0: Color = Color(0xa6adc8);
pub const OVERLAY0: Color = Color(0x6c7086);
pub const SURFACE2: Color = Color(0x585b70);
pub const SURFACE1: Color = Color(0x45475a);
pub const SURFACE0: Color = Color(0x313244);
pub const BASE: Color = Color(0x1e1e2e);
pub const MANTLE: Color = Color(0x181825);
pub const CRUST: Color = Color(0x11111b);
