//! Draws one glass container frame: soft shadow, blurred backdrop, tint, border, highlight, text.
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_EXTEND_MODE_CLAMP, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Debug, Clone, Copy)]
pub struct GlassStyle {
    pub tint: [f32; 4],
    pub border: [f32; 4],
    pub highlight: [f32; 4],
    pub text: [f32; 4],
    pub radius_dip: f32,
    pub shadow_alpha: f32,
}

impl From<gg_core::Theme> for GlassStyle {
    /// The theme's colours; whether the wallpaper blur is drawn is the caller's choice.
    fn from(t: gg_core::Theme) -> Self {
        Self {
            tint: t.tint,
            border: t.border,
            highlight: t.highlight,
            text: t.text,
            radius_dip: t.radius_dip,
            shadow_alpha: t.shadow_alpha,
        }
    }
}

/// Backdrop source: a blurred, downscaled monitor bitmap and how it maps onto this window.
pub struct BlurSlice<'a> {
    pub bitmap: &'a ID2D1Bitmap1,
    /// Bitmap pixel → screen pixel scale (downscale factor).
    pub scale: f32,
    /// Monitor origin minus window origin, in pixels.
    pub offset: (f32, f32),
}

pub struct Frame<'a> {
    pub size: (u32, u32),
    pub margin_px: f32,
    pub dpi_scale: f32,
    pub title_h_px: f32,
    pub title: &'a str,
    pub body: &'a str,
}

fn color(c: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c[0],
        g: c[1],
        b: c[2],
        a: c[3],
    }
}

fn rrect(l: f32, t: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: l,
            top: t,
            right: r,
            bottom: b,
        },
        radiusX: rad,
        radiusY: rad,
    }
}

fn text(
    dc: &ID2D1DeviceContext,
    s: &str,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    c: [f32; 4],
) -> Result<()> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: dc is inside BeginDraw; buffers valid for the call.
    unsafe {
        let brush = dc.CreateSolidColorBrush(&color(c), None)?;
        dc.DrawText(
            &wide,
            fmt,
            &rect,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    Ok(())
}

/// Render a complete frame. Caller presents afterwards.
pub fn draw(
    dc: &ID2D1DeviceContext,
    f: &Frame,
    style: &GlassStyle,
    blur: Option<BlurSlice>,
    title_fmt: &IDWriteTextFormat,
    body_fmt: &IDWriteTextFormat,
    content: &dyn Fn(&ID2D1DeviceContext) -> Result<()>,
) -> Result<()> {
    let (w, h) = (f.size.0 as f32, f.size.1 as f32);
    let m = f.margin_px;
    let rad = style.radius_dip * f.dpi_scale;
    let (l, t, r, b) = (m, m, w - m, h - m);
    // SAFETY: standard D2D draw sequence on a bound target.
    unsafe {
        dc.BeginDraw();
        // Always pair EndDraw with BeginDraw, even when a draw step fails.
        let drawn = (|| -> Result<_> {
            dc.Clear(Some(&color([0.0; 4])));
            // Soft shadow: stacked expanding rounded rects, offset downwards.
            let sh = dc.CreateSolidColorBrush(&color([0.0, 0.0, 0.0, style.shadow_alpha]), None)?;
            let steps = 5;
            for i in 1..=steps {
                let g = m * i as f32 / steps as f32;
                dc.FillRoundedRectangle(
                    &rrect(l - g * 0.6, t - g * 0.3, r + g * 0.6, b + g, rad + g),
                    &sh,
                );
            }
            let shape = rrect(l, t, r, b, rad);
            if let Some(bs) = blur {
                let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                };
                let brush = dc.CreateBitmapBrush(bs.bitmap, Some(&props), None)?;
                brush.SetTransform(&Matrix3x2 {
                    m11: bs.scale,
                    m12: 0.0,
                    m21: 0.0,
                    m22: bs.scale,
                    m31: bs.offset.0,
                    m32: bs.offset.1,
                });
                dc.FillRoundedRectangle(&shape, &brush);
            }
            let tint = dc.CreateSolidColorBrush(&color(style.tint), None)?;
            dc.FillRoundedRectangle(&shape, &tint);
            // Title separator + top highlight + border.
            let hl = dc.CreateSolidColorBrush(&color(style.highlight), None)?;
            let px = f.dpi_scale.max(1.0);
            if f.title_h_px > 0.0 {
                let y = t + f.title_h_px;
                dc.DrawLine(
                    Vector2 {
                        x: l + rad * 0.5,
                        y,
                    },
                    Vector2 {
                        x: r - rad * 0.5,
                        y,
                    },
                    &hl,
                    px * 0.75,
                    None,
                );
            }
            dc.DrawRoundedRectangle(
                &rrect(l + px, t + px, r - px, b - px, rad - px),
                &hl,
                px,
                None,
            );
            let bd = dc.CreateSolidColorBrush(&color(style.border), None)?;
            dc.DrawRoundedRectangle(
                &rrect(l + px * 0.5, t + px * 0.5, r - px * 0.5, b - px * 0.5, rad),
                &bd,
                px,
                None,
            );
            let pad = 12.0 * f.dpi_scale;
            if f.title_h_px > 0.0 {
                text(
                    dc,
                    f.title,
                    title_fmt,
                    D2D_RECT_F {
                        left: l + pad,
                        top: t,
                        right: r - pad,
                        bottom: t + f.title_h_px,
                    },
                    style.text,
                )?;
            }
            let dim = [
                style.text[0],
                style.text[1],
                style.text[2],
                style.text[3] * 0.6,
            ];
            if !f.body.is_empty() {
                text(
                    dc,
                    f.body,
                    body_fmt,
                    D2D_RECT_F {
                        left: l + pad,
                        top: t + f.title_h_px,
                        right: r - pad,
                        bottom: b,
                    },
                    dim,
                )?;
            }
            content(dc)?;
            Ok(())
        })();
        let ended = dc.EndDraw(None, None);
        drawn.and(ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gg_core::ThemeId;

    #[test]
    fn style_from_obsidian_matches_old_default() {
        let s = GlassStyle::from(ThemeId::ObsidianGlass.theme());
        assert_eq!(s.tint, [0.08, 0.08, 0.10, 0.42]);
        assert_eq!(s.border, [1.0, 1.0, 1.0, 0.16]);
        assert_eq!(s.highlight, [1.0, 1.0, 1.0, 0.10]);
        assert_eq!(s.text, [1.0, 1.0, 1.0, 0.92]);
        assert_eq!(s.radius_dip, 12.0);
        assert_eq!(s.shadow_alpha, 0.05);
    }
}
