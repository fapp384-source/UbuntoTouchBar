use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use crate::terminal::TerminalState;

#[derive(Clone, Copy)]
struct Rgb(u8, u8, u8);

pub struct Renderer<'a> {
    font: FontRef<'a>,
    scale: PxScale,
    cell_width: usize,
    row_height: usize,
    controls_width: usize,
}

impl<'a> Renderer<'a> {
    pub fn new(font_bytes: &'a [u8], font_size: f32, controls_width: usize) -> anyhow::Result<Self> {
        let font = FontRef::try_from_slice(font_bytes).map_err(|_| anyhow::anyhow!("invalid font file"))?;
        let scale = PxScale::from(font_size);
        let cell_width = font.as_scaled(scale).h_advance(font.glyph_id('M')).ceil().max(7.0) as usize;
        Ok(Self { font, scale, cell_width, row_height: 29, controls_width })
    }

    pub fn terminal_cols(&self, total_width: usize) -> u16 {
        let control = self.controls_width.min(total_width / 3);
        ((total_width.saturating_sub(control + 16)) / self.cell_width).clamp(20, 300) as u16
    }

    pub fn controls_width(&self, total_width: usize) -> usize {
        self.controls_width.min(total_width / 3)
    }

    pub fn render(&self, canvas: &mut [u32], width: usize, height: usize, state: &TerminalState) {
        canvas.fill(argb(Rgb(0, 0, 0)));
        let controls = self.controls_width(width);
        let terminal_width = width.saturating_sub(controls);
        let screen = state.parser.screen();
        let (rows, cols) = screen.size();
        let visible_rows = (height / self.row_height).max(1).min(2) as u16;

        for visual_row in 0..visible_rows {
            let terminal_row = state.row_offset.saturating_add(visual_row);
            if terminal_row >= rows { continue; }
            for col in 0..cols {
                let x = 8 + col as usize * self.cell_width;
                if x + self.cell_width > terminal_width { break; }
                let Some(cell) = screen.cell(terminal_row, col) else { continue; };
                if cell.is_wide_continuation() { continue; }
                let mut fg = terminal_color(cell.fgcolor(), true);
                let mut bg = terminal_color(cell.bgcolor(), false);
                if cell.bold() { fg = brighten(fg); }
                if cell.dim() { fg = dim(fg); }
                if cell.inverse() { std::mem::swap(&mut fg, &mut bg); }
                fill_rect(canvas, width, height, x, visual_row as usize * self.row_height,
                    self.cell_width * if cell.is_wide() { 2 } else { 1 }, self.row_height, bg);
                if cell.has_contents() {
                    self.draw_text(canvas, width, height, cell.contents(), x,
                        visual_row as usize * self.row_height + 23, fg, terminal_width);
                }
                if cell.underline() {
                    fill_rect(canvas, width, height, x, visual_row as usize * self.row_height + 25,
                        self.cell_width, 1, fg);
                }
            }
        }

        if !screen.hide_cursor() && screen.scrollback() == 0 {
            let (cursor_row, cursor_col) = screen.cursor_position();
            if cursor_row >= state.row_offset && cursor_row < state.row_offset + visible_rows {
                let x = 8 + cursor_col as usize * self.cell_width;
                let y = (cursor_row - state.row_offset) as usize * self.row_height + 26;
                if x < terminal_width { fill_rect(canvas, width, height, x, y, self.cell_width, 2, Rgb(255, 214, 10)); }
            }
        }

        if !state.status.is_empty() && !state.session_alive {
            fill_rect(canvas, width, height, 0, 0, terminal_width, height, Rgb(0, 0, 0));
            self.draw_text(canvas, width, height, &state.status, 10, 37, Rgb(255, 214, 10), terminal_width.saturating_sub(8));
        }
        self.draw_controls(canvas, width, height, controls, state.following);
    }

