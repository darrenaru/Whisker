//! The island's window: a topmost popup that never takes focus on a click.
//! Its picture is a swap chain composed by DirectComposition with per-pixel
//! alpha. The window stays the size of the largest island; its region follows
//! the island as drawn, so clicks beside it reach the windows underneath.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice1, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateEllipticRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, RGN_DIFF, RGN_OR,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::DragAcceptFiles;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, LoadCursorW, MsgWaitForMultipleObjectsEx, PostMessageW, RegisterClassExW,
    SetForegroundWindow, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST,
    IDC_ARROW, MWMO_INPUTAVAILABLE, QS_ALLINPUT, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE,
    WM_USER, WNDCLASSEXW, WNDPROC, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::platform::gpu;
use crate::ui::canvas::Canvas;

pub const WM_TRAY: u32 = WM_USER + 42;
pub const WM_WAKE: u32 = WM_USER + 44;

static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);

/// Wakes the UI thread from any thread (a hook event arrived).
pub fn wake() {
    let raw = WAKE_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// The primary monitor: its rectangle and DPI scale.
pub fn primary_monitor() -> (RECT, f32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let rect = if GetMonitorInfoW(mon, &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (rect, (dx as f32 / 96.0).clamp(1.0, 3.0))
    }
}

/// Where a window of this logical size goes, at the top centre of the primary
/// monitor: (x, y, width, height) in pixels, and the monitor's scale.
fn placement((w, h): (f32, f32)) -> (i32, i32, i32, i32, f32) {
    let (mon, scale) = primary_monitor();
    let (pw, ph) = ((w * scale).round() as i32, (h * scale).round() as i32);
    (mon.left + (mon.right - mon.left - pw) / 2, mon.top, pw, ph, scale)
}

/// Sleeps until a window message arrives or `timeout_us` passes.
pub struct FramePacer {
    timer: HANDLE,
}

impl FramePacer {
    pub fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
                .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0))
                .unwrap_or_default()
        };
        Self { timer }
    }

    pub fn wait(&self, timeout_us: i64) {
        if timeout_us <= 0 {
            return;
        }
        unsafe {
            if !self.timer.is_invalid() {
                let due: i64 = -(timeout_us.max(200) * 10);
                if SetWaitableTimer(self.timer, &due, 0, None, None, false).is_ok() {
                    let safety_ms = ((timeout_us / 1000) + 50).clamp(10, 60_000) as u32;
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[self.timer]), safety_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    return;
                }
            }
            let ms = ((timeout_us + 999) / 1000).max(1) as u32;
            let _ = MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
}

impl Drop for FramePacer {
    fn drop(&mut self) {
        if !self.timer.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.timer);
            }
        }
    }
}

/// The island's silhouette in window pixels: what is seen and takes clicks.
#[derive(Clone, Copy, PartialEq, Default)]
struct Shape {
    left: i32,
    right: i32,
    bottom: i32,
    /// Corner diameter.
    corner: i32,
    /// How far the ears at the top edge reach out, and down.
    ear: i32,
    ear_bottom: i32,
}

/// The swap chain and the visual that puts it on the window.
struct Composition {
    swap: IDXGISwapChain1,
    device: IDCompositionDevice,
    visual: IDCompositionVisual,
    _target: IDCompositionTarget,
}

impl Composition {
    fn create(hwnd: HWND, w: i32, h: i32) -> windows::core::Result<Self> {
        let gpu = gpu::shared()?;
        unsafe {
            let factory: IDXGIFactory2 = gpu.dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w as u32,
                Height: h as u32,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            // A synchronized `present` waits for the screen: at most one picture ahead.
            gpu.dxgi.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;
            let swap = factory.CreateSwapChainForComposition(&gpu.dxgi, &desc, None)?;
            let device: IDCompositionDevice = DCompositionCreateDevice(&gpu.dxgi)?;
            let target = device.CreateTargetForHwnd(hwnd, true)?;
            let visual = device.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            device.Commit()?;
            Ok(Self { swap, device, visual, _target: target })
        }
    }
}

pub struct Overlay {
    pub hwnd: HWND,
    logical: (f32, f32),
    /// None only while a lost graphics device is being replaced.
    comp: Option<Composition>,
    shape: Shape,
    lift_px: f32,
    pub phys_w: i32,
    pub phys_h: i32,
    pub pos_x: i32,
    pub pos_y: i32,
    pub scale: f32,
}

