//! OpenH264 0.9.10 的 x86_64 AVX2 路径采用定点 BT.601。这里把同一个
//! 2×2 色度块的颜色转换和等比缩小合并，避免为每一帧分配全尺寸 RGB。
//! 更换解码库版本时请先用 uhd_ 测试对照 write_rgb8 + image::thumbnail。
use super::*;
use std::arch::x86_64::*;

/// 仅处理整倍数缩小且宽度能铺满向量的 I420。非整倍数缩放仍使用 image 的
/// 原始采样边界。常用倍率覆盖 4K 查看器、视频编辑器、导演时间线和悬停播放。
pub(super) fn reduce(frame: &DecodedYUV<'_>, output: [usize; 2]) -> Option<ColorImage> {
    let (sy, su, sv) = frame.strides();
    let (w, h) = frame.dimensions();
    planar(
        [w, h],
        [frame.y(), frame.u(), frame.v()],
        [sy, su, sv],
        output,
    )
}

/// 同一套 AVX2 转换兼容带填充的 OpenH264 平面和连续的系统 I420 输出。
pub(super) fn planar(
    [w, h]: [usize; 2],
    [y, u, v]: [&[u8]; 3],
    [sy, su, sv]: [usize; 3],
    output: [usize; 2],
) -> Option<ColorImage> {
    let [ow, oh] = output;
    let factor = w.checked_div(ow)?;
    if ow == 0
        || oh == 0
        || !matches!(factor, 2 | 3 | 4 | 6 | 8)
        || !h.is_multiple_of(2)
        || !w.is_multiple_of(32)
        || w != ow * factor
        || h != oh * factor
        || !is_x86_feature_detected!("avx2")
    {
        return None;
    }
    // 每个平面使用独立步幅。只切出实际可见像素，解码器填充列不得参加平均。
    if sy < w
        || su < w / 2
        || sv < w / 2
        || y.len() < sy.checked_mul(h)?
        || u.len() < su.checked_mul(h / 2)?
        || v.len() < sv.checked_mul(h / 2)?
    {
        return None;
    }
    // 按顺序追加已转换的像素。1080p 每帧少一次约 8 MiB 的黑色填充，
    // 无需 set_len 或引用未初始化的像素。
    let mut result = Vec::with_capacity(ow * oh);
    // SAFETY: 已检查运行时指令集。内层只读定长数组，函数返回前不再调用解码器。
    unsafe {
        if factor == 3 {
            thirds([y, u, v], [sy, su, sv], output, &mut result);
        } else {
            rows([y, u, v], [sy, su, sv], factor, output, &mut result);
        }
    }
    Some(ColorImage::new(output, result))
}

#[target_feature(enable = "avx2")]
unsafe fn rows(
    planes: [&[u8]; 3],
    strides: [usize; 3],
    factor: usize,
    [ow, oh]: [usize; 2],
    result: &mut Vec<C>,
) {
    let [y, u, v] = planes;
    let [sy, su, sv] = strides;
    let group = factor / 2;
    let half = ow * group;
    // 每个输出行只需要三条色彩累加行。最大 8×8×255=16320，u16 足够。
    // 二倍缩小直接写输出，其他倍率先累加垂直方向，再横向合并。
    let mut sum = if group == 1 {
        Vec::new()
    } else {
        vec![0u16; half * 3]
    };
    for row in 0..oh {
        for j in 0..group {
            let cy = row * group + j;
            let top = &y[2 * cy * sy..][..half * 2];
            let bottom = &y[(2 * cy + 1) * sy..][..half * 2];
            let cb = &u[cy * su..][..half];
            let cr = &v[cy * sv..][..half];
            for i in 0..half / 16 {
                let x = i * 16;
                // SAFETY: 每次取两行各 32 个亮度、两行色度各 16 个字节。
                // 数组分块不跨行，无对齐要求。
                let colors = unsafe {
                    block(
                        &top.as_chunks::<32>().0[i],
                        &bottom.as_chunks::<32>().0[i],
                        &cb.as_chunks::<16>().0[i],
                        &cr.as_chunks::<16>().0[i],
                    )
                };
                if group == 1 {
                    // SAFETY: 当前函数已启用 AVX2，输出为恰好十六个 RGBA 像素。
                    let mut rgba = [0u8; 64];
                    unsafe {
                        store_rgba(colors, &mut rgba);
                    }
                    result.extend_from_slice(bytemuck::cast_slice(&rgba));
                } else {
                    for (line, values) in sum.chunks_exact_mut(half).zip(colors) {
                        let section = &mut line[x..x + 16];
                        // SAFETY: 此切片恰好含 16 个 u16。首轮覆盖，后续只读已初始化的行。
                        unsafe {
                            let ptr = section.as_mut_ptr().cast::<__m256i>();
                            let total = if j == 0 {
                                values
                            } else {
                                _mm256_add_epi16(values, _mm256_loadu_si256(ptr))
                            };
                            _mm256_storeu_si256(ptr, total);
                        }
                    }
                }
            }
        }
        if group > 1 {
            let count = (factor * factor) as u16;
            for x in 0..ow {
                let channel = |c: usize| {
                    let start = c * half + x * group;
                    let total = sum[start..start + group].iter().sum::<u16>();
                    ((total + count / 2) / count) as u8
                };
                result.push(C::from_rgb(channel(0), channel(1), channel(2)));
            }
        }
    }
}