    fn draw_controls(&self, canvas: &mut [u32], width: usize, height: usize, controls: usize, following: bool) {
        let start = width.saturating_sub(controls);
        fill_rect(canvas, width, height, start, 0, controls, height, Rgb(12, 12, 14));
        let labels = ["UP", "DN", if following { "LIVE" } else { "END" }, "ESC", "ENTER", "^C"];
        let segment = (controls / labels.len()).max(1);
        for (index, label) in labels.iter().enumerate() {
            let x = start + index * segment;
            if index > 0 { fill_rect(canvas, width, height, x, 6, 1, height.saturating_sub(12), Rgb(52, 52, 58)); }
            let text_width = label.chars().count() * self.cell_width;
            let tx = x + segment.saturating_sub(text_width) / 2;
            let color = if *label == "LIVE" { Rgb(65, 220, 120) } else { Rgb(235, 235, 240) };
            self.draw_text(canvas, width, height, label, tx, 37, color, (x + segment).min(width));
        }
    }

    fn draw_text(&self, canvas: &mut [u32], width: usize, height: usize, text: &str,
                 start_x: usize, baseline_y: usize, color: Rgb, max_x: usize) {
        let scaled = self.font.as_scaled(self.scale);
        let mut pen_x = start_x as f32;
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' { continue; }
            if pen_x >= max_x as f32 { break; }
            let glyph_id = self.font.glyph_id(ch);
            let glyph = scaled.scaled_glyph(ch);
            if let Some(outlined) = self.font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, coverage| {
                    let px = (pen_x + bounds.min.x + gx as f32).floor() as i32;
                    let py = (baseline_y as f32 + bounds.min.y + gy as f32).floor() as i32;
                    if px >= 0 && py >= 0 && (px as usize) < width && (py as usize) < height && (px as usize) < max_x {
                        blend(&mut canvas[py as usize * width + px as usize], color, coverage);
                    }
                });
            }
            pen_x += scaled.h_advance(glyph_id);
        }
    }
}

fn terminal_color(color: vt100::Color, foreground: bool) -> Rgb {
    match color {
        vt100::Color::Default => if foreground { Rgb(224, 224, 230) } else { Rgb(0, 0, 0) },
        vt100::Color::Idx(index) => xterm(index),
        vt100::Color::Rgb(r, g, b) => Rgb(r, g, b),
    }
}

fn xterm(index: u8) -> Rgb {
    const BASE: [Rgb; 16] = [
        Rgb(0,0,0), Rgb(205,49,49), Rgb(13,188,121), Rgb(229,229,16),
        Rgb(36,114,200), Rgb(188,63,188), Rgb(17,168,205), Rgb(229,229,229),
        Rgb(102,102,102), Rgb(241,76,76), Rgb(35,209,139), Rgb(245,245,67),
        Rgb(59,142,234), Rgb(214,112,214), Rgb(41,184,219), Rgb(255,255,255),
    ];
    if index < 16 { return BASE[index as usize]; }
    if index < 232 {
        let n = index - 16;
        let r = n / 36;
        let g = (n % 36) / 6;
        let b = n % 6;
        let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        return Rgb(level(r), level(g), level(b));
    }
    let gray = 8 + (index - 232) * 10;
    Rgb(gray, gray, gray)
}

fn brighten(c: Rgb) -> Rgb { Rgb(c.0.saturating_add(28), c.1.saturating_add(28), c.2.saturating_add(28)) }
fn dim(c: Rgb) -> Rgb { Rgb(c.0 / 2, c.1 / 2, c.2 / 2) }
fn argb(c: Rgb) -> u32 { 0xff00_0000 | (c.0 as u32) << 16 | (c.1 as u32) << 8 | c.2 as u32 }

fn fill_rect(canvas: &mut [u32], width: usize, height: usize, x: usize, y: usize, w: usize, h: usize, color: Rgb) {
    let x2 = (x + w).min(width);
    let y2 = (y + h).min(height);
    let value = argb(color);
    for py in y.min(height)..y2 {
        canvas[py * width + x.min(width)..py * width + x2].fill(value);
    }
}

fn blend(pixel: &mut u32, color: Rgb, coverage: f32) {
    let a = coverage.clamp(0.0, 1.0);
    let old_r = ((*pixel >> 16) & 0xff) as f32;
    let old_g = ((*pixel >> 8) & 0xff) as f32;
    let old_b = (*pixel & 0xff) as f32;
    let r = (color.0 as f32 * a + old_r * (1.0 - a)) as u32;
    let g = (color.1 as f32 * a + old_g * (1.0 - a)) as u32;
    let b = (color.2 as f32 * a + old_b * (1.0 - a)) as u32;
    *pixel = 0xff00_0000 | (r << 16) | (g << 8) | b;
}
