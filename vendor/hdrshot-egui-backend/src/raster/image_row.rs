//! 画布预览的水平扫描线。仅处理白色顶点、线性过滤、边缘钳制的纹理。
//! 即使图像看似水平，也以重心插值算出的真实 UV 步长为准。
use crate::{
    color::{GenericImpl, SelectedImpl, vec4_to_u8x4},
    egui_texture::EguiTexture,
    math::vec4::{Vec4, vec4},
};
use egui::Vec2;

/// 将归一化拆成可并行的乘加。直接乘 1/255 的单精度近似值会使某些
/// 色阶多一个 ULP；先取能精确表示的 x/256，再加小余项。
#[inline(always)]
const fn unit(x: u8) -> f32 {
    let v = x as f32;
    v * (1.0 / 256.0) + v * (1.0 / 65280.0)
}

// 这里的等价性只针对 8 位整数，修改公式后编译时穷举整个输入域。
const _: () = {
    let mut i = 0;
    while i < 256 {
        assert!(unit(i as u8).to_bits() == (i as f32 / 255.0).to_bits());
        assert!((unit(i as u8) * 255.0 + 0.5) as u8 == i as u8);
        i += 1;
    }
};

#[inline(always)]
fn color([r, g, b, a]: [u8; 4]) -> Vec4 {
    vec4(unit(r), unit(g), unit(b), unit(a))
}

/// 共用上下两个源行及纵向权重，避免每个目标像素重复算 Y 和纹理寻址模式。
/// 横向仍逐次相加，分带、缩放和倒序 UV 都必须和通用三角形路径同序。
#[inline(never)]
pub(super) fn draw(tex: &EguiTexture, dst: &mut [[u8; 4]], uv: Vec2, step: f32) {
    #[cfg(all(target_arch = "x86_64", feature = "std"))]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: 仅在运行时确认处理器支持 AVX2 后进入。
        // 第一像素只用于选择是否值得尝试快路径，不能证明其余像素不透明。
        // 一行只分派一次，带透明边框的图片可直接走完整插值与混合。
        return unsafe {
            if uv.y != 0. && tex.data.first().is_some_and(|p| p[3] == 255) {
                draw_avx2::<true>(tex, dst, uv, step)
            } else {
                draw_avx2::<false>(tex, dst, uv, step)
            }
        };
    }
    draw_scalar(tex, dst, uv, step);
}

/// 独立处理没有 AVX2 的机器、行尾以及异常 UV，不多读下一行数据。
fn draw_scalar(tex: &EguiTexture, dst: &mut [[u8; 4]], uv: Vec2, step: f32) {
    let sy = uv.y * tex.fsize.y - 0.5;
    let y = sy.floor() as i32;
    let fy = sy - y as f32;
    let row = |i: i32| {
        let at = i.clamp(0, tex.height_extent) as usize * tex.width;
        &tex.data[at..at + tex.width]
    };
    let top = row(y);
    let bottom = row(y.saturating_add(1));
    let mut u = uv.x;
    for pixel in dst {
        let sx = u * tex.fsize.x - 0.5;
        let x = sx.floor() as i32;
        let fx = sx - x as f32;
        let left = x.clamp(0, tex.width_extent) as usize;
        let right = x.saturating_add(1).clamp(0, tex.width_extent) as usize;
        // 与通用采样器的零坐标快捷路径一致。局部纹理更新可能保留初始零点颜色。
        let src = if u == 0. && uv.y == 0. {
            tex.uv_zero_val
        } else if fx == 0. && fy == 0. {
            top[left]
        } else {
            // 先量化 RGBA 再混合。改变四个乘积的求和顺序在高对比度边缘会差一个色阶。
            let rgba = color(top[left]) * ((1. - fx) * (1. - fy))
                + color(bottom[left]) * ((1. - fx) * fy)
                + color(top[right]) * (fx * (1. - fy))
                + color(bottom[right]) * (fx * fy);
            vec4_to_u8x4(&rgba)
        };
        // GenericImpl 在完全不透明时直接覆盖。透明图沿用相同的预乘混合语义。
        *pixel = GenericImpl.egui_blend_u8(src, *pixel);
        u += step;
    }
}

