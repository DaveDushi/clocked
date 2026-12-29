pub const AMBER: u32 = 0xF5A63C;
pub const GREEN: u32 = 0x22C55E;
pub const BLUE: u32 = 0x4F8FE8;
/// Text on amber.
pub const INK: u32 = 0x111216;
/// Parse `#rrggbb`.
pub fn parse_hex(color: &str) -> Option<u32> {
    let digits = color.strip_prefix('#').filter(|d| d.len() == 6)?;
    u32::from_str_radix(digits, 16).ok()
}

/// Mix `over` onto `under` with `alpha` in 0..=1.
pub fn blend(under: u32, over: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let a = ((under >> shift) & 0xFF) as f32;
        let b = ((over >> shift) & 0xFF) as f32;
        ((a + (b - a) * alpha).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

pub const META_THEME: &str = "theme";
/// Colours of the tray popup and of the cards and rail at the screen edge.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub card: u32,
    pub border: u32,
    pub text: u32,
    pub text_dim: u32,
    pub divider: u32,
    /// Behind what the pointer is on, and plain buttons.
    pub hover: u32,
    /// Amber that can be read on `card`.
    pub accent: u32,
    /// Behind the project being worked on.
    pub active: u32,
    /// The part of the ring still to come.
    pub track: u32,
    /// Blended over a fill to make it stand out.
    pub lift: u32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                card: 0x1E2028,
                border: 0x313440,
                text: 0xF3F4F6,
                text_dim: 0x9BA1B0,
                divider: 0x2E313D,
                hover: 0x2B2E3A,
                accent: AMBER,
                active: 0x382D1F,
                track: 0x454957,
                lift: 0xFFFFFF,
            }
        } else {
            Self {
                card: 0xFCFBF9,
                border: 0xE4E2DC,
                text: 0x18181B,
                text_dim: 0x646873,
                divider: 0xE8E6E0,
                hover: 0xEFECE6,
                accent: 0xB4690E,
                active: 0xFDF0DB,
                track: 0xDEDAD1,
                lift: 0x000000,
            }
        }
    }
}
