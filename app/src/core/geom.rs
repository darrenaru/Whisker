//! Plain drawing data: colours, vector paths and pictures. canvas.rs turns
//! them into Direct2D objects.

/// Straight (not premultiplied) RGBA, each 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        let f = |v: u8| v as f32 / 255.0;
        Self { r: f(r), g: f(g), b: f(b), a: f(a) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Quad((f32, f32), (f32, f32)),
    Cubic((f32, f32), (f32, f32), (f32, f32)),
    Close,
}

/// Figures that each start with a `Move`; made by `PathBuilder`.
#[derive(Clone, Debug)]
pub struct Path {
    pub segments: Vec<Segment>,
}

#[derive(Default)]
pub struct PathBuilder {
    segments: Vec<Segment>,
    /// Where the current figure started.
    start: (f32, f32),
}

/// Control point distance for a quarter circle of radius 1.
pub const KAPPA: f32 = 0.552_284_8;

impl PathBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        if let Some(Segment::Move(..)) = self.segments.last() {
            self.segments.pop();
        }
        self.start = (x, y);
        self.segments.push(Segment::Move(x, y));
    }

    /// Drawing on after a `close` (or from nothing) starts a figure there.
    fn draw(&mut self, s: Segment) {
        if matches!(self.segments.last(), None | Some(Segment::Close)) {
            self.segments.push(Segment::Move(self.start.0, self.start.1));
        }
        self.segments.push(s);
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.draw(Segment::Line(x, y));
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.draw(Segment::Quad((cx, cy), (x, y)));
    }

    pub fn cubic_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.draw(Segment::Cubic((ax, ay), (bx, by), (x, y)));
    }

    pub fn close(&mut self) {
        if !matches!(self.segments.last(), None | Some(Segment::Close)) {
            self.segments.push(Segment::Close);
        }
    }

    pub fn push_circle(&mut self, cx: f32, cy: f32, r: f32) {
        let k = KAPPA * r;
        self.move_to(cx + r, cy);
        self.cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r);
        self.cubic_to(cx - k, cy + r, cx - r, cy + k, cx - r, cy);
        self.cubic_to(cx - r, cy - k, cx - k, cy - r, cx, cy - r);
        self.cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy);
        self.close();
    }

    pub fn push_rect(&mut self, left: f32, top: f32, right: f32, bottom: f32) {
        self.move_to(left, top);
        self.line_to(right, top);
        self.line_to(right, bottom);
        self.line_to(left, bottom);
        self.close();
    }

    /// The path, or None when nothing was drawn.
    pub fn finish(mut self) -> Option<Path> {
        if let Some(Segment::Move(..)) = self.segments.last() {
            self.segments.pop();
        }
        (!self.segments.is_empty()).then_some(Path { segments: self.segments })
    }
}

/// A picture: premultiplied RGBA, 8 bits each, rows top to bottom.
#[derive(Clone, Debug)]
pub struct Pixmap {
    w: u32,
    h: u32,
    data: Vec<u8>,
}

impl Pixmap {
    /// All transparent.
    pub fn new(w: u32, h: u32) -> Self {
        Self { w, h, data: vec![0; w as usize * h as usize * 4] }
    }

    /// None when the size is empty or does not match the data.
    pub fn from_vec(data: Vec<u8>, w: u32, h: u32) -> Option<Self> {
        (w > 0 && h > 0 && data.len() == w as usize * h as usize * 4).then_some(Self { w, h, data })
    }

    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// The `w`×`h` pixels from `(x, y)`, which must lie inside.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Self {
        let row = |r: u32| ((y + r) * self.w + x) as usize * 4;
        let data = (0..h).flat_map(|r| &self.data[row(r)..row(r) + w as usize * 4]).copied().collect();
        Self { w, h, data }
    }

    /// Straight RGBA, as PNG files hold it.
    pub fn straight(&self) -> Vec<u8> {
        let mut px = self.data.clone();
        for p in px.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] != 0 && p[3] != 255) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
        px
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_starts_each_figure_with_a_move() {
        let mut pb = PathBuilder::new();
        pb.move_to(9.0, 9.0);
        pb.move_to(1.0, 2.0);
        pb.line_to(3.0, 4.0);
        pb.close();
        pb.line_to(5.0, 6.0);
        pb.move_to(7.0, 7.0);
        let want = [Segment::Move(1.0, 2.0), Segment::Line(3.0, 4.0), Segment::Close, Segment::Move(1.0, 2.0), Segment::Line(5.0, 6.0)];
        assert_eq!(pb.finish().unwrap().segments, want);
        assert!(PathBuilder::new().finish().is_none());
        let mut only_move = PathBuilder::new();
        only_move.move_to(1.0, 1.0);
        assert!(only_move.finish().is_none());
    }

    #[test]
    fn a_crop_takes_the_right_pixels() {
        let px = Pixmap::from_vec((0..48).collect(), 4, 3).unwrap();
        assert_eq!(px.crop(1, 1, 2, 2).data(), [20, 21, 22, 23, 24, 25, 26, 27, 36, 37, 38, 39, 40, 41, 42, 43]);
        assert!(Pixmap::from_vec(vec![0; 5], 1, 1).is_none());
    }
}
