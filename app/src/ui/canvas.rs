//! The drawing surface: Direct2D for shapes, DirectWrite for text (text.rs).
//!
//! Everything is given in logical pixels; the canvas scales to physical pixels
//! itself (`scale` = the monitor's DPI factor). The shape API is the one
//! whisker-old's renderer offered, so Whisker's cat (cat.rs) draws unchanged.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use windows::core::{Interface, Result as WinResult};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE, D2D1_FILL_MODE_ALTERNATE, D2D1_FILL_MODE_WINDING, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Brush, ID2D1DeviceContext, ID2D1GradientStopCollection, ID2D1PathGeometry1, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES1,
    D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_ROUND,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_CUBIC,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_MAP_OPTIONS_READ,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout, DWRITE_TEXT_RANGE};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM};
use windows::Win32::Graphics::Dxgi::IDXGISurface;

use crate::core::geom::{Color, Path, PathBuilder, Pixmap, Segment, KAPPA};
use crate::platform::gpu::{self, Gpu};
use crate::platform::wic;
use crate::ui::text::{self, FontWeight, Fonts, RichAlign, RichLayout, RichSpan};

/// A laid-out line of text.
struct TextLine {
    layout: IDWriteTextLayout,
    /// Logical width.
    width: f32,
    used: u64,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct TextKey {
    text: String,
    size_q: u32,
    weight: u16,
}

/// The clip pushed on the device context.
#[derive(Clone, Copy, PartialEq)]
enum Clip {
    None,
    Rect,
    Layer,
}

/// A picture kept on the GPU; holding the pixmap keeps its address its own.
struct Upload {
    _pixmap: Arc<Pixmap>,
    bitmap: ID2D1Bitmap1,
    used: u64,
}

/// The colours of a gradient, kept on the GPU: making them costs far more than
/// drawing with them, and nearly every frame wants the same few.
struct Gradient {
    stops: ID2D1GradientStopCollection,
    used: u64,
}

pub struct Canvas {
    gpu: Rc<Gpu>,
    dc: ID2D1DeviceContext,
    target: ID2D1Bitmap1,
    solid: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle1,
    /// Between BeginDraw and EndDraw.
    drawing: Cell<bool>,
    clip: Cell<Clip>,
    pw: u32,
    ph: u32,
    pub scale: f32,
    /// Where logical (0, 0) is drawn: everything drawn is shifted by it.
    origin: (f32, f32),
    /// Text is not held to whole pixels (see `glide`).
    glide: bool,
    fonts: Rc<Fonts>,
    text_cache: HashMap<TextKey, TextLine>,
    /// Tells canvases apart: a `RichLayout` holds brushes of the one that made it.
    pub id: u64,
    images: HashMap<*const Pixmap, Upload>,
    /// By each stop's place and colour (the floats' bits).
    gradients: RefCell<HashMap<Vec<[u32; 5]>, Gradient>>,
    tick: u64,
}

fn bitmap_props(format: DXGI_FORMAT, options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        colorContext: ManuallyDrop::new(None),
    }
}

fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn ltrb(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    D2D1_ROUNDED_RECT { rect: ltrb(x, y, w, h), radiusX: r, radiusY: r }
}

const IDENTITY: Matrix3x2 = Matrix3x2 { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, m31: 0.0, m32: 0.0 };

impl Canvas {
    /// A canvas of its own, off screen (snapshots, the tray icon).
    pub fn new(logical_w: u32, logical_h: u32, scale: f32) -> Self {
        Self::create(logical_w, logical_h, scale, None).expect("a Direct2D canvas")
    }

    /// A canvas that draws straight into the window's swap chain.
    pub fn on_surface(logical_w: u32, logical_h: u32, scale: f32, surface: &IDXGISurface) -> WinResult<Self> {
        Self::create(logical_w, logical_h, scale, Some(surface))
    }

