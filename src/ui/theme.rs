use ratatui::style::Color;

/// The brighter colours that fill the main screen's blocks.
#[derive(Clone, Copy, Debug)]
pub struct Fills {
    pub cpu: Color,
    pub mem: Color,
    pub disk: Color,
    pub bad: Color,
    pub gpus: [Color; 4],
}

/// Each resource keeps one colour everywhere, so a glance is enough to know what a graph shows.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// Behind everything. `Reset` leaves the terminal's own background.
    pub ground: Color,
    /// Text on a bright fill.
    pub ink: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub select: Color,
    pub cpu: Color,
    pub mem: Color,
    pub gpu: Color,
    pub net: Color,
    pub disk: Color,
    pub warn: Color,
    pub bad: Color,
    pub panel: Color,
    /// One per card, used again from the start when there are more.
    pub gpus: [Color; 4],
    pub fill: Fills,
}

/// How a block is painted: below its level, above it, and where the recent past differs.
#[derive(Clone, Copy, Debug)]
pub struct Tones {
    pub fill: Color,
    pub dip: Color,
    pub past: Color,
    pub empty: Color,
    pub inside: Color,
    pub outside: Color,
}

const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const WHITE: Color = rgb(0xffffff);
const BLACK: Color = rgb(0x000000);

const DARK: Theme = Theme {
    ground: rgb(0x0b0c0f),
    ink: rgb(0x0d0f10),
    text: rgb(0xeef1f5),
    dim: rgb(0x8f97a3),
    faint: rgb(0x4a505c),
    select: rgb(0x1f242c),
    cpu: rgb(0xffb347),
    mem: rgb(0x74adff),
    gpu: rgb(0xa8ec4a),
    net: rgb(0xb9a3ff),
    disk: rgb(0xc9a2ff),
    warn: rgb(0xffc45e),
    bad: rgb(0xff6b5c),
    panel: rgb(0x16191f),
    gpus: [rgb(0xa8ec4a), rgb(0x3fdcb9), rgb(0xff9ac8), rgb(0xe9dc62)],
    fill: Fills {
        cpu: rgb(0xffb347),
        mem: rgb(0x74adff),
        disk: rgb(0xc9a2ff),
        bad: rgb(0xff6b5c),
        gpus: [rgb(0xa8ec4a), rgb(0x3fdcb9), rgb(0xff9ac8), rgb(0xe9dc62)],
    },
};

const LIGHT: Theme = Theme {
    ground: rgb(0xfafbfc),
    ink: rgb(0x0d0f10),
    text: rgb(0x17191d),
    dim: rgb(0x5a616e),
    faint: rgb(0xb3b8c4),
    select: rgb(0xe4e8ef),
    cpu: rgb(0x9a5b00),
    mem: rgb(0x1f5fc4),
    gpu: rgb(0x3f7600),
    net: rgb(0x6a48c8),
    disk: rgb(0x7d3fc4),
    warn: rgb(0xb85200),
    bad: rgb(0xc42b2f),
    panel: rgb(0xf0f2f5),
    gpus: [rgb(0x3f7600), rgb(0x007863), rgb(0xb02a72), rgb(0x7a6a00)],
    fill: Fills {
        cpu: rgb(0xffb23e),
        mem: rgb(0x78adff),
        disk: rgb(0xc49cfb),
        bad: rgb(0xff7365),
        gpus: [rgb(0x9fe23f), rgb(0x3dd3b1), rgb(0xff9ac8), rgb(0xe6d64f)],
    },
};

/// Uses the terminal's own 16 colours, so it follows whatever scheme the user chose.
const TERMINAL: Theme = Theme {
    ground: Color::Reset,
    ink: Color::Black,
    text: Color::Reset,
    dim: Color::Gray,
    faint: Color::DarkGray,
    select: Color::DarkGray,
    cpu: Color::Yellow,
    mem: Color::Blue,
    gpu: Color::Green,
    net: Color::Magenta,
    disk: Color::Magenta,
    warn: Color::LightRed,
    bad: Color::Red,
    panel: Color::Black,
    gpus: [Color::Green, Color::Cyan, Color::LightMagenta, Color::LightYellow],
    fill: Fills {
        cpu: Color::Yellow,
        mem: Color::Blue,
        disk: Color::Magenta,
        bad: Color::Red,
        gpus: [Color::Green, Color::Cyan, Color::LightMagenta, Color::LightYellow],
    },
};

/// `t` of the way from `a` to `b`. The terminal's own colours can't be mixed and stay as they are.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    match (a, b) {
        (Color::Rgb(r, g, bl), Color::Rgb(r2, g2, b2)) => {
            let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
            Color::Rgb(m(r, r2), m(g, g2), m(bl, b2))
        }
        _ => a,
    }
}

impl Theme {
    pub fn card(&self, i: usize) -> Color {
        self.gpus[i % self.gpus.len()]
    }

    /// `strong` is for the big block and for anything nearly full.
    pub fn tones(&self, c: Color, strong: bool) -> Tones {
        let to = |t| mix(c, self.ground, t);
        let (light, dark) = match self.ground {
            Color::Rgb(r, ..) => (r > 128, r <= 128),
            _ => (false, false),
        };
        match (strong, light, dark) {
            (true, false, true) => Tones { fill: c, dip: mix(c, self.ink, 0.17), past: to(0.66), empty: to(0.86), inside: self.ink, outside: mix(c, WHITE, 0.3) },
            (false, false, true) => Tones { fill: to(0.52), dip: to(0.6), past: to(0.74), empty: to(0.87), inside: mix(c, WHITE, 0.45), outside: mix(c, WHITE, 0.2) },
            (true, true, _) => Tones { fill: c, dip: mix(c, self.ink, 0.1), past: to(0.55), empty: to(0.78), inside: self.ink, outside: mix(c, BLACK, 0.62) },
            (false, true, _) => Tones { fill: to(0.4), dip: to(0.48), past: to(0.7), empty: to(0.83), inside: mix(c, BLACK, 0.7), outside: mix(c, BLACK, 0.62) },
            _ => Tones { fill: c, dip: c, past: self.faint, empty: self.ground, inside: self.ink, outside: c },
        }
    }
}

pub fn pick(name: &str) -> Theme {
    match name {
        "dark" => DARK,
        "light" => LIGHT,
        "terminal" => TERMINAL,
        _ => match std::env::var("COLORTERM").as_deref() {
            Ok("truecolor" | "24bit") => DARK,
            _ => TERMINAL,
        },
    }
}