/// 3:1 的格子跨越色度边界。一次处理六条源行，正好对应两个输出行，
/// 这样不必创建 4K RGB 中间图或对相邻色度样本做有损插值。
#[target_feature(enable = "avx2")]
unsafe fn thirds(
    [y, u, v]: [&[u8]; 3],
    [sy, su, sv]: [usize; 3],
    [ow, oh]: [usize; 2],
    result: &mut Vec<C>,
) {
    let w = ow * 3;
    // 每通道三个源行累加不超过 765。三个相邻列的和再加 4 后除 9，
    // 与 image::thumbnail 的整数舍入相同。首个源行覆盖上次迭代的结果。
    let mut sums = vec![0u16; w * 6];
    for pair in 0..oh / 2 {
        for j in 0..3 {
            let cy = pair * 3 + j;
            for block in 0..w / 32 {
                // SAFETY: planar 已核对平面长度、步幅和 AVX2。只把可见区域
                // 内的完整块交给向量函数，色度列数恰为亮度的一半。
                let rgb = unsafe {
                    colors(
                        &y[cy * 2 * sy..][..w].as_chunks::<32>().0[block],
                        &y[(cy * 2 + 1) * sy..][..w].as_chunks::<32>().0[block],
                        &u[cy * su..][..w / 2].as_chunks::<16>().0[block],
                        &v[cy * sv..][..w / 2].as_chunks::<16>().0[block],
                    )
                };
                for (channel, rows) in rgb.into_iter().enumerate() {
                    for (line, bytes) in rows.into_iter().enumerate() {
                        let row = j * 2 + line;
                        let offset = ((row / 3) * 3 + channel) * w + block * 32;
                        let halves = [
                            _mm256_castsi256_si128(bytes),
                            _mm256_extracti128_si256::<1>(bytes),
                        ];
                        for (part, pixels) in
                            sums[offset..offset + 32].chunks_exact_mut(16).zip(halves)
                        {
                            let values = _mm256_cvtepu8_epi16(pixels);
                            // SAFETY: 每块正好 16 个已初始化的 u16，使用非对齐读写。
                            unsafe {
                                let ptr = part.as_mut_ptr().cast::<__m256i>();
                                let total = if row % 3 == 0 {
                                    values
                                } else {
                                    _mm256_add_epi16(values, _mm256_loadu_si256(ptr))
                                };
                                _mm256_storeu_si256(ptr, total);
                            }
                        }
                    }
                }
            }
        }
        for line in sums.chunks_exact(w * 3) {
            let (red, gb) = line.split_at(w);
            let (green, blue) = gb.split_at(w);
            let avg = |v: &[u16]| ((v[0] + v[1] + v[2] + 4) / 9) as u8;
            for ((r, g), b) in red
                .chunks_exact(3)
                .zip(green.chunks_exact(3))
                .zip(blue.chunks_exact(3))
            {
                result.push(C::from_rgb(avg(r), avg(g), avg(b)));
            }
        }
    }
}

#[target_feature(enable = "avx2")]
unsafe fn block(top: &[u8; 32], bottom: &[u8; 32], cb: &[u8; 16], cr: &[u8; 16]) -> [__m256i; 3] {
    // SAFETY: 调用方已检查 AVX2 和数组长度。相邻字节之和最多 510，两行最多 1020。
    let pair = |bytes| _mm256_maddubs_epi16(bytes, _mm256_set1_epi8(1));
    unsafe { colors(top, bottom, cb, cr) }.map(|[a, b]| _mm256_add_epi16(pair(a), pair(b)))
}