    fn create(logical_w: u32, logical_h: u32, scale: f32, surface: Option<&IDXGISurface>) -> WinResult<Self> {
        let pw = ((logical_w as f32 * scale).round() as u32).max(1);
        let ph = ((logical_h as f32 * scale).round() as u32).max(1);
        let gpu = gpu::shared()?;
        let (dc, target, solid, round) = unsafe {
            let dc = gpu.device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let target = match surface {
                Some(s) => {
                    let props = bitmap_props(DXGI_FORMAT_R8G8B8A8_UNORM, D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW);
                    dc.CreateBitmapFromDxgiSurface(s, Some(&props))?
                }
                None => {
                    let props = bitmap_props(DXGI_FORMAT_R8G8B8A8_UNORM, D2D1_BITMAP_OPTIONS_TARGET);
                    dc.CreateBitmap(D2D_SIZE_U { width: pw, height: ph }, None, 0, &props)?
                }
            };
            dc.SetTarget(&target);
            let solid = dc.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let style = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 4.0,
                ..Default::default()
            };
            let round = gpu.factory.CreateStrokeStyle(&style, None)?;
            (dc, target, solid, round)
        };
        let fonts = text::shared()?;
        unsafe {
            // The surface has alpha: ClearType cannot be used on it.
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.SetTextRenderingParams(&fonts.rendering);
        }
        static IDS: AtomicU64 = AtomicU64::new(0);
        let mut canvas = Self {
            gpu,
            dc,
            target,
            solid,
            round,
            drawing: Cell::new(false),
            clip: Cell::new(Clip::None),
            pw,
            ph,
            scale,
            origin: (0.0, 0.0),
            glide: false,
            fonts,
            text_cache: HashMap::new(),
            id: IDS.fetch_add(1, Ordering::Relaxed),
            images: HashMap::new(),
            gradients: RefCell::default(),
            tick: 0,
        };
        canvas.clear();
        Ok(canvas)
    }

    /// The device context, inside a frame (started here if need be).
    fn dc(&self) -> &ID2D1DeviceContext {
        if !self.drawing.replace(true) {
            unsafe { self.dc.BeginDraw() };
        }
        &self.dc
    }

    /// Ends the frame and hands it to the GPU; an error means the device is
    /// lost. The clip does not outlive the frame.
    pub fn finish(&self) -> WinResult<()> {
        if !self.drawing.get() {
            return Ok(());
        }
        self.pop_clip();
        self.drawing.set(false);
        unsafe { self.dc.EndDraw(None, None) }
    }

    fn apply_transform(&self) {
        let s = self.scale;
        let m = Matrix3x2 { m11: s, m12: 0.0, m21: 0.0, m22: s, m31: self.origin.0 * s, m32: self.origin.1 * s };
        unsafe { self.dc.SetTransform(&m) };
    }

    /// Moves logical (0, 0) to `(x, y)` (in unshifted logical pixels): a
    /// view drawn in its own coordinates lands there.
    pub fn set_origin(&mut self, x: f32, y: f32) {
        self.origin = (x, y);
        self.apply_transform();
    }

    /// Starts a frame: transparent everywhere, no clip, no shift.
    pub fn clear(&mut self) {
        self.pop_clip();
        self.set_origin(0.0, 0.0);
        unsafe { self.dc().Clear(None) };
        self.tick += 1;
        let cutoff = self.tick.saturating_sub(120);
        if self.text_cache.len() > 600 {
            self.text_cache.retain(|_, m| m.used > cutoff);
        }
        self.images.retain(|_, u| u.used >= cutoff);
        self.gradients.get_mut().retain(|_, g| g.used >= cutoff);
    }

    fn pop_clip(&self) {
        match self.clip.replace(Clip::None) {
            Clip::None => {}
            Clip::Rect => unsafe { self.dc.PopAxisAlignedClip() },
            Clip::Layer => unsafe { self.dc.PopLayer() },
        }
    }

    /// Clips everything drawn next to a rounded rectangle; None removes the clip.
    pub fn set_clip(&mut self, rect: Option<(f32, f32, f32, f32, f32)>) {
        self.pop_clip();
        let Some((x, y, w, h, r)) = rect.filter(|(_, _, w, h, _)| *w > 0.0 && *h > 0.0) else { return };
        let dc = self.dc();
        let bounds = ltrb(x, y, w, h);
        unsafe {
            if r <= 0.0 {
                dc.PushAxisAlignedClip(&bounds, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                self.clip.set(Clip::Rect);
                return;
            }
            let Ok(shape) = self.gpu.factory.CreateRoundedRectangleGeometry(&rounded(x, y, w, h, r)) else { return };
            let mut layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: bounds,
                geometricMask: ManuallyDrop::new(shape.cast().ok()),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: IDENTITY,
                opacity: 1.0,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            dc.PushLayer(&layer, None);
            ManuallyDrop::drop(&mut layer.geometricMask);
        }
        self.clip.set(Clip::Layer);
    }

    fn solid(&self, color: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.solid.SetColor(&d2d_color(color)) };
        &self.solid
    }

    fn geometry(&self, path: &Path, mode: D2D1_FILL_MODE) -> WinResult<ID2D1PathGeometry1> {
        unsafe {
            let geometry = self.gpu.factory.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            sink.SetFillMode(mode);
            let to = |p: (f32, f32)| pt(p.0, p.1);
            let mut open = false;
            for seg in &path.segments {
                match *seg {
                    Segment::Move(x, y) => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                    }
                    Segment::Line(x, y) => sink.AddLine(pt(x, y)),
                    Segment::Quad(c, p) => sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: to(c), point2: to(p) }),
                    Segment::Cubic(a, b, p) => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: to(a), point2: to(b), point3: to(p) }),
                    Segment::Close => {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                }
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
            Ok(geometry)
        }
    }

    fn fill_with(&self, path: &Path, brush: &ID2D1Brush, mode: D2D1_FILL_MODE) {
        if let Ok(g) = self.geometry(path, mode) {
            unsafe { self.dc().FillGeometry(&g, brush, None) };
        }
    }

    fn stroke_with(&self, path: &Path, width: f32, brush: &ID2D1Brush) {
        if let Ok(g) = self.geometry(path, D2D1_FILL_MODE_WINDING) {
            unsafe { self.dc().DrawGeometry(&g, brush, width, &self.round) };
        }
    }

    fn gradient(&self, stops: &[(f32, Color)]) -> WinResult<ID2D1GradientStopCollection> {
        let key: Vec<[u32; 5]> = stops.iter().map(|(at, c)| [*at, c.r, c.g, c.b, c.a].map(f32::to_bits)).collect();
        match self.gradients.borrow_mut().entry(key) {
            Entry::Occupied(mut e) => {
                e.get_mut().used = self.tick;
                Ok(e.get().stops.clone())
            }
            Entry::Vacant(e) => {
                let stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(at, c)| D2D1_GRADIENT_STOP { position: *at, color: d2d_color(*c) }).collect();
                let rt: &ID2D1RenderTarget = &self.dc;
                let stops = unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)? };
                e.insert(Gradient { stops: stops.clone(), used: self.tick });
                Ok(stops)
            }
        }
    }

    fn linear(&self, from: (f32, f32), to: (f32, f32), stops: &[(f32, Color)]) -> WinResult<ID2D1Brush> {
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(from.0, from.1), endPoint: pt(to.0, to.1) };
        let stops = self.gradient(stops)?;
        unsafe {
            let rt: &ID2D1RenderTarget = &self.dc;
            rt.CreateLinearGradientBrush(&props, None, &stops)?.cast()
        }
    }

    /// Premultiplied RGBA pixels as a bitmap on the GPU.
    fn upload(&self, px: &Pixmap) -> WinResult<ID2D1Bitmap1> {
        let size = D2D_SIZE_U { width: px.width(), height: px.height() };
        let props = bitmap_props(DXGI_FORMAT_R8G8B8A8_UNORM, D2D1_BITMAP_OPTIONS_NONE);
        unsafe { self.dc.CreateBitmap(size, Some(px.data().as_ptr().cast()), px.width() * 4, &props) }
    }

    /// `upload`, remembered while the picture keeps being drawn.
    fn cached_upload(&mut self, px: &Arc<Pixmap>) -> WinResult<ID2D1Bitmap1> {
        let key = Arc::as_ptr(px);
        if let Some(u) = self.images.get_mut(&key) {
            u.used = self.tick;
            return Ok(u.bitmap.clone());
        }
        let bitmap = self.upload(px)?;
        self.images.insert(key, Upload { _pixmap: px.clone(), bitmap: bitmap.clone(), used: self.tick });
        Ok(bitmap)
    }

    /// A bitmap pixel for pixel, at whole physical pixels.
    fn blit_bitmap(&self, bitmap: &ID2D1Bitmap1, x: i32, y: i32, opacity: f32) {
        unsafe {
            let size = bitmap.GetPixelSize();
            let dst = ltrb(x as f32, y as f32, size.width as f32, size.height as f32);
            let dc = self.dc();
            dc.SetTransform(&IDENTITY);
            dc.DrawBitmap(bitmap, Some(&dst), opacity, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
        }
        self.apply_transform();
    }

    /// A picture as it is, its top-left at physical `(x, y)` (contact sheets).
    pub fn draw_pixmap(&mut self, px: &Pixmap, x: i32, y: i32) {
        if let Ok(b) = self.upload(px) {
            self.blit_bitmap(&b, x, y, 1.0);
        }
    }

    pub fn fill_path(&mut self, path: &Path, color: Color) {
        self.fill_with(path, self.solid(color), D2D1_FILL_MODE_WINDING);
    }

    /// Fills with the even-odd rule, so an inner subpath is a hole
    /// whichever way it winds.
    pub fn fill_path_even_odd(&mut self, path: &Path, color: Color) {
        self.fill_with(path, self.solid(color), D2D1_FILL_MODE_ALTERNATE);
    }

    pub fn stroke_path(&mut self, path: &Path, width: f32, color: Color) {
        self.stroke_with(path, width, self.solid(color));
    }

    /// The notch's glowing rim, from whisker-old: a thin, sharp line along the
    /// left, bottom and right edges with a soft glow, fading out going up.
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_notch_rim(&mut self, x: f32, y: f32, w: f32, h: f32, bottom_r: f32, rgb: [u8; 3], intensity: f32) {
        if w <= 8.0 || h <= 8.0 || intensity <= 0.01 {
            return;
        }
        let inset = 0.7;
        let (x0, x1, yb) = (x + inset, x + w - inset, y + h - inset);
        let br = bottom_r.min(w * 0.45).min(h - 2.0).max(2.0);
        let k = KAPPA * br;
        let top = y + h * 0.2;
        let mut pb = PathBuilder::new();
        pb.move_to(x0, top);
        pb.line_to(x0, yb - br);
        pb.cubic_to(x0, yb - br + k, x0 + br - k, yb, x0 + br, yb);
        pb.line_to(x1 - br, yb);
        pb.cubic_to(x1 - br + k, yb, x1, yb - br + k, x1, yb - br);
        pb.line_to(x1, top);
        let Some(path) = pb.finish() else { return };
        // The colour at full strength: how strong it is, is the brush's opacity.
        let c = |m: f32| Color { a: m, ..Color::from_rgba8(rgb[0], rgb[1], rgb[2], 255) };
        let Ok(brush) = self.linear((0.0, top), (0.0, yb), &[(0.0, c(0.0)), (0.55, c(0.5)), (1.0, c(1.0))]) else { return };
        let Ok(line) = self.geometry(&path, D2D1_FILL_MODE_WINDING) else { return };
        for (width, alpha) in [(6.0f32, 0.12f32), (3.0, 0.3), (1.4, 0.95)] {
            unsafe {
                brush.SetOpacity((alpha * intensity).clamp(0.0, 1.0));
                self.dc().DrawGeometry(&line, &brush, width, &self.round);
            }
        }
    }

    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if w > 0.0 && h > 0.0 {
            unsafe { self.dc().FillRectangle(&ltrb(x, y, w, h), self.solid(color)) };
        }
    }

    pub fn fill_rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
        self.fill_rounded_with(x, y, w, h, r, self.solid(color));
    }

    fn fill_rounded_with(&self, x: f32, y: f32, w: f32, h: f32, r: f32, brush: &ID2D1Brush) {
        if w > 0.0 && h > 0.0 {
            unsafe { self.dc().FillRoundedRectangle(&rounded(x, y, w, h, r), brush) };
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stroke_rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, color: Color) {
        if w > 0.0 && h > 0.0 {
            unsafe { self.dc().DrawRoundedRectangle(&rounded(x, y, w, h, r), self.solid(color), width, &self.round) };
        }
    }

    /// A rounded rectangle filled with a vertical gradient from `top` to `bottom`.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect_vgradient(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, top: Color, bottom: Color) {
        if let Ok(brush) = self.linear((x, y), (x, y + h), &[(0.0, top), (1.0, bottom)]) {
            self.fill_rounded_with(x, y, w, h, r, &brush);
        }
    }

    /// Any path filled top → bottom through `stops` (offset, colour), from `y0` to `y1`.
    pub fn fill_path_vgradient(&mut self, path: &Path, y0: f32, y1: f32, stops: &[(f32, Color)]) {
        if let Ok(brush) = self.linear((0.0, y0), (0.0, y1.max(y0 + 0.01)), stops) {
            self.fill_with(path, &brush, D2D1_FILL_MODE_WINDING);
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        self.fill_ellipse(cx, cy, r, r, color);
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, width: f32, color: Color) {
        self.stroke_ellipse(cx, cy, r, r, width, color);
    }

    pub fn fill_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, color: Color) {
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rx.max(0.005), radiusY: ry.max(0.005) };
        unsafe { self.dc().FillEllipse(&e, self.solid(color)) };
    }

    pub fn stroke_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, width: f32, color: Color) {
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rx.max(0.005), radiusY: ry.max(0.005) };
        unsafe { self.dc().DrawEllipse(&e, self.solid(color), width, &self.round) };
    }

    /// An arc of a circle from `start` sweeping `sweep` radians (clockwise, 0 = right).
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_arc(&mut self, cx: f32, cy: f32, r: f32, start: f32, sweep: f32, width: f32, color: Color) {
        let steps = ((sweep.abs() / std::f32::consts::TAU) * 64.0).ceil().max(2.0) as usize;
        let mut pb = PathBuilder::new();
        for i in 0..=steps {
            let a = start + sweep * i as f32 / steps as f32;
            let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(p) = pb.finish() {
            self.stroke_path(&p, width, color);
        }
    }

    pub fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color) {
        unsafe { self.dc().DrawLine(pt(x1, y1), pt(x2, y2), self.solid(color), width, &self.round) };
    }

    /// A picture (premultiplied RGBA) scaled into a rounded rectangle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_image(&mut self, img: &Arc<Pixmap>, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let Ok(bitmap) = self.cached_upload(img) else { return };
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let how = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_CUBIC,
        };
        let place = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform: Matrix3x2 { m11: w / iw, m12: 0.0, m21: 0.0, m22: h / ih, m31: x, m32: y } };
        if let Ok(brush) = unsafe { self.dc.CreateBitmapBrush(&bitmap, Some(&how), Some(&place)) } {
            self.fill_rounded_with(x, y, w, h, r, &brush);
        }
    }

    /// A rounded rectangle filled left → right through `stops` (offset, colour).
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect_hgradient(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, stops: &[(f32, Color)]) {
        if let Ok(brush) = self.linear((x, y), (x + w, y), stops) {
            self.fill_rounded_with(x, y, w, h, r, &brush);
        }
    }

    /// A soft round glow: `inner` at the centre fading to nothing at `radius`.
    pub fn fill_radial_glow(&mut self, cx: f32, cy: f32, radius: f32, inner: Color) {
        if radius <= 0.1 || inner.a <= 0.001 {
            return;
        }
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: pt(cx, cy), gradientOriginOffset: pt(0.0, 0.0), radiusX: radius, radiusY: radius };
        // As in the rim: one set of colours however strong the glow is.
        let c = |m: f32| Color { a: m, ..inner };
        let place = D2D1_BRUSH_PROPERTIES { opacity: inner.a, transform: IDENTITY };
        let brush = self.gradient(&[(0.0, c(1.0)), (0.45, c(0.45)), (1.0, c(0.0))]).and_then(|stops| unsafe {
            let rt: &ID2D1RenderTarget = &self.dc;
            rt.CreateRadialGradientBrush(&props, Some(&place), &stops)
        });
        if let Ok(brush) = brush {
            let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: radius, radiusY: radius };
            unsafe { self.dc().FillEllipse(&e, &brush) };
        }
    }

    // ── Text ────────────────────────────────────────────────────────────────

    fn layout(&mut self, text: &str, size: f32, weight: FontWeight) -> Option<&TextLine> {
        let key = TextKey { text: text.to_string(), size_q: (size * 100.0) as u32, weight: weight.0 };
        let line = match self.text_cache.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let (layout, width) = self.fonts.line(text, size, weight).ok()?;
                e.insert(TextLine { layout, width, used: 0 })
            }
        };
        line.used = self.tick;
        Some(line)
    }

    /// `(x, y)` moved to a whole physical pixel, so text looks the same wherever it stands.
    fn snap(&self, x: f32, y: f32) -> Vector2 {
        let s = self.scale;
        let one = |v: f32, o: f32| ((v + o) * s).round() / s - o;
        pt(one(x, self.origin.0), one(y, self.origin.1))
    }

    fn draw_layout(&self, layout: &IDWriteTextLayout, x: f32, y: f32, color: Color) {
        let (at, how) = if self.glide {
            (pt(x, y), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_NO_SNAP)
        } else {
            (self.snap(x, y), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT)
        };
        unsafe { self.dc().DrawTextLayout(at, layout, self.solid(color), how) };
    }

    /// Text drawn next stands exactly where it is put, between pixels too:
    /// for text that moves slowly, which would tremble from pixel to pixel.
    pub fn glide(&mut self, on: bool) {
        self.glide = on;
    }

    /// The nearest `y` where gliding text of this size is as sharp as text at rest.
    pub fn sharp_y(&self, y: f32, size: f32) -> f32 {
        let down = self.fonts.baseline(size) + self.origin.1;
        ((y + down) * self.scale).round() / self.scale - down
    }

    /// Width of one line of text, in logical pixels.
    pub fn measure(&mut self, text: &str, size: f32, weight: FontWeight) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        self.layout(text, size, weight).map_or(0.0, |l| l.width)
    }

    /// One line of text whose box starts at `(x, y)` (top-left). Returns its width.
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: FontWeight, color: Color) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let Some((layout, width)) = self.layout(text, size, weight).map(|l| (l.layout.clone(), l.width)) else { return 0.0 };
        self.draw_layout(&layout, x, y, color);
        width
    }

    /// `text` shortened with an ellipsis until it fits `max_w`.
    pub fn fit(&mut self, text: &str, size: f32, weight: FontWeight, max_w: f32) -> String {
        // No letter is narrower than a pixel: the end of a very long text
        // (a copied file) is never laid out.
        let end = text.char_indices().nth(max_w.max(0.0) as usize + 1).map(|(i, _)| i);
        if end.is_none() && self.measure(text, size, weight) <= max_w {
            return text.to_string();
        }
        let text = &text[..end.unwrap_or(text.len())];
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "…";
            if self.measure(&candidate, size, weight) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
    }

    /// One line, ellipsized to `max_w`. Returns the drawn width.
    #[allow(clippy::too_many_arguments)]
    pub fn text_fit(&mut self, text: &str, x: f32, y: f32, size: f32, weight: FontWeight, color: Color, max_w: f32) -> f32 {
        let s = self.fit(text, size, weight, max_w);
        self.text(&s, x, y, size, weight, color)
    }

    /// One line centred on `cx`.
    pub fn text_centered(&mut self, text: &str, cx: f32, y: f32, size: f32, weight: FontWeight, color: Color) {
        let w = self.measure(text, size, weight);
        self.text(text, cx - w / 2.0, y, size, weight, color);
    }

    /// Text wrapped to `wrap_w`, at most `max_lines` lines (the last one
    /// ellipsized). Returns the height used.
    #[allow(clippy::too_many_arguments)]
    pub fn text_wrapped(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        wrap_w: f32,
        size: f32,
        weight: FontWeight,
        color: Color,
        line_h: f32,
        max_lines: usize,
    ) -> f32 {
        let lines = self.wrap_lines(text, wrap_w, size, weight, max_lines);
        for (i, line) in lines.iter().enumerate() {
            self.text(line, x, y + i as f32 * line_h, size, weight, color);
        }
        lines.len() as f32 * line_h
    }

    /// `text` broken into lines no wider than `wrap_w` (greedy, by words; a
    /// word longer than a line is cut). Beyond `max_lines`, the last line ends in "…".
    pub fn wrap_lines(&mut self, text: &str, wrap_w: f32, size: f32, weight: FontWeight, max_lines: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        'paragraphs: for para in text.split('\n') {
            let mut line = String::new();
            for word in para.split(' ') {
                let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                if self.measure(&candidate, size, weight) <= wrap_w || line.is_empty() && word.is_empty() {
                    line = candidate;
                    continue;
                }
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                    if out.len() >= max_lines {
                        break 'paragraphs;
                    }
                }
                line = word.to_string();
                while self.measure(&line, size, weight) > wrap_w && line.chars().count() > 1 {
                    let fitted = self.fit(&line, size, weight, wrap_w);
                    let kept: String = fitted.trim_end_matches('…').to_string();
                    let n = kept.chars().count().max(1);
                    out.push(line.chars().take(n).collect());
                    line = line.chars().skip(n).collect();
                    if out.len() >= max_lines {
                        break 'paragraphs;
                    }
                }
            }
            out.push(line);
            if out.len() >= max_lines {
                break;
            }
        }
        let total: usize = text.split('\n').count();
        let truncated = out.len() >= max_lines && {
            let shown: usize = out.iter().map(|l| l.chars().count()).sum();
            shown + out.len().saturating_sub(1) < text.chars().count().saturating_sub(total - 1)
        };
        out.truncate(max_lines);
        if truncated {
            if let Some(last) = out.last_mut() {
                let more = format!("{last}…");
                *last = self.fit(&more, size, weight, wrap_w);
                if !last.ends_with('…') {
                    last.push('…');
                }
            }
        }
        out
    }

    // ── Rich text (Notes) ───────────────────────────────────────────────────

    /// One paragraph of styled spans (see `Fonts::paragraph`), for `draw_rich`
    /// on this canvas.
    pub fn rich_layout(&mut self, spans: &[RichSpan], wrap_w: f32, align: RichAlign, empty_size: f32) -> RichLayout {
        let l = self.fonts.paragraph(spans, wrap_w, align, empty_size).expect("a DirectWrite layout");
        let mut at = 0;
        for s in spans {
            let range = DWRITE_TEXT_RANGE { startPosition: at, length: s.text.encode_utf16().count() as u32 };
            at += range.length;
            let [r, g, b] = s.color;
            unsafe {
                if let Ok(brush) = self.dc.CreateSolidColorBrush(&d2d_color(Color::from_rgba8(r, g, b, 255)), None) {
                    let _ = l.layout.SetDrawingEffect(&brush, range);
                }
            }
        }
        l
    }

    /// A laid-out paragraph with its top-left at `(x, y)`.
    pub fn draw_rich(&mut self, l: &RichLayout, x: f32, y: f32) {
        self.draw_layout(&l.layout, x, y, Color::from_rgba8(255, 255, 255, 255));
    }

    /// What has been drawn so far, read back from the GPU (snapshots, the tray icon).
    pub fn pixmap(&self) -> Pixmap {
        let mut out = Pixmap::new(self.pw, self.ph);
        self.read_back(out.data_mut()).expect("reading the canvas back");
        out
    }

    fn read_back(&self, out: &mut [u8]) -> WinResult<()> {
        self.finish()?;
        let props = bitmap_props(DXGI_FORMAT_R8G8B8A8_UNORM, D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW);
        let row = self.pw as usize * 4;
        unsafe {
            let copy = self.dc.CreateBitmap(D2D_SIZE_U { width: self.pw, height: self.ph }, None, 0, &props)?;
            copy.CopyFromBitmap(None, &self.target, None)?;
            let map = copy.Map(D2D1_MAP_OPTIONS_READ)?;
            for (y, line) in out.chunks_exact_mut(row).enumerate() {
                line.copy_from_slice(std::slice::from_raw_parts(map.bits.add(y * map.pitch as usize), row));
            }
            copy.Unmap()
        }
    }

    /// Writes the canvas to a PNG file (the `--snapshot` mode).
    pub fn save_png(&self, path: &std::path::Path) -> Result<(), String> {
        wic::write_png(path, self.pw, self.ph, &self.pixmap().straight()).map_err(|e| e.to_string())
    }
}