impl Overlay {
    /// A `logical_w`×`logical_h` window at the top centre of the primary monitor.
    pub fn create(wnd_proc: WNDPROC, logical_w: f32, logical_h: f32) -> Result<Self, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class = w!("WhiskerIsland");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: wnd_proc,
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let (pos_x, pos_y, phys_w, phys_h, scale) = placement((logical_w, logical_h));
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE,
                class,
                w!("Whisker"),
                WS_POPUP,
                pos_x,
                pos_y,
                phys_w,
                phys_h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW: {e}"))?;
            DragAcceptFiles(hwnd, true);
            let comp = Composition::create(hwnd, phys_w, phys_h).map_err(|e| {
                let _ = DestroyWindow(hwnd);
                format!("Direct2D/DirectComposition: {e}")
            })?;
            // Nothing is drawn yet: nothing takes clicks either.
            SetWindowRgn(hwnd, Some(CreateRectRgn(0, 0, 0, 0)), false);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            WAKE_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            Ok(Self { hwnd, logical: (logical_w, logical_h), comp: Some(comp), shape: Shape::default(), lift_px: 0.0, phys_w, phys_h, pos_x, pos_y, scale })
        }
    }

    /// A canvas drawing into this window.
    pub fn canvas(&self) -> windows::core::Result<Canvas> {
        let comp = self.comp.as_ref().ok_or_else(windows::core::Error::empty)?;
        let surface: IDXGISurface = unsafe { comp.swap.GetBuffer(0)? };
        Canvas::on_surface(self.logical.0 as u32, self.logical.1 as u32, self.scale, &surface)
    }

    /// Shows the frame drawn on `canvas`, moved up by `lift` logical pixels
    /// (smart auto-hide slides the island away). `sync` waits for the screen's
    /// next refresh, so a row of them is as even as the screen. An error means the graphics
    /// device is lost: call `rebuild`.
    pub fn present(&mut self, canvas: &Canvas, lift: f32, sync: bool) -> windows::core::Result<()> {
        canvas.finish()?;
        let comp = self.comp.as_ref().ok_or_else(windows::core::Error::empty)?;
        let lift_px = (lift * self.scale).round().max(0.0);
        unsafe {
            comp.swap.Present(sync as u32, DXGI_PRESENT(0)).ok()?;
            if lift_px != self.lift_px {
                comp.visual.SetOffsetY2(-lift_px)?;
                comp.device.Commit()?;
                self.lift_px = lift_px;
            }
        }
        Ok(())
    }

    /// Everything on the GPU anew after its device was lost, with a new canvas.
    pub fn rebuild(&mut self) -> windows::core::Result<Canvas> {
        // The window takes a new target only once the old one is gone.
        self.comp = None;
        gpu::forget();
        self.comp = Some(Composition::create(self.hwnd, self.phys_w, self.phys_h)?);
        self.lift_px = 0.0;
        self.canvas()
    }

    /// Back to the top centre after the resolution, the scaling or the primary
    /// monitor changed. True when something did: call `rebuild` then.
    pub fn refit(&mut self) -> bool {
        let place = placement(self.logical);
        if place == (self.pos_x, self.pos_y, self.phys_w, self.phys_h, self.scale) {
            return false;
        }
        (self.pos_x, self.pos_y, self.phys_w, self.phys_h, self.scale) = place;
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), self.pos_x, self.pos_y, self.phys_w, self.phys_h, SWP_NOACTIVATE);
        }
        true
    }

    /// Fits the window's region to the island: its rectangle `(x, y, w, h)`
    /// (logical pixels, before `lift`), corner radius and ear size, plus
    /// `glow` pixels around it for the rim.
    pub fn set_shape(&mut self, (x, y, w, h): (f32, f32, f32, f32), radius: f32, ear: f32, glow: f32, lift: f32) {
        let s = self.scale;
        // One pixel more all around keeps the anti-aliased edge.
        let out = |v: f32| (v * s).ceil() as i32 + 1;
        let shape = if h < 0.5 {
            Shape::default()
        } else {
            Shape {
                left: ((x - glow) * s).floor() as i32 - 1,
                right: out(x + w + glow),
                bottom: out(y + h + glow - lift),
                corner: ((radius + glow) * s * 2.0) as i32,
                ear: ((ear - glow).max(0.0) * s).ceil() as i32,
                ear_bottom: out(y + ear - lift),
            }
        };
        if shape == self.shape {
            return;
        }
        self.shape = shape;
        unsafe {
            // Starts above the window so only the bottom corners are round;
            // the right and bottom edges of a region are exclusive.
            let region = CreateRoundRectRgn(shape.left, -shape.corner - 2, shape.right + 1, shape.bottom.max(-shape.corner) + 1, shape.corner, shape.corner);
            if shape.ear > 0 && shape.ear_bottom > 0 {
                let (l, r, e, b) = (shape.left, shape.right, shape.ear, shape.ear_bottom);
                let ears = CreateRectRgn(l - e, 0, r + e, b);
                // Concave, as drawn: clicks in the hollow go to the window below.
                for (from, to) in [(l - e * 2, l), (r + 1, r + e * 2 + 1)] {
                    let hollow = CreateEllipticRgn(from, b - e, to, b + e);
                    CombineRgn(Some(ears), Some(ears), Some(hollow), RGN_DIFF);
                    let _ = DeleteObject(hollow.into());
                }
                CombineRgn(Some(region), Some(region), Some(ears), RGN_OR);
                let _ = DeleteObject(ears.into());
            }
            // The window owns the region from here on.
            SetWindowRgn(self.hwnd, Some(region), false);
        }
    }

    /// Back on top of everything (another topmost window may have come up).
    pub fn ensure_topmost(&self) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// The island takes the keyboard (a card opened by a shortcut).
    pub fn take_keyboard(&self) {
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Screen pixels → window logical coordinates.
    pub fn to_logical(&self, x: i32, y: i32) -> (f32, f32) {
        ((x - self.pos_x) as f32 / self.scale, (y - self.pos_y) as f32 / self.scale)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        WAKE_HWND.store(0, Ordering::Relaxed);
        self.comp = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::Graphics::Gdi::{GetWindowRgn, PtInRegion};
    use windows::Win32::UI::WindowsAndMessaging::DefWindowProcW;

    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    /// Does a click at this logical point land on the window?
    fn takes(o: &Overlay, x: f32, y: f32) -> bool {
        unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            GetWindowRgn(o.hwnd, region);
            let inside = PtInRegion(region, (x * o.scale) as i32, (y * o.scale) as i32).as_bool();
            let _ = DeleteObject(region.into());
            inside
        }
    }

    #[test]
    fn clicks_beside_the_island_pass_and_a_lost_device_comes_back() {
        let mut o = Overlay::create(Some(proc), 400.0, 200.0).unwrap();
        assert!(!takes(&o, 200.0, 10.0), "nothing drawn yet");
        let island = (100.0, 0.0, 200.0, 100.0);
        o.set_shape(island, 20.0, 6.0, 0.0, 0.0);
        assert!(takes(&o, 200.0, 50.0) && takes(&o, 101.0, 50.0) && takes(&o, 299.0, 50.0));
        assert!(!takes(&o, 90.0, 50.0) && !takes(&o, 310.0, 50.0) && !takes(&o, 200.0, 105.0));
        assert!(!takes(&o, 101.0, 98.5), "outside the round corner");
        assert!(takes(&o, 96.0, 1.0), "the ear");
        o.set_shape(island, 36.0, 20.0, 0.0, 0.0);
        assert!(takes(&o, 84.0, 0.0) && takes(&o, 97.0, 8.0) && takes(&o, 303.0, 8.0), "wide ears");
        assert!(!takes(&o, 85.0, 14.0) && !takes(&o, 315.0, 14.0), "the hollow under them");
        o.set_shape(island, 20.0, 6.0, 0.0, 60.0);
        assert!(takes(&o, 200.0, 30.0) && !takes(&o, 200.0, 50.0), "slid up");
        o.set_shape(island, 20.0, 6.0, 0.0, 116.0);
        assert!(!takes(&o, 200.0, 0.0), "gone");

        let mut c = o.canvas().unwrap();
        c.clear();
        o.present(&c, 0.0, false).unwrap();
        let mut c = o.rebuild().unwrap();
        c.clear();
        o.present(&c, 5.0, true).unwrap();

        // The display settings changed: everything follows the monitor again.
        assert!(!o.refit(), "nothing changed");
        let was = (o.pos_x, o.phys_w, o.scale);
        (o.pos_x, o.phys_w, o.scale) = (was.0 + 40, was.1 / 2, was.2 * 2.0);
        assert!(o.refit());
        assert_eq!((o.pos_x, o.phys_w, o.scale), was);
        let mut c = o.rebuild().unwrap();
        c.clear();
        o.present(&c, 0.0, false).unwrap();
    }
}
