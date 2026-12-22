//! The graphics device: Direct3D 11 with Direct2D on top, one per thread.
//! WARP (Windows' software device) stands in where there is no usable GPU.

use std::cell::RefCell;
use std::rc::Rc;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1Factory1, D2D1_FACTORY_TYPE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;

pub struct Gpu {
    pub factory: ID2D1Factory1,
    pub device: ID2D1Device,
    pub dxgi: IDXGIDevice,
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Gpu>>> = const { RefCell::new(None) };
}

/// This thread's device, made on first use.
pub fn shared() -> Result<Rc<Gpu>> {
    SHARED.with(|s| {
        if let Some(gpu) = &*s.borrow() {
            return Ok(gpu.clone());
        }
        let gpu = Rc::new(Gpu::create()?);
        *s.borrow_mut() = Some(gpu.clone());
        Ok(gpu)
    })
}

/// Forgets a lost device (driver update, GPU reset): the next `shared` makes a new one.
/// Also called before the process ends: Direct3D raises an exception (0x87A) when
/// it is only released by the thread-local's destructor, during the shutdown.
pub fn forget() {
    SHARED.with(|s| *s.borrow_mut() = None);
}

impl Gpu {
    fn create() -> Result<Self> {
        unsafe {
            let d3d = |driver| {
                let mut device = None;
                D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )?;
                Ok::<_, windows::core::Error>(device.expect("D3D11CreateDevice succeeded"))
            };
            let dxgi: IDXGIDevice = d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| d3d(D3D_DRIVER_TYPE_WARP))?.cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let device = factory.CreateDevice(&dxgi)?;
            Ok(Self { factory, device, dxgi })
        }
    }
}
