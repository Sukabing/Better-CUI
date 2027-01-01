use alloc::{sync::Arc, vec::Vec};
use core::ops::Deref;
use egui::{Color32, ColorImage, TextureFilter, TextureOptions, Vec2, vec2};

use crate::{
    ColorFieldOrder,
    color::{swizzle_rgba_bgra, u8x4_to_vec4, vec4_to_u8x4},
};

/// 窗口在 RGBA 上混合，直接持有 egui 的预乘像素。只有显式请求 BGRA
/// 的调用方需要独立、已交换通道的缓冲，不能原地修改图库仍在共享的图片。
pub(crate) enum Pixels {
    Rgba(Arc<ColorImage>),
    Bgra(Vec<[u8; 4]>),
}

impl Deref for Pixels {
    type Target = [[u8; 4]];

    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            // ColorImage::as_raw 通过 egui 的 bytemuck 特性保证每像素恰好四字节。
            // 分组只借用原切片，不依赖机器字节序或指针对齐。
            Self::Rgba(image) => image.as_raw().as_chunks::<4>().0,
            Self::Bgra(data) => data,
        }
    }
}

pub struct EguiTexture {
    pub(crate) data: Pixels,
    /// 网格和纹理编号相同，内容仍可能因采样帧替换或局部写入而变化。
    pub(crate) revision: u64,
    // Common case: The default egui texture has the top-left corner pixel fully white.
    // https://github.com/emilk/egui/blob/c97c065a575ec6e657bb42872890a00d0fb391c1/crates/epaint/src/lib.rs#L92
    pub uv_zero_val: [u8; 4],
    /// width - 1
    pub width_extent: i32,
    /// height - 1
    pub height_extent: i32,
    pub width: usize,
    #[allow(dead_code)]
    pub height: usize,
    pub fsize: Vec2,
    pub options: TextureOptions,
}

impl EguiTexture {
    /// egui 的整张更新在同一帧内已经合并。直接保留最终像素到下次替换或 free。
    pub(crate) fn from_image(
        order: ColorFieldOrder,
        options: TextureOptions,
        image: &Arc<ColorImage>,
    ) -> Self {
        match order {
            ColorFieldOrder::Rgba => {
                Self::from_pixels(options, image.resolution(), Pixels::Rgba(Arc::clone(image)))
            }
            ColorFieldOrder::Bgra => Self::new(order, options, image.resolution(), image.pixels()),
        }
    }

    /// 借用切片的独立扫描线基准和 BGRA 转换没有可直接接管的 RGBA 共享引用。
    pub fn new(
        field_order: ColorFieldOrder,
        options: TextureOptions,
        size: [usize; 2],
        pixels: &[Color32],
    ) -> EguiTexture {
        let data = match field_order {
            ColorFieldOrder::Rgba => Pixels::Rgba(Arc::new(ColorImage::new(size, pixels.to_vec()))),
            ColorFieldOrder::Bgra => Pixels::Bgra(
                pixels
                    .iter()
                    .map(|p| swizzle_rgba_bgra(p.to_array()))
                    .collect(),
            ),
        };
        Self::from_pixels(options, size, data)
    }

    fn from_pixels(options: TextureOptions, size: [usize; 2], data: Pixels) -> Self {
        let uv_zero_val = data[0];
        EguiTexture {
            data,
            revision: 0,
            width_extent: size[0] as i32 - 1,
            height_extent: size[1] as i32 - 1,
            width: size[0],
            height: size[1],
            fsize: vec2(size[0] as f32, size[1] as f32),
            options,
            uv_zero_val,
        }
    }

    /// 只在更新区域到达时请求独占权限。图库仍持有同一张图时首次更新会分离，
    /// 后续补丁和已独占的字体图集可原地写行。零 UV 快捷值沿用上游的整图初值。
    pub(crate) fn patch(&mut self, [x, y]: [usize; 2], image: &ColorImage) {
        let [w, h] = image.resolution();
        if w == 0 || h == 0 {
            return;
        }
        assert!(x <= self.width && w <= self.width - x && y <= self.height && h <= self.height - y);
        let offset = y * self.width + x;
        match &mut self.data {
            Pixels::Rgba(data) => {
                let dst = Arc::make_mut(data).pixels_mut();
                for (row, source) in image.pixels().chunks_exact(w).enumerate() {
                    let start = offset + row * self.width;
                    dst[start..start + w].copy_from_slice(source);
                }
            }
            Pixels::Bgra(data) => {
                for (row, source) in image.pixels().chunks_exact(w).enumerate() {
                    let start = offset + row * self.width;
                    for (target, pixel) in data[start..start + w].iter_mut().zip(source) {
                        *target = swizzle_rgba_bgra(pixel.to_array());
                    }
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn sample_nearest(&self, uv: Vec2) -> [u8; 4] {
        let ss_x = ((uv.x * self.fsize.x) as i32).max(0).min(self.width_extent);
        let ss_y = ((uv.y * self.fsize.y) as i32)
            .max(0)
            .min(self.height_extent);
        self.data[ss_x as usize + ss_y as usize * self.width]
    }

    pub fn sample_bilinear(&self, uv: Vec2) -> [u8; 4] {
        if uv == Vec2::ZERO {
            return self.uv_zero_val;
        }

        let w = self.fsize.x;
        let h = self.fsize.y;

        #[inline(always)]
        fn mirror(v: f32) -> f32 {
            ((v * 0.5 + 0.5).fract() - 0.5) * 2.0
        }

        let uv = match self.options.wrap_mode {
            egui::TextureWrapMode::ClampToEdge => uv,
            egui::TextureWrapMode::Repeat => vec2(uv.x.fract(), uv.y.fract()),
            egui::TextureWrapMode::MirroredRepeat => vec2(mirror(uv.x), mirror(uv.y)),
        };

        let sx = uv.x * w - 0.5;
        let sy = uv.y * h - 0.5;

        let x0 = sx.floor() as i32;
        let y0 = sy.floor() as i32;
        let x1 = x0 + 1;
        let y1 = y0 + 1;

        let fx = sx - x0 as f32;
        let fy = sy - y0 as f32;

        let x0c = x0.max(0).min(self.width_extent);
        let y0c = y0.max(0).min(self.height_extent);
        let x1c = x1.max(0).min(self.width_extent);
        let y1c = y1.max(0).min(self.height_extent);

        let data = &*self.data;
        let c00 = data[(x0c as usize) + (y0c as usize) * self.width];

        if self.options.magnification == TextureFilter::Nearest || (fx == 0.0 && fy == 0.0) {
            // if these are 0 the px at 0,0 will have full influence. Equivalent to nearest sampling.
            return c00;
        }

        let c10 = data[(x1c as usize) + (y0c as usize) * self.width];
        let c01 = data[(x0c as usize) + (y1c as usize) * self.width];
        let c11 = data[(x1c as usize) + (y1c as usize) * self.width];

        let v00 = u8x4_to_vec4(&c00);
        let v10 = u8x4_to_vec4(&c10);
        let v01 = u8x4_to_vec4(&c01);
        let v11 = u8x4_to_vec4(&c11);

        let w00 = (1.0 - fx) * (1.0 - fy);
        let w10 = fx * (1.0 - fy);
        let w01 = (1.0 - fx) * fy;
        let w11 = fx * fy;

        vec4_to_u8x4(&(v00 * w00 + v01 * w01 + v10 * w10 + v11 * w11))
    }
}
