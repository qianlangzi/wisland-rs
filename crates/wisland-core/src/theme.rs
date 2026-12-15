#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(hex: u32) -> Self {
        Self::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255)
    }

    pub fn from_hex(value: &str) -> Option<Self> {
        let text = value.trim();
        let hex = text.strip_prefix('#').unwrap_or(text);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok().map(Self::rgb)
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn to_f32_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a].map(|channel| channel as f32 / 255.0)
    }

    pub fn to_linear_array(self) -> [f32; 4] {
        let mut rgba = self.to_f32_array();
        for channel in &mut rgba[..3] {
            *channel = if *channel <= 0.04045 {
                *channel / 12.92
            } else {
                ((*channel + 0.055) / 1.055).powf(2.4)
            };
        }
        rgba
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
    Rouge,
    Sky,
}

impl ThemeMode {
    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            "rouge" => Self::Rouge,
            "sky" => Self::Sky,
            _ => Self::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionMode {
    #[default]
    Full,
    Standard,
    Quiet,
}

impl MotionMode {
    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "standard" => Self::Standard,
            "quiet" => Self::Quiet,
            _ => Self::Full,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub text: Rgba,
    pub t2: f32,
    pub t3: f32,
    pub tint: Rgba,
    pub tint2: Option<Rgba>,
    pub card: Rgba,
    pub hover: Rgba,
    pub pill: Rgba,
    pub pill_fg: Option<Rgba>,
    pub track: Rgba,
    pub fill: Rgba,
    pub on: Rgba,
    pub on_fg: Rgba,
    pub up: Rgba,
    pub down: Rgba,
    pub rim1: Rgba,
    pub rim2: Rgba,
    pub outline: Rgba,
    pub menu: [&'static str; 3],
}

#[derive(Clone, Debug)]
pub struct ThemeState {
    mode: ThemeMode,
    active: ThemeMode,
    luminance: f32,
    flip_since: Option<f64>,
}

impl Default for ThemeState {
    fn default() -> Self {
        Self::new(ThemeMode::Auto)
    }
}

impl ThemeState {
    pub fn new(mode: ThemeMode) -> Self {
        let active = if mode == ThemeMode::Auto {
            ThemeMode::Dark
        } else {
            mode
        };
        Self {
            mode,
            active,
            luminance: 0.5,
            flip_since: None,
        }
    }

    pub fn mode(&self) -> ThemeMode {
        self.mode
    }

    pub fn palette(&self) -> &'static Palette {
        match self.active {
            ThemeMode::Auto | ThemeMode::Dark => &DARK,
            ThemeMode::Light => &LIGHT,
            ThemeMode::Rouge => &ROUGE,
            ThemeMode::Sky => &SKY,
        }
    }

    pub fn set_mode(&mut self, mode: ThemeMode) -> bool {
        if self.mode != mode {
            self.flip_since = None;
        }
        self.mode = mode;
        let active = match mode {
            ThemeMode::Auto if self.palette().dark => ThemeMode::Dark,
            ThemeMode::Auto => ThemeMode::Light,
            _ => mode,
        };
        let changed = self.active != active;
        self.active = active;
        changed
    }

