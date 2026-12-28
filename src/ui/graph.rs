//! Small graphs drawn with text characters.
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

pub const BARS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// Filled graph from braille dots: two readings per character, newest on the right.
/// `None` leaves a gap, which is how times without data appear.
pub fn area(buf: &mut Buffer, r: Rect, values: &[Option<f32>], max: f32, color: Color, hot: Option<(f32, Color)>) {
    const LEFT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
    const RIGHT: [u32; 4] = [0x80, 0x20, 0x10, 0x08];
    let (w, h) = (r.width as usize, r.height as usize);
    if w == 0 || h == 0 {
        return;
    }
    let slots = w * 2;
    let skip = values.len().saturating_sub(slots);
    let pad = slots - (values.len() - skip);
    let at = |i: usize| if i < pad { None } else { values[skip + i - pad] };
    let dots = |v: Option<f32>| {
        v.map_or(0, |v| {
            let d = (v / max.max(f32::EPSILON)).clamp(0.0, 1.0) * (h * 4) as f32;
            // A flat line at the bottom shows there is data, just none in use.
            (d.round() as usize).max(1)
        })
    };
    for x in 0..w {
        let (a, b) = (at(x * 2), at(x * 2 + 1));
        let (da, db) = (dots(a), dots(b));
        let peak = a.unwrap_or(0.0).max(b.unwrap_or(0.0));
        let c = hot.filter(|(limit, _)| peak >= *limit).map_or(color, |(_, c)| c);
        for row in 0..h {
            let below = (h - 1 - row) * 4;
            let mut bits = 0;
            for d in 0..4 {
                if da > below + d {
                    bits |= LEFT[d];
                }
                if db > below + d {
                    bits |= RIGHT[d];
                }
            }
            if bits > 0
                && let (Some(cell), Some(ch)) = (buf.cell_mut((r.x + x as u16, r.y + row as u16)), char::from_u32(0x2800 + bits)) {
                    cell.set_char(ch).set_style(Style::new().fg(c));
                }
        }
    }
}

/// A thin horizontal meter.
pub fn meter(buf: &mut Buffer, x: u16, y: u16, w: u16, percent: f32, color: Color, empty: Color) {
    let halves = (percent.clamp(0.0, 100.0) / 100.0 * w as f32 * 2.0).round() as u16;
    for i in 0..w {
        let (ch, c) = match halves.saturating_sub(i * 2) {
            0 => ("─", empty),
            1 => ("╸", color),
            _ => ("━", color),
        };
        buf.set_string(x + i, y, ch, Style::new().fg(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_newest_on_the_right() {
        let r = Rect::new(0, 0, 3, 1);
        let mut b = Buffer::empty(r);
        area(&mut b, r, &[Some(0.0), Some(100.0)], 100.0, Color::Red, None);
        assert_eq!(b[(0, 0)].symbol(), " ");
        assert_eq!(b[(2, 0)].symbol(), "⣸");
    }
}