/// 16 个色度样本对应水平相邻的 16 组 2×2 像素。先对每个 RGB 分量
/// 取整并截断再求和。在 YUV 域直接求均值会使饱和边界变色。
#[target_feature(enable = "avx2")]
unsafe fn colors(
    top: &[u8; 32],
    bottom: &[u8; 32],
    cb: &[u8; 16],
    cr: &[u8; 16],
) -> [[__m256i; 2]; 3] {
    // SAFETY: 调用者检查 AVX2，loadu 以实际数组长度为限。
    unsafe {
        let a = _mm256_loadu_si256(top.as_ptr().cast());
        let b = _mm256_loadu_si256(bottom.as_ptr().cast());
        let splat = _mm256_set1_epi16;
        // 按同一半区的相邻字节拆成两组，便于稍后 packus 在合并时
        // 一次完成截断和复原位置。两个 128 位半区分别对应连续的 16 个 Y。
        let zero = _mm256_setzero_si256();
        let luma = [
            _mm256_unpacklo_epi8(a, zero),
            _mm256_unpackhi_epi8(a, zero),
            _mm256_unpacklo_epi8(b, zero),
            _mm256_unpackhi_epi8(b, zero),
        ]
        .map(|y| {
            // 先做无符号 149*Y/2，再扣除黑电平和加上 6 位定点舍入项。
            _mm256_sub_epi16(
                _mm256_srli_epi16::<1>(_mm256_mullo_epi16(y, splat(149))),
                splat(16 * 149 / 2 - 32),
            )
        });
        let chroma = |src: &[u8; 16]| {
            _mm256_sub_epi16(
                _mm256_cvtepu8_epi16(_mm_loadu_si128(src.as_ptr().cast())),
                splat(128),
            )
        };
        let u = chroma(cb);
        let v = chroma(cr);
        let red = _mm256_add_epi16(_mm256_mullo_epi16(v, splat(102)), _mm256_srai_epi16::<2>(v));
        let green = _mm256_add_epi16(
            _mm256_mullo_epi16(u, splat(-25)),
            _mm256_mullo_epi16(v, splat(-52)),
        );
        let blue = _mm256_mullo_epi16(u, splat(129));
        [red, green, blue].map(|bias| {
            // 水平相邻两个 Y 共用色度。每个通道返回上下两行已裁剪到 u8 的值。
            let left = _mm256_unpacklo_epi16(bias, bias);
            let right = _mm256_unpackhi_epi16(bias, bias);
            let pair = |a, b| {
                let lo = _mm256_srai_epi16::<6>(_mm256_adds_epi16(a, left));
                let hi = _mm256_srai_epi16::<6>(_mm256_adds_epi16(b, right));
                _mm256_packus_epi16(lo, hi)
            };
            [pair(luma[0], luma[1]), pair(luma[2], luma[3])]
        })
    }
}

/// 二倍缩放不需要跨块合并。一次性做平均值取整和通道交错，避免逐像素写入。
#[target_feature(enable = "avx2")]
unsafe fn store_rgba(sums: [__m256i; 3], dst: &mut [u8; 64]) {
    let [r, g, b] = sums.map(|s| _mm256_srli_epi16::<2>(_mm256_add_epi16(s, _mm256_set1_epi16(2))));
    let rg = _mm256_or_si256(r, _mm256_slli_epi16::<8>(g));
    let ba = _mm256_or_si256(b, _mm256_set1_epi16(-256));
    // unpack 只在各自 128 位半区内交错。先得到 0..4、8..12 和 4..8、12..16，
    // 再按连续像素重组，防止图像中间的两个四像素块对调。
    let lo = _mm256_unpacklo_epi16(rg, ba);
    let hi = _mm256_unpackhi_epi16(rg, ba);
    // SAFETY: 两个非对齐写入分别占目标数组的前后 32 字节。
    unsafe {
        _mm256_storeu_si256(
            dst.as_mut_ptr().cast(),
            _mm256_permute2x128_si256::<0x20>(lo, hi),
        );
        _mm256_storeu_si256(
            dst.as_mut_ptr().add(32).cast(),
            _mm256_permute2x128_si256::<0x31>(lo, hi),
        );
    }
}