    pub fn feed_luminance(&mut self, lum: f32, now_s: f64) -> bool {
        let lum = lum.clamp(0.0, 1.0);
        let alpha = if (lum - self.luminance).abs() >= 0.28 {
            0.75
        } else {
            0.45
        };
        self.luminance = self.luminance * (1.0 - alpha) + lum * alpha;
        if self.mode != ThemeMode::Auto {
            return false;
        }
        let dark = self.palette().dark;
        let want = if dark {
            self.luminance <= 0.58
        } else {
            self.luminance < 0.44
        };
        if want == dark {
            self.flip_since = None;
            return false;
        }
        let since = *self.flip_since.get_or_insert(now_s);
        if now_s - since < 0.45 {
            return false;
        }
        self.flip_since = None;
        self.active = if want {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        true
    }
}

pub const DARK: Palette = Palette {
    dark: true,
    text: Rgba::new(255, 255, 255, 255),
    t2: 0.66,
    t3: 0.45,
    tint: Rgba::new(28, 28, 34, 120),
    tint2: None,
    card: Rgba::new(255, 255, 255, 26),
    hover: Rgba::new(255, 255, 255, 30),
    pill: Rgba::new(255, 255, 255, 52),
    pill_fg: None,
    track: Rgba::new(255, 255, 255, 34),
    fill: Rgba::new(255, 255, 255, 235),
    on: Rgba::rgb(0x3b82f6),
    on_fg: Rgba::rgb(0xffffff),
    up: Rgba::rgb(0xff5a52),
    down: Rgba::rgb(0x35c98e),
    rim1: Rgba::new(255, 255, 255, 60),
    rim2: Rgba::new(255, 255, 255, 14),
    outline: Rgba::new(0, 0, 0, 70),
    menu: ["rgba(36,36,40,240)", "white", "rgba(255,255,255,40)"],
};

pub const LIGHT: Palette = Palette {
    dark: false,
    text: Rgba::new(16, 18, 24, 255),
    t2: 0.74,
    t3: 0.56,
    tint: Rgba::new(238, 240, 245, 205),
    tint2: None,
    card: Rgba::new(255, 255, 255, 150),
    hover: Rgba::new(0, 0, 0, 14),
    pill: Rgba::new(255, 255, 255, 250),
    pill_fg: None,
    track: Rgba::new(0, 0, 0, 30),
    fill: Rgba::new(255, 255, 255, 255),
    on: Rgba::rgb(0x2f6fe0),
    on_fg: Rgba::rgb(0xffffff),
    up: Rgba::rgb(0xd42c25),
    down: Rgba::rgb(0x08875a),
    rim1: Rgba::new(255, 255, 255, 200),
    rim2: Rgba::new(255, 255, 255, 60),
    outline: Rgba::new(0, 0, 0, 40),
    menu: ["rgba(248,248,250,245)", "#14161c", "rgba(0,0,0,18)"],
};

pub const ROUGE: Palette = Palette {
    dark: true,
    text: Rgba::new(255, 255, 255, 255),
    t2: 0.70,
    t3: 0.50,
    tint: Rgba::new(0, 0, 0, 205),
    tint2: None,
    card: Rgba::new(255, 255, 255, 24),
    hover: Rgba::new(255, 255, 255, 34),
    pill: Rgba::new(255, 124, 162, 235),
    pill_fg: Some(Rgba::rgb(0x000000)),
    track: Rgba::new(255, 255, 255, 36),
    fill: Rgba::rgb(0xff7ca2),
    on: Rgba::rgb(0xff7ca2),
    on_fg: Rgba::rgb(0x000000),
    up: Rgba::rgb(0xff7ca2),
    down: Rgba::rgb(0x5fe0b0),
    rim1: Rgba::new(255, 124, 162, 170),
    rim2: Rgba::new(255, 124, 162, 40),
    outline: Rgba::new(0, 0, 0, 140),
    menu: ["rgba(8,8,10,245)", "white", "rgba(255,124,162,90)"],
};

pub const SKY: Palette = Palette {
    dark: false,
    text: Rgba::new(12, 32, 56, 255),
    t2: 0.78,
    t3: 0.60,
    tint: Rgba::new(50, 171, 253, 215),
    tint2: Some(Rgba::new(247, 239, 225, 230)),
    card: Rgba::new(255, 255, 255, 105),
    hover: Rgba::new(255, 255, 255, 120),
    pill: Rgba::new(255, 255, 255, 190),
    pill_fg: None,
    track: Rgba::new(12, 32, 56, 34),
    fill: Rgba::new(255, 255, 255, 250),
    on: Rgba::rgb(0x1667c9),
    on_fg: Rgba::rgb(0xffffff),
    up: Rgba::rgb(0xd42c25),
    down: Rgba::rgb(0x06805a),
    rim1: Rgba::new(255, 255, 255, 210),
    rim2: Rgba::new(255, 255, 255, 70),
    outline: Rgba::new(12, 32, 56, 60),
    menu: ["rgba(247,239,225,248)", "#0c2038", "rgba(50,171,253,70)"],
};

pub fn kind_color(kind: &str) -> Rgba {
    match kind {
        "qq" => Rgba::rgb(0x12b7f5),
        "wechat" => Rgba::rgb(0x07c160),
        "mail" => Rgba::rgb(0xff9f0a),
        "feishu" => Rgba::rgb(0x00c2a8),
        "dingtalk" => Rgba::rgb(0x1e9bff),
        "dsh" => Rgba::rgb(0x4d6bfe),
        "stock" => Rgba::rgb(0xff5a52),
        "other" => Rgba::rgb(0x8e8e93),
        _ => Rgba::rgb(0x8e8e93),
    }
}

pub fn kind_light_color(kind: &str) -> Rgba {
    match kind {
        "qq" => Rgba::rgb(0x8fd3ff),
        "wechat" => Rgba::rgb(0x8ff0dd),
        "mail" => Rgba::rgb(0xffc58a),
        "feishu" => Rgba::rgb(0xc9b8ff),
        "dingtalk" => Rgba::rgb(0xffe08a),
        "dsh" => Rgba::rgb(0xb9c6ff),
        _ => kind_color(kind),
    }
}

pub mod glyphs {
    pub const FONT_FAMILY: &str = "Segoe Fluent Icons";
    pub const HOME: char = '\u{E80F}';
    pub const MESSAGE: char = '\u{E8BD}';
    pub const MAIL: char = '\u{E715}';
    pub const STOCK: char = '\u{EAFC}';
    pub const SUN: char = '\u{E706}';
    pub const CLOUD: char = '\u{E753}';
    pub const SLIDERS: char = '\u{E9E9}';
    pub const WINDOWS: char = '\u{E7C4}';
    pub const CPU: char = '\u{E950}';
    pub const PULSE: char = '\u{E9D9}';
    pub const CLIP: char = '\u{E77F}';
    pub const COPY: char = '\u{E8C8}';
    pub const TRANSLATE: char = '\u{F2B7}';
    pub const VOLUME: char = '\u{E767}';
    pub const VOLUME_LOW: char = '\u{E995}';
    pub const MUTE: char = '\u{E74F}';
    pub const WIFI: char = '\u{E701}';
    pub const BT: char = '\u{E702}';
    pub const GLOBE: char = '\u{E774}';
    pub const SNIP: char = '\u{E924}';
    pub const PLAY: char = '\u{E768}';
    pub const PAUSE: char = '\u{E769}';
    pub const PREV: char = '\u{E892}';
    pub const NEXT: char = '\u{E893}';
    pub const PIN: char = '\u{E718}';
    pub const UNPIN: char = '\u{E77A}';
    pub const CLOSE: char = '\u{E711}';
    pub const REFRESH: char = '\u{E72C}';
    pub const POWER: char = '\u{E7E8}';
    pub const SPEED: char = '\u{EC4A}';
    pub const BOLT: char = '\u{E945}';
    pub const OPEN: char = '\u{E8A7}';
    pub const APPS: char = '\u{ECA5}';
    pub const GEAR: char = '\u{E713}';
    pub const IMAGE: char = '\u{E91B}';
    pub const CHECK: char = '\u{E73E}';
    pub const BELL: char = '\u{EA8F}';
    pub const CHAT: char = '\u{E8F2}';
    pub const SEND: char = '\u{E724}';
    pub const CONTACT: char = '\u{E77B}';
    pub const MUSIC: char = '\u{E8D6}';
    pub const MONITOR: char = '\u{E7F4}';
    pub const TRASH: char = '\u{E74D}';
    pub const UP: char = '\u{E74A}';
    pub const DOWN: char = '\u{E74B}';
    pub const ADD: char = '\u{E710}';
    pub const POINTER: char = '\u{E8B0}';
    pub const EYE: char = '\u{E890}';
    pub const EYE_OFF: char = '\u{ED1A}';
    pub const SEARCH: char = '\u{E721}';
    pub const LIVE: char = '\u{E720}';
    pub const INFO: char = '\u{E946}';
    pub const LINK: char = '\u{E71B}';
}

pub use glyphs as Glyphs;