/// 每个向量分量处理一个目标像素。横坐标仍严格逐次相加，直接用起点 + i*step
/// 会改变浮点舍入，长行末端甚至可能越过源像素边界。权重及颜色才并行计算。
#[cfg(all(target_arch = "x86_64", feature = "std"))]
#[target_feature(enable = "avx2")]
fn draw_avx2<const CHECK_OPAQUE: bool>(
    tex: &EguiTexture,
    dst: &mut [[u8; 4]],
    uv: Vec2,
    step: f32,
) {
    use crate::color::avx2::over_eight;
    use core::arch::x86_64::*;

    let sy = uv.y * tex.fsize.y - 0.5;
    // 整数坐标转换前排除异常 UV。极端输入沿用通用采样器的饱和转换行为。
    if !sy.is_finite() || sy.abs() >= 1.0e9 || tex.width == 0 || tex.width > i32::MAX as usize {
        return draw_scalar(tex, dst, uv, step);
    }
    let y = sy.floor() as i32;
    let fy = _mm256_set1_ps(sy - y as f32);
    let one = _mm256_set1_ps(1.);
    let half = _mm256_set1_ps(0.5);
    let wy = _mm256_sub_ps(one, fy);
    let row = |i: i32| {
        let at = i.clamp(0, tex.height_extent) as usize * tex.width;
        &tex.data[at..at + tex.width]
    };
    let top = row(y);
    let bottom = row(y + 1);
    let zero = _mm256_setzero_si256();
    let last = _mm256_set1_epi32(tex.width as i32 - 1);
    let clamp = |x| _mm256_min_epi32(last, _mm256_max_epi32(zero, x));
    let mut u = uv.x;
    let mut drawn = 0;
    for pixels in dst.chunks_exact_mut(8) {
        let start = u;
        let coords: [f32; 8] = core::array::from_fn(|_| {
            let v = u;
            u += step;
            v
        });
        let us = _mm256_setr_ps(
            coords[0], coords[1], coords[2], coords[3], coords[4], coords[5], coords[6], coords[7],
        );
        let sx = _mm256_sub_ps(_mm256_mul_ps(us, _mm256_set1_ps(tex.fsize.x)), half);
        let abs = _mm256_andnot_ps(_mm256_set1_ps(-0.0), sx);
        if _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(abs, _mm256_set1_ps(1.0e9))) != 255 {
            u = start;
            break;
        }
        let floor = _mm256_floor_ps(sx);
        let ix = _mm256_cvttps_epi32(floor);
        let left = clamp(ix);
        let right = clamp(_mm256_add_epi32(ix, _mm256_set1_epi32(1)));
        let fx = _mm256_sub_ps(sx, floor);
        let wx = _mm256_sub_ps(one, fx);
        // SAFETY: 两行都是经过切片检查的 width 个 RGBA。left 和 right 的每一项
        // 都限制在 0..width 内，比例 4 按完整像素寻址，无跨行读取或对齐要求。
        let [a, b, c, d] = unsafe {
            [
                _mm256_i32gather_epi32::<4>(top.as_ptr().cast(), left),
                _mm256_i32gather_epi32::<4>(bottom.as_ptr().cast(), left),
                _mm256_i32gather_epi32::<4>(top.as_ptr().cast(), right),
                _mm256_i32gather_epi32::<4>(bottom.as_ptr().cast(), right),
            ]
        };
        let w00 = _mm256_mul_ps(wx, wy);
        let w01 = _mm256_mul_ps(wx, fy);
        let w10 = _mm256_mul_ps(fx, wy);
        let w11 = _mm256_mul_ps(fx, fy);
        // 同时拆出八个像素的同一通道，逐项按左上、左下、右上、右下求和。
        // 不合并浮点乘加。权重为 1 时 unit 与下方量化能完整还原任一 8 位色阶。
        let channel = |shift| {
            let get = |packed| {
                let bytes = _mm256_and_si256(
                    _mm256_srlv_epi32(packed, _mm256_set1_epi32(shift)),
                    _mm256_set1_epi32(255),
                );
                let v = _mm256_cvtepi32_ps(bytes);
                _mm256_add_ps(
                    _mm256_mul_ps(v, _mm256_set1_ps(1. / 256.)),
                    _mm256_mul_ps(v, _mm256_set1_ps(1. / 65280.)),
                )
            };
            let sum = _mm256_add_ps(_mm256_mul_ps(get(a), w00), _mm256_mul_ps(get(b), w01));
            let sum = _mm256_add_ps(sum, _mm256_mul_ps(get(c), w10));
            let sum = _mm256_add_ps(sum, _mm256_mul_ps(get(d), w11));
            let bytes = _mm256_cvttps_epi32(_mm256_add_ps(
                _mm256_mul_ps(sum, _mm256_set1_ps(255.)),
                half,
            ));
            _mm256_sllv_epi32(bytes, _mm256_set1_epi32(shift))
        };
        let rgb = _mm256_or_si256(_mm256_or_si256(channel(0), channel(8)), channel(16));
        // 只检查本批已经读取的四角，局部更新使某个像素变透明时立即走原混合路径。
        // unit(255) 精确等于 1。四角全不透明时 alpha 等于四个非负权重之和，
        // 在 [0,1] 内做减法、乘法与三次相加的误差小于 32 个 f32::EPSILON，
        // 换算到 8 位还不到 0.001 个色阶，量化必为 255，背景贡献为零。
        // UV 原点有独立的缓存颜色，纵坐标为零的行仍按下方通用逻辑处理。
        let alpha = _mm256_set1_epi32(0xff00_0000_u32 as i32);
        let taps = _mm256_and_si256(_mm256_and_si256(a, b), _mm256_and_si256(c, d));
        if CHECK_OPAQUE && _mm256_testc_si256(taps, alpha) != 0 {
            // SAFETY: chunks_exact_mut(8) 恰好提供 32 字节，不读目标且不越过行尾。
            unsafe {
                pixels
                    .as_mut_ptr()
                    .cast::<__m256i>()
                    .write_unaligned(_mm256_or_si256(rgb, alpha));
            }
            drawn += 8;
            continue;
        }
        let mut src = if CHECK_OPAQUE {
            _mm256_or_si256(rgb, channel(24))
        } else {
            _mm256_or_si256(
                _mm256_or_si256(channel(0), channel(8)),
                _mm256_or_si256(channel(16), channel(24)),
            )
        };
        if uv.y == 0. {
            let is_zero = _mm256_cmp_ps::<_CMP_EQ_OQ>(us, _mm256_setzero_ps());
            src = _mm256_blendv_epi8(
                src,
                _mm256_set1_epi32(i32::from_le_bytes(tex.uv_zero_val)),
                _mm256_castps_si256(is_zero),
            );
        }
        // SAFETY: chunks_exact_mut 只给出当前目标行内的八个像素。混合使用
        // 量化后的预乘颜色，透明像素也必须保留饱和加法。
        unsafe {
            let p = pixels.as_mut_ptr().cast::<__m256i>();
            p.write_unaligned(over_eight::<false>(src, p.read_unaligned(), zero));
        }
        drawn += 8;
    }
    if drawn < dst.len() {
        draw_scalar(tex, &mut dst[drawn..], egui::vec2(u, uv.y), step);
    }
}
