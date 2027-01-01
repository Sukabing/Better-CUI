# Better-CUI 本地 CPU 渲染版本

以 crates.io 的 `hdrshot-egui-backend 0.3.0` 为起点，保留上游说明和 MIT / Apache-2.0 许可。包的 SHA-256 为 `f39866f78b4c61a33ae1b8db79839f022cdaaad725370169890192a60ce7fb7b`。本目录的 0.3.1 是仅供本项目使用的局部版本，禁止 Cargo 发布。上游未修改版本作为主项目测试依赖保留。

- `src/bands.rs` 与 `src/lib.rs` 使用进程内共享的 Rayon 线程池，每行仅由一个任务写入。依赖标准库，本项目未提供无标准库构建。直接路径原地消费一帧的网格，允许在各带完成后打包颜色。超大网格继续先裁剪，按原始顺序合并并行绘制的图元，再按瓦片行混合。
- `render_bands` 可选接收上一帧已转换为物理像素的网格。仅在同尺寸、DPI、颜色打包方式且确认目标仍是上一帧时使用。传入 `None` 强制完整绘制。返回值 `Some(n)` 表示直绘时更新了 n 行，`None` 表示走了不保留网格的路径。参考[窗口接入与对照测试](../../docs/rows.md)。
- `src/render.rs` 将明显在当前行区间外的三角形剔除。整帧分行直绘时，至少 128 个三角形的网格在校正绕序时按每 32 个三角形收集纵向范围，范围外的整块可以跳过。分块不改变索引顺序，矩形仍能跨块合并。传入上一帧时不建索引。`with_block_index(false)` 供同机对照。`src/raster/tri.rs` 和 `rect.rs` 对读写的行号做偏移，保留原坐标系的边函数和插值顺序。没有新增裸指针并发写入。
- `src/color/avx2.rs` 在 AVX2 路径按八个 RGBA 像素处理半透明底色、固定着色纹理和普通图像。纹理尾部四像素直接读写，其余不足一组的纹理尾部使用按像素屏蔽的读写。逐像素插值产生的颜色仍按原顺序取值。CPU 指令集选择方式不变。[对照方法](../../docs/rgba-spans.md)覆盖非整组宽度、透明通道和独立原版光栅器。
- `src/raster/tri.rs` 对纹理恒定、横向颜色步长为零的渐变行仅计算一次源色。保持 8 位颜色乘法和纵向浮点步进，非零步长沿用逐像素累加。[面板对照](../../docs/panel-cpu.md)检查不同 DPI、轻微斜率和有色纹理。
- `src/egui_texture.rs` 在原有纹理上连续写入全宽增量，较窄的增量按行写入。保留更新顺序、预乘颜色及 RGBA 和 BGRA 通道顺序。[像素对照](../../src/native/texture_checks.rs)另含只测量纹理更新的用例。在项目根目录运行 `cargo test --release --locked texture_copy_trace -- --ignored --nocapture --test-threads=1` 可交替测量本地版本和独立发布版。
- 修改分行逻辑后，请在项目根目录运行 `cargo test --release --locked native::checks`。启用 metrics 可按[实测说明](../../docs/raster.md)进行工作流对照。

以下是原始上游说明。

# egui_software_backend (vendored)

The CPU rasterizer from
[egui_software_backend](https://github.com/DGriffin91/egui_software_backend)
0.0.3 by DGriffin91, licensed MIT OR Apache-2.0 (see the license files in
this folder). The published crate supports egui 0.34; this copy is ported to
egui 0.38 for the hdrshot desktop app, and published as `hdrshot-egui-backend`:

- `ahash` is a direct dependency, since egui no longer re-exports it.
- Texture updates are applied per batch, since `TexturesDelta::set` now holds
  several deltas per texture.
- The optional `rayon`, `log` and `raster_stats` features are removed, since
  the app never enabled them.
- The winit runner and test helpers are removed; the app has its own window
  code in `crates/hdrshot-gui/src/window.rs`.

Replace it with the crates.io release once one supports the egui version in
use.
