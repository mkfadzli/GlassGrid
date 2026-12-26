//! Wallpaper blur: per monitor, the wallpaper as Windows draws it, downscaled and Gaussian-blurred once.
//! Containers sample the slice under them, so the glass costs nothing while idle.
use std::mem::ManuallyDrop;

use gg_core::{wallpaper_dest, Rect, WallpaperFit};
use windows::core::{Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD, D2D1_COLOR_F,
    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{
    DesktopWallpaper, IDesktopWallpaper, DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DWPOS_SPAN,
    DWPOS_STRETCH, DWPOS_TILE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::render::glass::BlurSlice;
use crate::render::Gpu;
use crate::util::{rect_from, take_pwstr};

/// Blurred bitmaps are stored at 1/DOWNSCALE resolution: invisible after blurring, 16× less memory.
const DOWNSCALE: u32 = 4;
/// Blur strength in screen pixels (divided by DOWNSCALE when applied).
const BLUR_STD_DEV_PX: f32 = 48.0;

struct MonitorBlur {
    rect: Rect,
    bitmap: ID2D1Bitmap1,
}

#[derive(Default)]
pub struct BlurCache {
    monitors: Vec<MonitorBlur>,
}

fn props(target: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: if target {
            D2D1_BITMAP_OPTIONS_TARGET
        } else {
            D2D1_BITMAP_OPTIONS_NONE
        },
        colorContext: ManuallyDrop::new(None),
    }
}

fn fit_mode(p: windows::Win32::UI::Shell::DESKTOP_WALLPAPER_POSITION) -> WallpaperFit {
    match p {
        DWPOS_CENTER => WallpaperFit::Center,
        DWPOS_TILE => WallpaperFit::Tile,
        DWPOS_STRETCH => WallpaperFit::Stretch,
        DWPOS_FIT => WallpaperFit::Fit,
        DWPOS_SPAN => WallpaperFit::Span,
        DWPOS_FILL => WallpaperFit::Fill,
        _ => WallpaperFit::Fill,
    }
}

fn virtual_screen() -> Rect {
    // SAFETY: trivial metric queries.
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

fn down(v: i32) -> i32 {
    v.div_euclid(DOWNSCALE as i32)
}

/// Decode `path` scaled to `w`×`h` (already downscaled) as a premultiplied D2D bitmap.
fn load_scaled(
    dc: &ID2D1DeviceContext,
    wic: &IWICImagingFactory,
    path: &str,
    w: u32,
    h: u32,
) -> Result<ID2D1Bitmap1> {
    // SAFETY: COM calls on valid objects; path is a NUL-terminated HSTRING.
    unsafe {
        let p = HSTRING::from(path);
        let dec =
            wic.CreateDecoderFromFilename(&p, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w.max(1), h.max(1), WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        dc.CreateBitmapFromWicBitmap(&conv, Some(&props(false)))
    }
}

fn image_size(wic: &IWICImagingFactory, path: &str) -> Result<(u32, u32)> {
    // SAFETY: as above.
    unsafe {
        let dec = wic.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let (mut w, mut h) = (0, 0);
        dec.GetFrame(0)?.GetSize(&mut w, &mut h)?;
        Ok((w, h))
    }
}

impl BlurCache {
    /// Rebuild every monitor's blurred wallpaper. Returns how many monitors have a wallpaper image.
    pub fn rebuild(&mut self, gpu: &Gpu) -> Result<usize> {
        self.monitors.clear();
        let dc = gpu.new_dc()?;
        // SAFETY: COM objects created and used on this STA thread.
        let (dw, wic): (IDesktopWallpaper, IWICImagingFactory) = unsafe {
            (
                CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?,
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
            )
        };
        // SAFETY: plain getters.
        let (count, fit, bg) = unsafe {
            (
                dw.GetMonitorDevicePathCount()?,
                fit_mode(dw.GetPosition()?),
                dw.GetBackgroundColor()?,
            )
        };
        let bgc = D2D1_COLOR_F {
            r: (bg.0 & 0xFF) as f32 / 255.0,
            g: ((bg.0 >> 8) & 0xFF) as f32 / 255.0,
            b: ((bg.0 >> 16) & 0xFF) as f32 / 255.0,
            a: 1.0,
        };
        let vs = virtual_screen();
        let mut with_image = 0;
        for i in 0..count {
            // SAFETY: index < count.
            let path = take_pwstr(unsafe { dw.GetMonitorDevicePathAt(i)? });
            let hp = HSTRING::from(path.as_str());
            let Ok(mrect) = (unsafe { dw.GetMonitorRECT(PCWSTR(hp.as_ptr())) }) else {
                continue;
            };
            let mon = rect_from(mrect);
            if mon.w <= 0 || mon.h <= 0 {
                continue; // detached monitor
            }
            let wp = if std::env::var_os("GG_SIMULATE_NO_WALLPAPER").is_some() {
                String::new() // diagnostics: behave as a solid-colour background
            } else {
                unsafe { dw.GetWallpaper(PCWSTR(hp.as_ptr())) }
                    .map(take_pwstr)
                    .unwrap_or_default()
            };
            match self.build_monitor(&dc, &wic, mon, vs, &wp, fit, bgc) {
                Ok(has_img) => with_image += usize::from(has_img),
                Err(e) => log::warn!("wallpaper blur for monitor {i} failed: {e}"),
            }
        }
        log::info!(
            "wallpaper blur rebuilt: monitors={} with_image={with_image} fit={fit:?}",
            self.monitors.len()
        );
        Ok(with_image)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_monitor(
        &mut self,
        dc: &ID2D1DeviceContext,
        wic: &IWICImagingFactory,
        mon: Rect,
        vs: Rect,
        wp: &str,
        fit: WallpaperFit,
        bg: D2D1_COLOR_F,
    ) -> Result<bool> {
        let (bw, bh) = (
            (mon.w as u32).div_ceil(DOWNSCALE),
            (mon.h as u32).div_ceil(DOWNSCALE),
        );
        let size = D2D_SIZE_U {
            width: bw,
            height: bh,
        };
        // SAFETY: D2D calls with valid objects; draw sequences are balanced.
        unsafe {
            let src = dc.CreateBitmap(size, None, 0, &props(true))?;
            let dst = dc.CreateBitmap(size, None, 0, &props(true))?;
            dc.SetTarget(&src);
            dc.BeginDraw();
            // Always pair EndDraw with BeginDraw, even when decoding fails.
            let drawn = (|| -> Result<bool> {
                dc.Clear(Some(&bg));
                let mut has_img = false;
                if !wp.is_empty() && std::path::Path::new(wp).exists() {
                    if let Ok((iw, ih)) = image_size(wic, wp) {
                        let space = if fit == WallpaperFit::Span { vs } else { mon };
                        let d = wallpaper_dest(iw, ih, space, fit);
                        // Into this monitor's local, downscaled coordinates.
                        let (dx, dy) = (down(d.x - mon.x), down(d.y - mon.y));
                        let (dw_, dh_) = (
                            (d.w as u32).div_ceil(DOWNSCALE),
                            (d.h as u32).div_ceil(DOWNSCALE),
                        );
                        let img = load_scaled(dc, wic, wp, dw_, dh_)?;
                        let tiles: Vec<(i32, i32)> = if fit == WallpaperFit::Tile {
                            (0..bh as i32)
                                .step_by(dh_.max(1) as usize)
                                .flat_map(|y| {
                                    (0..bw as i32)
                                        .step_by(dw_.max(1) as usize)
                                        .map(move |x| (x, y))
                                })
                                .collect()
                        } else {
                            vec![(dx, dy)]
                        };
                        for (x, y) in tiles {
                            let r = D2D_RECT_F {
                                left: x as f32,
                                top: y as f32,
                                right: (x + dw_ as i32) as f32,
                                bottom: (y + dh_ as i32) as f32,
                            };
                            dc.DrawBitmap(
                                &img,
                                Some(&r),
                                1.0,
                                D2D1_INTERPOLATION_MODE_LINEAR,
                                None,
                                None,
                            );
                        }
                        has_img = true;
                    }
                }
                Ok(has_img)
            })();
            let ended = dc.EndDraw(None, None);
            let has_img = drawn.and_then(|h| ended.map(|_| h))?;
            let fx = dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            fx.SetInput(0, &src, true);
            let sd = (BLUR_STD_DEV_PX / DOWNSCALE as f32).to_le_bytes();
            fx.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sd,
            )?;
            let mode = (D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes();
            fx.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &mode,
            )?;
            dc.SetTarget(&dst);
            dc.BeginDraw();
            let out = fx.GetOutput()?;
            dc.DrawImage(
                &out,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            dc.EndDraw(None, None)?;
            dc.SetTarget(None);
            self.monitors.push(MonitorBlur {
                rect: mon,
                bitmap: dst,
            });
            Ok(has_img)
        }
    }

    /// Backdrop for a window at `win` (screen pixels): the monitor containing its centre.
    pub fn slice_for(&self, win: Rect) -> Option<BlurSlice<'_>> {
        let (cx, cy) = (win.x + win.w / 2, win.y + win.h / 2);
        let m = self
            .monitors
            .iter()
            .find(|m| {
                cx >= m.rect.x && cx < m.rect.right() && cy >= m.rect.y && cy < m.rect.bottom()
            })
            .or_else(|| {
                self.monitors
                    .iter()
                    .find(|m| m.rect.intersect(&win).is_some())
            })?;
        Some(BlurSlice {
            bitmap: &m.bitmap,
            scale: DOWNSCALE as f32,
            offset: ((m.rect.x - win.x) as f32, (m.rect.y - win.y) as f32),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.monitors.is_empty()
    }
}