/// The island's outline: flat top glued to the screen edge, rounded bottom
/// corners, and small concave "ears" where it meets the top edge.
pub fn island_path(x: f32, y: f32, w: f32, h: f32, bottom_r: f32, ear_r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.5 {
        return None;
    }
    let br = bottom_r.min(w / 2.0).min(h);
    let er = ear_r.min(h / 2.0);
    let k = KAPPA;
    let mut pb = PathBuilder::new();
    pb.move_to(x - er, y);
    pb.line_to(x + w + er, y);
    // right ear (concave)
    pb.cubic_to(x + w + er - er * k, y, x + w, y + er - er * k, x + w, y + er);
    pb.line_to(x + w, y + h - br);
    pb.cubic_to(x + w, y + h - br + br * k, x + w - br + br * k, y + h, x + w - br, y + h);
    pb.line_to(x + br, y + h);
    pb.cubic_to(x + br - br * k, y + h, x, y + h - br + br * k, x, y + h - br);
    pb.line_to(x, y + er);
    // left ear (concave)
    pb.cubic_to(x, y + er - er * k, x - er + er * k, y, x - er, y);
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_drawn_and_measured() {
        let mut c = Canvas::new(200, 40, 1.0);
        c.clear();
        let w = c.text("Whisker", 4.0, 4.0, 14.0, FontWeight::NORMAL, Color::from_rgba8(255, 255, 255, 255));
        assert!(w > 30.0 && w < 120.0, "{w}");
        assert!(c.pixmap().data().chunks(4).any(|p| p[3] > 0), "something was drawn");
    }

    #[test]
    fn fit_shortens_with_an_ellipsis() {
        let mut c = Canvas::new(10, 10, 1.0);
        let s = c.fit("a rather long project name indeed", 12.0, FontWeight::NORMAL, 60.0);
        assert!(s.ends_with('…'), "{s}");
        assert!(c.measure(&s, 12.0, FontWeight::NORMAL) <= 60.0);
        assert_eq!(c.fit("ok", 12.0, FontWeight::NORMAL, 60.0), "ok");
    }

    #[test]
    fn wrap_respects_width_and_line_count() {
        let mut c = Canvas::new(10, 10, 1.0);
        let lines = c.wrap_lines("one two three four five six seven eight nine ten", 60.0, 12.0, FontWeight::NORMAL, 3);
        assert_eq!(lines.len(), 3);
        assert!(lines.last().unwrap().ends_with('…'));
        for l in &lines {
            assert!(c.measure(l, 12.0, FontWeight::NORMAL) <= 62.0, "{l}");
        }
        assert_eq!(c.wrap_lines("short", 200.0, 12.0, FontWeight::NORMAL, 3), vec!["short".to_string()]);
    }

    #[test]
    fn clip_keeps_drawing_inside() {
        let mut c = Canvas::new(40, 40, 1.0);
        c.clear();
        c.set_clip(Some((10.0, 10.0, 10.0, 10.0, 0.0)));
        c.fill_rect(0.0, 0.0, 40.0, 40.0, Color::from_rgba8(255, 255, 255, 255));
        let px = c.pixmap();
        let a = |x: usize, y: usize| px.data()[(y * 40 + x) * 4 + 3];
        assert_eq!(a(2, 2), 0);
        assert!(a(15, 15) > 200);
    }
}
