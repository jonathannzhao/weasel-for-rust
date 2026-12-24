// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Texts with colour glyphs, emoji above all. Their pictures come in several formats that
//! only Direct2D can draw all of, so it does; the result is read back once and kept.
//!
//! The device is a software one, made when the first emoji turns up: most programs and most
//! users never need it, and it takes longer to create than everything else together.

use crate::geom::Size;
use crate::glyphs::Ink;
use weasel_ipc::types::AntiAliasMode;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_MAP_OPTIONS_READ, D2D1_TEXT_ANTIALIAS_MODE,
    D2D1_TEXT_ANTIALIAS_MODE_ALIASED, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::{Error, GUID, HRESULT, IUnknown, Interface, Result, w};
use windows_numerics::Vector2;

/// Room around the text for ink that leaves its box.
pub const MARGIN: i32 = 8;

#[derive(Default)]
pub struct ColorText {
    dc: Option<ID2D1DeviceContext>,
}

/// WARP first, so that no graphics driver is dragged into the host program.
fn create_d3d() -> Result<ID3D11Device> {
    type Create = unsafe extern "system" fn(
        *mut std::ffi::c_void,
        D3D_DRIVER_TYPE,
        HMODULE,
        D3D11_CREATE_DEVICE_FLAG,
        *const D3D_FEATURE_LEVEL,
        u32,
        u32,
        *mut Option<ID3D11Device>,
        *mut D3D_FEATURE_LEVEL,
        *mut Option<IUnknown>,
    ) -> HRESULT;
    let create = crate::sys::system_proc(w!("d3d11.dll"), c"D3D11CreateDevice")
        .ok_or_else(Error::from_thread)?;
    // SAFETY: documented signature.
    let create: Create = unsafe { std::mem::transmute(create) };
    let mut last = Error::empty();
    for driver in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
        let mut device = None;
        let hr = unsafe {
            create(
                std::ptr::null_mut(),
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                std::ptr::null(),
                0,
                D3D11_SDK_VERSION,
                &mut device,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        match (hr.ok(), device) {
            (Ok(()), Some(device)) => return Ok(device),
            (Err(e), _) => last = e,
            _ => {}
        }
    }
    Err(last)
}

fn create_context() -> Result<ID2D1DeviceContext> {
    type Create = unsafe extern "system" fn(
        D2D1_FACTORY_TYPE,
        *const GUID,
        *const D2D1_FACTORY_OPTIONS,
        *mut Option<ID2D1Factory1>,
    ) -> HRESULT;
    let dxgi: IDXGIDevice = create_d3d()?.cast()?;
    let create = crate::sys::system_proc(w!("d2d1.dll"), c"D2D1CreateFactory")
        .ok_or_else(Error::from_thread)?;
    let mut factory = None;
    // SAFETY: documented signature; the factory stays on this thread.
    unsafe {
        let create: Create = std::mem::transmute(create);
        let options = D2D1_FACTORY_OPTIONS::default();
        create(D2D1_FACTORY_TYPE_SINGLE_THREADED, &ID2D1Factory1::IID, &options, &mut factory)
            .ok()?;
        let factory = factory.ok_or_else(Error::empty)?;
        factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
    }
}

impl ColorText {
    /// The text box (`size`, plus a margin) in the given text colour.
    pub fn draw(
        &mut self,
        layout: &IDWriteTextLayout,
        origin: (f32, f32),
        size: Size,
        mode: AntiAliasMode,
        color: i32,
    ) -> Option<Ink> {
        let mode = match mode {
            AntiAliasMode::Aliased => D2D1_TEXT_ANTIALIAS_MODE_ALIASED,
            // Subpixel masks need an opaque ground, which a picture to be blended has not.
            _ => D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
        };
        let (width, data) = self.picture(layout, origin, size, mode, color, 0)?;
        Some(Ink::Picture { color, left: -MARGIN, top: -MARGIN, width, data })
    }

    /// The same on a ground of one colour; also gives the width with both margins.
    pub fn picture(
        &mut self,
        layout: &IDWriteTextLayout,
        (x, y): (f32, f32),
        size: Size,
        mode: D2D1_TEXT_ANTIALIAS_MODE,
        color: i32,
        ground: i32,
    ) -> Option<(i32, Vec<u32>)> {
        let (width, height) = (size.cx + 2 * MARGIN, size.cy + 2 * MARGIN);
        if !(Size { cx: width, cy: height }).is_sane() {
            return None;
        }
        let origin = Vector2 { x: x + MARGIN as f32, y: y + MARGIN as f32 };
        // A lost device is replaced once.
        for _ in 0..2 {
            let dc = match &self.dc {
                Some(dc) => dc,
                None => self.dc.insert(create_context().ok()?),
            };
            if let Ok(data) = render(dc, layout, origin, (width, height), mode, color, ground) {
                return Some((width, data));
            }
            self.dc = None;
        }
        None
    }
}

fn render(
    dc: &ID2D1DeviceContext,
    layout: &IDWriteTextLayout,
    origin: Vector2,
    (width, height): (i32, i32),
    mode: D2D1_TEXT_ANTIALIAS_MODE,
    color: i32,
    ground: i32,
) -> Result<Vec<u32>> {
    let bitmap = |options: D2D1_BITMAP_OPTIONS| -> Result<ID2D1Bitmap1> {
        let size = D2D_SIZE_U { width: width as u32, height: height as u32 };
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: options,
            ..Default::default()
        };
        unsafe { dc.CreateBitmap(size, None, 0, &props) }
    };
    let straight = |c: i32| {
        let ch = |shift: u32| (c as u32 >> shift & 0xff) as f32 / 255.0;
        D2D1_COLOR_F { r: ch(0), g: ch(8), b: ch(16), a: ch(24) }
    };
    unsafe {
        let target = bitmap(D2D1_BITMAP_OPTIONS_TARGET)?;
        let brush = dc.CreateSolidColorBrush(&straight(color), None)?;
        dc.SetTarget(&target);
        dc.BeginDraw();
        dc.SetTextAntialiasMode(mode);
        dc.Clear(Some(&straight(ground)));
        dc.DrawTextLayout(origin, layout, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        let ended = dc.EndDraw(None, None);
        dc.SetTarget(None);
        ended?;
        let copy = bitmap(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?;
        copy.CopyFromBitmap(None, &target, None)?;
        let map = copy.Map(D2D1_MAP_OPTIONS_READ)?;
        let mut data = Vec::with_capacity(width as usize * height as usize);
        for row in 0..height as usize {
            // SAFETY: the mapping has `height` rows of `pitch` bytes, at least `width` pixels.
            let line = map.bits.add(row * map.pitch as usize).cast::<u32>();
            data.extend_from_slice(std::slice::from_raw_parts(line, width as usize));
        }
        copy.Unmap()?;
        Ok(data)
    }
}
