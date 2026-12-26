//! Shared GPU objects: one D3D11 device, one D2D device, one DirectComposition device, DirectWrite.
pub mod glass;
pub mod items;
pub mod target;

use windows::core::{w, Interface, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, D2D1_DEBUG_LEVEL_NONE,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS,
};

pub struct Gpu {
    pub d3d: ID3D11Device,
    pub dxgi_factory: IDXGIFactory2,
    pub d2d: ID2D1Device,
    pub dcomp: IDCompositionDevice,
    pub dwrite: IDWriteFactory,
}

/// Which Direct3D device renders the glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    /// WARP software rasterizer (default): ~13 MB private vs ~60 MB for a GPU driver; GlassGrid
    /// only redraws on change, so the extra CPU is spent only while dragging/resizing.
    Software,
    /// Hardware GPU (falls back to software if unavailable).
    Gpu,
}

fn create_d3d(renderer: Renderer) -> Result<ID3D11Device> {
    let mut last = None;
    let drivers: &[_] = match renderer {
        Renderer::Software => &[D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE],
        Renderer::Gpu => &[D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP],
    };
    for &driver in drivers {
        let mut dev = None;
        // SAFETY: out-pointer is valid; default adapter.
        let r = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            )
        };
        match (r, dev) {
            (Ok(()), Some(d)) => return Ok(d),
            (Err(e), _) => last = Some(e),
            _ => {}
        }
    }
    Err(last.unwrap_or_else(windows::core::Error::empty))
}

impl Gpu {
    pub fn new(renderer: Renderer) -> Result<Self> {
        let d3d = create_d3d(renderer)?;
        let dxgi: IDXGIDevice = d3d.cast()?;
        // SAFETY: plain factory creation calls with valid arguments.
        unsafe {
            let opts = D2D1_FACTORY_OPTIONS {
                debugLevel: D2D1_DEBUG_LEVEL_NONE,
            };
            let f: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))?;
            let d2d = f.CreateDevice(&dxgi)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self {
                d3d,
                dxgi_factory,
                d2d,
                dcomp,
                dwrite,
            })
        }
    }

    pub fn new_dc(&self) -> Result<ID2D1DeviceContext> {
        // SAFETY: device is valid for the lifetime of self.
        unsafe {
            self.d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
        }
    }

    /// Text format in physical pixels (`size_px` already DPI-scaled).
    pub fn text_format(&self, size_px: f32, bold: bool) -> Result<IDWriteTextFormat> {
        let weight = if bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        // SAFETY: static strings; factory valid.
        unsafe {
            let f = self.dwrite.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_px,
                w!("en-us"),
            )?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(f)
        }
    }

    /// Centered, wrapping text with an ellipsis where it doesn't fit (item labels, hints).
    pub fn wrapped_format(&self, size_px: f32, vcenter: bool) -> Result<IDWriteTextFormat> {
        let f = self.text_format(size_px, false)?;
        // SAFETY: format and factory valid; the trimming sign is retained by the format.
        unsafe {
            f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            f.SetParagraphAlignment(if vcenter {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            })?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trim = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            f.SetTrimming(&trim, &sign)?;
        }
        Ok(f)
    }
}
