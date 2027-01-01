//! winit 负责事件和输入法，egui 生成三角形，CPU 光栅化到普通内存。
//! Windows 下 softbuffer 仅提交最终像素。无窗口验收直接读取同一块帧缓冲。
use crate::{
    app::App,
    probe::{FrameTimer, workflows::Tour},
};
use anyhow::{Result, anyhow};
use egui::{Context, Pos2, RawInput, Rect, vec2};
use egui_software_backend::{BandFinish, BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// 上游直绘遇到超过 8192 物理像素的整批网格会跳过绘制。一个远端节点就可能
/// 让整个画布越界。保留一像素裕量并改走先裁剪的缓存路径，前后对照也应遵循此规则。
fn requires_tiles(jobs: &[egui::ClippedPrimitive], dpi: f32) -> bool {
    jobs.iter().any(|j| {
        let egui::epaint::Primitive::Mesh(mesh) = &j.primitive else {
            return false;
        };
        mesh.calc_bounds().size().max_elem() * dpi >= 8191.
    })
}

/// 只保留缩放后的网格、后合成图像的弱引用和光标位置。像素归窗口系统所有。
struct Previous {
    size: [usize; 2],
    dpi: f32,
    jobs: Vec<egui::ClippedPrimitive>,
    image: Option<crate::blit::Stamp>,
    cursor: Option<crate::mask::BrushOutline>,
}

impl Previous {
    /// 切换预览时旧纹理通常已退出本帧网格，释放它不影响这帧的复用。
    /// 若本帧仍画过一个随即被释放的编号，不能保证下次绘制能取到相同纹理。
    fn reusable(jobs: &[egui::ClippedPrimitive], delta: &egui::TexturesDelta) -> bool {
        delta.free.is_empty() || !jobs.iter().any(|job| {
            matches!(&job.primitive, egui::epaint::Primitive::Mesh(m) if delta.free.contains(&m.texture_id))
        })
    }
}

pub struct Cpu {
    pub ctx: Context,
    raster: EguiSoftwareRender,
    pixels: Vec<[u8; 4]>,
    tiled: bool,
    previous: Option<Previous>,
    camera: Option<(egui::Vec2, f32)>,
    preserved: bool,
    refreshed: usize,
}
impl Cpu {
    pub fn new() -> Self {
        let ctx = Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let custom = std::env::var("BETTER_CUI_FONT").unwrap_or_default();
        for name in [
            custom.as_str(),
            "C:/Windows/Fonts/msyh.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/System/Library/Fonts/PingFang.ttc",
        ] {
            if let Ok(data) = std::fs::read(name) {
                fonts
                    .font_data
                    .insert("cjk".into(), egui::FontData::from_owned(data).into());
                for family in fonts.families.values_mut() {
                    family.push("cjk".into());
                }
                break;
            }
        }
        // 便签标题与强调使用真实粗体。先在系统里查找，缺字仍沿用界面字体的回退链。
        for path in [
            "C:/Windows/Fonts/msyhbd.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        ] {
            if let Ok(data) = std::fs::read(path) {
                let mut family = fonts.families[&egui::FontFamily::Proportional].clone();
                family.insert(0, "note-bold".into());
                fonts.font_data.insert(
                    "note-bold".into(),
                    Arc::new(egui::FontData::from_owned(data)),
                );
                fonts
                    .families
                    .insert(egui::FontFamily::Name("note-bold".into()), family);
                break;
            }
        }
        ctx.set_fonts(fonts);
        ctx.set_visuals(egui::Visuals::dark());
        ctx.global_style_mut(|s| {
            s.spacing.button_padding = vec2(10., 6.);
            s.spacing.item_spacing = vec2(7., 6.);
            s.visuals.panel_fill = egui::Color32::from_rgb(30, 32, 38);
            s.visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(47, 50, 59);
            s.visuals.override_text_color = Some(egui::Color32::from_gray(225));
        });
        Self {
            ctx,
            raster: EguiSoftwareRender::new(ColorFieldOrder::Rgba).with_caching(false),
            pixels: vec![],
            tiled: false,
            previous: None,
            camera: None,
            preserved: false,
            refreshed: 0,
        }
    }
    fn frame(
        &mut self,
        app: &mut App,
        mut input: RawInput,
        [w, h]: [usize; 2],
        window: Option<&mut [u32]>,
        mut timer: Option<&mut FrameTimer>,
    ) -> egui::FullOutput {
        #[cfg(feature = "metrics")]
        crate::probe::text_time::take();
        app.gesture_input(&self.ctx, &mut input);
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui));
        app.embedded_shapes(&out.shapes);
        if let Some(t) = timer.as_mut() {
            t.mark(0);
        }
        // 连续平移和缩放几乎必然改变整张画布。尽早释放旧网格，既省去逐项比较，
        // 也允许三角化阶段直接复用刚释放的内存。相机不变仍须比较图元。
        let camera = app.camera();
        if self.camera.replace(camera) != Some(camera) || !self.preserved {
            self.previous = None;
        }
        let mut jobs = self
            .ctx
            .tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
        app.inspect_meshes(&jobs);
        let live = window.is_some();
        let pixels: &mut [[u8; 4]] = if let Some(words) = window {
            // softbuffer 独占这块 CPU 内存直到 present。按相同大小的 RGBA 字节组重借用，
            // 避免额外申请全帧临时内存。窗口字节序只在所有混合完成后转换一次。
            assert_eq!(words.len(), w * h);
            bytemuck::cast_slice_mut(words)
        } else {
            self.pixels.resize(w * h, [0; 4]);
            &mut self.pixels
        };
        if let Some(t) = timer.as_mut() {
            t.mark(1);
        }
        // 切换时移动同一个渲染器，保留字体图集和用户纹理的增量更新。
        let tiled = requires_tiles(&jobs, out.pixels_per_point);
        if tiled != self.tiled {
            let renderer = std::mem::replace(
                &mut self.raster,
                EguiSoftwareRender::new(ColorFieldOrder::Rgba),
            );
            self.raster = renderer.with_caching(tiled);
            self.tiled = tiled;
        }
        // 分行渲染在工作线程内清空各自的目标行，并消费本帧网格。
        let blit = app.take_blit();
        let dpi = out.pixels_per_point;
        // 在实际提交给 CPU 合成器的位置验证 DPI 换算，包含拖动时的亚像素坐标。
        if let Some((valid, total)) = &mut app.pixel_frames {
            *total += 1;
            if let Some(b) = &blit {
                let [w, h] = b.image.resolution();
                let origin = b.target.min.to_vec2() * dpi;
                let size = b.target.size() * dpi;
                if (origin - origin.round()).length() < 0.01
                    && (size - vec2(w as f32, h as f32)).length() < 0.01
                {
                    *valid += 1;
                }
            }
        }
        let cursor = blit.as_ref().and_then(|_| app.mask.as_ref()?.cursor);
        // 只有 age=1 时保留过上一帧网格。换图、拖动、缩放、波形播放线变化以及
        // 弹出菜单切换绘制路径均使之前的合成结果失效。截屏始终走独立全帧路径。
        self.preserved = false;
        let previous = self.previous.take();
        let retain = live && !tiled;
        let old = previous.as_ref().filter(|p| {
            retain
                && p.size == [w, h]
                && p.dpi == dpi
                && match (&p.image, &blit) {
                    (Some(stamp), Some(b)) => stamp.matches(b),
                    (None, None) => true,
                    _ => false,
                }
        });
        // 光标不是 egui 网格。只移动光标时保留其他条带，旧轮廓下方的透明像素
        // 也要从干净背景重新合成，不能在上次已打包的颜色上再次混合。
        let mut damage = [0..0, 0..0];
        if let Some(p) = old
            && p.cursor != cursor
        {
            damage = [p.cursor, cursor].map(|c| c.map_or(0..0, |c| c.rows(dpi)));
        }
        // 完全复用的静止帧不创建采样表。并行条带共享同一份只读横向权重，
        // 依次合成图片、笔刷、窗口字节序，无需在主线程再遍历整屏。
        let sampler = std::sync::OnceLock::new();
        let finish = |first: usize, band: &mut [[u8; 4]]| {
            if let Some(b) = &blit {
                if let Some(paint) = sampler.get_or_init(|| b.prepare(w, h, dpi, true)) {
                    paint(first, band);
                }
                if let Some(c) = cursor {
                    c.draw(band, w, dpi, first);
                }
            }
            crate::blit::window(band);
        };
        let post = BandFinish {
            draw: &finish,
            damage: &damage,
        };
        let refreshed = self.raster.render_bands(
            &mut BufferMutRef::new(pixels, w, h),
            &mut jobs,
            &out.textures_delta,
            out.pixels_per_point,
            live.then_some(&post),
            old.map(|p| p.jobs.as_slice()),
        );
        // 此时 softbuffer 已按窗口字节序打包。只在显式预览与原图复测中比较像素，
        // 下一次 draw 才消费结果，present 或显存读取失败仍会中止整轮验证。
        if live {
            app.check_reuse_buffer(blit.as_ref(), dpi, w, pixels);
            #[cfg(all(windows, feature = "metrics"))]
            if let Some(run) = &mut app.inference {
                run.inspect_buffer(dpi, w, pixels);
            }
        }
        self.refreshed = refreshed.unwrap_or(h);
        if retain && refreshed.is_some() && Previous::reusable(&jobs, &out.textures_delta) {
            self.previous = Some(Previous {
                size: [w, h],
                dpi: out.pixels_per_point,
                jobs,
                image: blit.as_ref().map(crate::blit::Blit::stamp),
                cursor,
            });
        }
        // CPU 光栅器借用增量，返回时更新和释放均已完成。显式确认消费，
        // 否则 egui 在调试构建丢弃 FullOutput 时会把它当作漏绘的一帧。
        out.textures_delta.clear();
        if let Some(t) = timer.as_mut() {
            t.mark(2);
        }
        // 截图输出未打包的 RGBA，保留串行参考路径以便独立核对窗口条带边界。
        if !live && let Some(b) = &blit {
            b.composite(pixels, w, dpi);
            if let Some(c) = cursor {
                c.draw(pixels, w, dpi, 0);
            }
        }
        if let Some(t) = timer {
            t.mark(3);
        }
        out
    }
    /// 以不可变视图检查真实光栅化结果，避免测试重新实现一份绘制逻辑。
    #[cfg(test)]
    pub(crate) fn test_pixels(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    #[cfg(test)]
    pub(crate) fn camera_frame(&mut self, app: &mut App, time: f64, events: Vec<egui::Event>) {
        self.camera_frame_at_dpi(app, time, events, [1440, 900], 1.);
    }

    /// 指定时钟及物理窗口大小。改变显示比例时，输入事件已由窗口系统转为新逻辑坐标。
    #[cfg(test)]
    pub(crate) fn camera_frame_at_dpi(
        &mut self,
        app: &mut App,
        time: f64,
        events: Vec<egui::Event>,
        [w, h]: [usize; 2],
        dpi: f32,
    ) {
        let mut raw = RawInput {
            time: Some(time),
            events,
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(w as f32, h as f32) / dpi,
            )),
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        self.frame(app, raw, [w, h], None, None);
    }

    /// 首帧测量面板，后续帧与真实窗口一样复用字形和几何布局。
    pub fn snapshot(&mut self, app: &mut App, path: Option<&Path>) -> Result<()> {
        let (w, h) = (1440, 900);
        // 离屏没有事件循环时钟，三次默认帧只推进约 50 ms，模态窗口仍处于
        // 淡入阶段。显式推进 UI 时钟，复用同一 Context 时也不倒退。
        let start = self.ctx.input(|i| i.time);
        for delta in [0.016, 0.032, 0.35] {
            self.frame(
                app,
                RawInput {
                    time: Some(start + delta),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))),
                    ..Default::default()
                },
                [w, h],
                None,
                None,
            );
        }
        if let Some(p) = path {
            image::save_buffer_with_format(
                p,
                self.pixels.as_flattened(),
                w as u32,
                h as u32,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
        }
        Ok(())
    }
}

#[cfg(all(windows, feature = "metrics"))]
mod desktop;
#[cfg(all(windows, feature = "metrics"))]
mod keymap_probe;
mod repaint;
mod resize;

type WindowView = (
    Arc<Window>,
    egui_winit::State,
    softbuffer::Surface<Arc<Window>, Arc<Window>>,
);
struct Host {
    cpu: Cpu,
    app: App,
    view: Option<WindowView>,
    clipboard_mods: winit::keyboard::ModifiersState,
    #[cfg(all(windows, feature = "metrics"))]
    meter: Option<crate::metrics::Meter>,
    #[cfg(all(windows, feature = "metrics"))]
    desktop: Option<desktop::Probe>,
    repaint: repaint::Deadlines,
    wake: Option<Instant>,
    // 显式按需回放或推理对照。默认测量仍持续重绘以保持压力基线可比。
    paced: bool,
    probe: Option<Instant>,
    // 推理诊断可能要等待慢盘数分钟。系统暂停 WM_PAINT 时，仍应
    // 按时处理进度与超时，不能依赖下一次用户输入唤醒窗口。
    inference_tick: Instant,
    timing: crate::probe::Timing,
    tour: Option<Tour>,
    resize: Option<resize::Probe>,
    // 只用于本地回放探针与工作流巡检，普通窗口和在线任务始终可见。
    hidden: bool,
    error: Option<String>,
}
impl Host {
    // 仅显式指定内置合成场景时启用。用户的 --preview-at 也使用网格计数，
    // 不能以存在预览为依据启用客户区回读。
    fn desktop_probe(&self) -> bool {
        #[cfg(all(windows, feature = "metrics"))]
        return self.desktop.is_some();
        #[cfg(not(all(windows, feature = "metrics")))]
        false
    }
    fn open(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let desktop = self.desktop_probe();
        let attr = Window::default_attributes()
            .with_active(self.tour.is_none() && self.resize.is_none() && !self.hidden && !desktop)
            .with_visible(!self.hidden)
            .with_title(if desktop {
                "Better-CUI · CPU 预览测量（12 秒自动关闭）"
            } else if self.resize.is_some() {
                "Better-CUI · 窗口缩放回放（关闭可停止）"
            } else if self.tour.is_some() {
                "Better-CUI · 离线画布巡检（关闭可停止）"
            } else {
                "Better-CUI"
            })
            .with_inner_size(if desktop {
                LogicalSize::new(960., 600.)
            } else {
                LogicalSize::new(1440., 900.)
            })
            .with_min_inner_size(LogicalSize::new(800., 520.));
        let window = Arc::new(el.create_window(attr)?);
        let state = egui_winit::State::new(
            self.cpu.ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            // 软件纹理无需满足 WebGL 兼容设备的 2048 限制。覆盖 150% 下的
            // 2160 像素窗口，单张连线层另有独立总像素上限。
            Some(4096),
        );
        let context = softbuffer::Context::new(window.clone()).map_err(|e| anyhow!("{e}"))?;
        let surface =
            softbuffer::Surface::new(&context, window.clone()).map_err(|e| anyhow!("{e}"))?;
        window.request_redraw();
        self.view = Some((window, state, surface));
        Ok(())
    }
    fn draw(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let (win, state, surf) = self.view.as_mut().unwrap();
        if self.app.inference.is_some() {
            self.inference_tick = Instant::now() + Duration::from_millis(50);
        }
        let size = win.inner_size();
        let (Some(w), Some(h)) = (
            std::num::NonZeroU32::new(size.width),
            std::num::NonZeroU32::new(size.height),
        ) else {
            if self.probe.is_some() {
                return Err(anyhow!("测量窗口没有可绘制区域，样本无效"));
            }
            return Ok(());
        };
        if let Some(t) = self.probe {
            let s = t.elapsed().as_secs_f32();
            self.app.step_reuse_probe(&self.cpu.ctx)?;
            let duration = if let Some(deadline) = self.app.sample_deadline() {
                deadline
            } else if self.tour.is_some() {
                Tour::SECONDS
            } else {
                12.
            };
            if s >= duration {
                self.app.verify_probe()?;
                #[cfg(all(windows, feature = "metrics"))]
                if let Some(check) = &self.desktop {
                    check.verify()?;
                }
                if let Some(resize) = &self.resize {
                    resize.verify()?;
                }
                self.timing.report(s, size.width, size.height)?;
                if let Some(tour) = &mut self.tour
                    && tour.advance(&mut self.app)?
                {
                    // 保留同一个窗口和进程级显存峰值，只重置相机时间和帧统计。
                    self.timing = Default::default();
                    self.probe = Some(Instant::now());
                    win.request_redraw();
                    return Ok(());
                }
                el.exit();
                return Ok(());
            }
            self.app.animate(s);
        }
        // 把系统等待和仪表开销与 CPU 绘制分开，普通窗口跳过额外计时。
        let acquire = self.probe.map(|_| Instant::now());
        surf.resize(w, h).map_err(|e| anyhow!("{e}"))?;
        let mut b = surf.buffer_mut().map_err(|e| anyhow!("{e}"))?;
        let mut timer = acquire.map(FrameTimer::acquired);
        let mut raw = state.take_egui_input(win);
        #[cfg(all(windows, feature = "metrics"))]
        if let (Some(check), Some(start)) = (&mut self.desktop, self.probe) {
            check.input(
                &self.cpu.ctx,
                start.elapsed().as_secs_f32(),
                &mut self.app,
                &mut raw,
            )?;
        }
        self.app.text_probe_input(&mut raw)?;
        self.app.relink_input(&mut raw)?;
        self.app.embedded_input(&mut raw)?;
        // age 为 0 时内容未定义，为 2 时是更早的帧，只有 1 可与保留的网格对应。
        self.cpu.preserved = b.age() == 1;
        self.repaint.begin();
        let out = self.cpu.frame(
            &mut self.app,
            raw,
            [size.width as usize, size.height as usize],
            Some(&mut b),
            timer.as_mut(),
        );
        // 仅正常窗口装配本地设置。每次完整重绘后统一收集菜单、快捷键和设置页产生的改动。
        self.app.save_preferences(&self.cpu.ctx);
        state.handle_platform_output(win, out.platform_output);
        self.app.alerts.dispatch(win);
        // 仍完整提交可用像素。窗口被遮挡后恢复也会收到 RedrawRequested，
        // 此时系统要求重绘的区域可能大于本帧界面自身的变化区域。
        #[cfg(all(windows, feature = "metrics"))]
        let sample = if let (Some(check), Some(start)) = (&mut self.desktop, self.probe) {
            check.sample(start.elapsed().as_secs_f32(), &self.app, &b)?
        } else {
            None
        };
        let submit = timer.as_ref().map(|_| Instant::now());
        b.present().map_err(|e| anyhow!("{e}"))?;
        // 在任何像素回读、校验队列或 DXGI 查询之前记时。普通窗口不读时钟。
        let submitted = submit.map(|start| {
            let end = Instant::now();
            if let Some(timer) = timer.as_mut() {
                timer.submitted(start, end);
            }
            end
        });
        #[cfg(not(all(windows, feature = "metrics")))]
        let _ = submitted;
        #[cfg(all(windows, feature = "metrics"))]
        let readback = sample.is_some();
        #[cfg(all(windows, feature = "metrics"))]
        if let (Some(check), Some(expected)) = (&mut self.desktop, sample) {
            check.presented(win, size, &expected)?;
        }
        #[cfg(all(windows, feature = "metrics"))]
        if let Some(m) = &mut self.meter {
            let query = Instant::now();
            m.sample()?;
            if let Some(timer) = &mut timer {
                timer.queried(query);
            }
            if let Some((child, before_first_frame)) = self.app.video_child()? {
                m.sample_decoder(child, before_first_frame)?;
            }
        }
        #[cfg(all(windows, feature = "metrics"))]
        if let Some(run) = &mut self.app.inference {
            run.presented(submitted.ok_or_else(|| anyhow!("推理诊断缺少提交时刻"))?)?;
        }
        if let Some(timer) = timer {
            self.timing.rows(self.cpu.refreshed, size.height as usize);
            self.timing.presented(timer);
            #[cfg(all(windows, feature = "metrics"))]
            if let Some(check) = &mut self.desktop
                && let Some(gap) = self.timing.last_interval_us()
            {
                check.interval(readback, gap);
            }
        }
        if let (Some(resize), Some(start)) = (&mut self.resize, self.probe) {
            resize.presented(win, size, self.cpu.refreshed, start.elapsed().as_secs_f32())?;
        }
        let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        let now = Instant::now();
        self.wake = self.repaint.finish(now, delay);
        if self.paced {
            // 隐藏窗口不会收到可靠的 WM_PAINT。在最后一帧提交后再核对一次
            // 截止时间，停播时为 0，即便 egui 不再请求刷新也能退出并验尾帧。
            let duration = self.app.sample_deadline().unwrap_or(12.);
            self.wake = repaint::with_timeout(self.wake, self.probe.unwrap(), duration);
        } else if self.probe.is_some() || self.wake.is_some_and(|t| t <= now) {
            win.request_redraw();
        }
        Ok(())
    }
}
impl ApplicationHandler for Host {
    /// 工作线程的即时请求只负责唤醒。绘制和窗口状态始终在事件线程上处理。
    fn user_event(&mut self, _el: &ActiveEventLoop, (): ()) {
        if self.paced {
            self.wake = Some(Instant::now());
        } else if let Some((win, _, _)) = &self.view
            && win.is_minimized() != Some(true)
        {
            win.request_redraw();
        }
    }
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.view.is_none()
            && let Err(e) = self.open(el)
        {
            self.error = Some(format!("{e:#}"));
            el.exit();
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // 最小化后 Windows 可能无限期暂停重绘。测量不能把恢复前的间隔
        // 混入帧统计，也不能主动恢复用户最小化的窗口。普通编辑窗口仍可休眠。
        if self.probe.is_some()
            && matches!(&event, WindowEvent::Resized(s) if s.width==0 || s.height==0)
        {
            self.error = Some("测量窗口已最小化或尺寸为零，样本无效".into());
            el.exit();
            return;
        }
        let desktop = self.desktop_probe();
        if self.hidden && matches!(event, WindowEvent::RedrawRequested) {
            return;
        }
        let Some((win, state, _)) = &mut self.view else {
            return;
        };
        // 真实文档巡检和输入探针仅允许窗口生命周期和显示变化进入 egui。
        // 过滤键盘、指针、粘贴和拖放，避免在无人值守的测量过程中执行编辑或提交操作。
        if (self.hidden
            || desktop
            || self.tour.is_some()
            || self.app.inference.is_some()
            || self.app.text_probe.is_some()
            || self.app.relink_probe.is_some())
            && !matches!(
                event,
                WindowEvent::RedrawRequested
                    | WindowEvent::CloseRequested
                    | WindowEvent::Resized(_)
                    | WindowEvent::ScaleFactorChanged { .. }
            )
        {
            return;
        }
        // 浏览器复制节点可能只提供 HTML，egui-winit 默认只读取文本和图片。
        // 仅在画布截获快捷键。Ctrl+Shift+V 不是 egui 默认粘贴组合，
        // 因此也要处理纯文本回退。文本编辑器继续使用系统自己的按键行为。
        use winit::keyboard::ModifiersState as Keys;
        let cmd = if cfg!(target_os = "macos") {
            Keys::SUPER
        } else {
            Keys::CONTROL
        };
        let connected = self.clipboard_mods == (cmd | Keys::SHIFT);
        match &event {
            WindowEvent::ModifiersChanged(mods) => self.clipboard_mods = mods.state(),
            WindowEvent::Focused(false) => self.clipboard_mods = Keys::empty(),
            WindowEvent::KeyboardInput {
                event: key,
                is_synthetic: false,
                ..
            } if key.state.is_pressed()
                && (connected || (cfg!(windows) && self.clipboard_mods == cmd))
                && matches!(key.logical_key.as_ref(), winit::keyboard::Key::Character(s) if s.eq_ignore_ascii_case("v"))
                && self.app.canvas_clipboard(&self.cpu.ctx) =>
            {
                if key.repeat {
                    return;
                }
                #[cfg(windows)]
                let paste = crate::clipboard::paste_event();
                #[cfg(not(windows))]
                let paste = None;
                let paste = paste.or_else(|| {
                    if connected {
                        state.clipboard_text().map(egui::Event::Paste)
                    } else {
                        None
                    }
                });
                if let Some(paste) = paste {
                    let events = &mut state.egui_input_mut().events;
                    // 用按下瞬间的修饰键，防止同一帧中先松开 Shift 再渲染。
                    if connected {
                        events.push(crate::clipboard::connected_key());
                    }
                    events.push(paste);
                    win.request_redraw();
                    return;
                }
            }
            _ => {}
        }
        // egui-winit 对 RedrawRequested 本身也会返回 repaint=true。本次 draw
        // 已经消费该请求，再排一帧会形成永不休眠的循环。后续动画与网络轮询
        // 由 draw 的 repaint_delay 安排，其他输入事件仍可立即唤醒窗口。
        if state.on_window_event(win, &event).repaint
            && !matches!(event, WindowEvent::RedrawRequested)
        {
            win.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested if self.probe.is_some() => {
                self.error = Some("压测被提前关闭，样本无效".into());
                el.exit()
            }
            WindowEvent::CloseRequested if self.app.may_close() => el.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.draw(el) {
                    self.error = Some(format!("{e:#}"));
                    el.exit();
                }
            }
            _ => {}
        }
    }
    fn exiting(&mut self, _el: &ActiveEventLoop) {
        #[cfg(all(windows, target_pointer_width = "64"))]
        if let Some((win, _, _)) = &self.view {
            crate::notification::desktop::show(win, None);
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // 隐藏窗口不保证收到 WM_PAINT，主动驱动同一个 softbuffer 提交路径。
        // 仅隐藏测量时轮询，不给普通窗口增加空闲负载；隐藏窗口结果单独标记。
        if self.hidden && self.view.is_some() && !el.exiting() {
            // 定时回放和按需推理只在下一次重绘到期或工作线程交付时绘制。
            // 隐藏窗口没有可靠的系统绘制通知，不能把每次事件循环唤醒算作一帧。
            if self.paced
                && let Some(t) = self.wake
                && t > Instant::now()
            {
                el.set_control_flow(ControlFlow::WaitUntil(t));
                return;
            }
            if let Err(e) = self.draw(el) {
                self.error = Some(format!("{e:#}"));
                el.exit();
            } else if !el.exiting() {
                let wait = self.wake.filter(|&t| self.paced && t > Instant::now());
                el.set_control_flow(wait.map_or(ControlFlow::Poll, ControlFlow::WaitUntil));
            }
            return;
        }
        if self.probe.is_some()
            && self
                .view
                .as_ref()
                .is_some_and(|(w, _, _)| w.is_minimized() == Some(true))
        {
            self.error = Some("测量窗口已最小化，样本无效".into());
            el.exit();
            return;
        }
        // 只在推理探针启用。正常重绘会顺延时限，超过 50 ms 未收到重绘时
        // 走同一窗口提交路径，保留 present 与显存检查，不把离屏帧计为成功。
        if self.app.inference.is_some() && self.view.is_some() && !el.exiting() {
            if Instant::now() >= self.inference_tick
                && let Err(e) = self.draw(el)
            {
                self.error = Some(format!("{e:#}"));
                el.exit();
                return;
            }
            el.set_control_flow(ControlFlow::WaitUntil(self.inference_tick));
            return;
        }
        if let Some((win, _, _)) = &self.view
            && win.is_minimized() == Some(true)
            && self.probe.is_none()
        {
            self.app.drain_events(&self.cpu.ctx);
            self.app.alerts.dispatch(win);
            self.wake = None;
            el.set_control_flow(if self.app.working() {
                ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(80))
            } else {
                ControlFlow::Wait
            });
            return;
        }
        // 空闲时睡眠。未指定下次绘制时间时等待操作系统事件，
        // 轮询任务和动画使用 WaitUntil，不能在这里退化为忙等。
        if let Some(t) = self.wake.take() {
            if t <= Instant::now() {
                if let Some((win, _, _)) = &self.view {
                    win.request_redraw();
                }
                el.set_control_flow(ControlFlow::Wait);
            } else {
                self.wake = Some(t);
                el.set_control_flow(ControlFlow::WaitUntil(t));
            }
        } else {
            el.set_control_flow(ControlFlow::Wait);
        }
    }
}
/// 只向合成 PreviewImage 发送内存中的实时预览，复用正常的纹理上传和画布路径。
/// 诊断窗口和逐帧对照共用同一幅含透明边缘的图，不访问磁盘、后端或用户剪贴板。
fn preview_example(ctx: &Context) -> Result<App> {
    let doc = serde_json::json!({"version":0.4,"last_node_id":1,"last_link_id":0,
        "nodes":[{"id":1,"type":"PreviewImage","pos":[44,88],"size":[896,552],"flags":{},
            "inputs":[{"name":"images","type":"IMAGE","link":null}],"outputs":[],"widgets_values":[]}],
        "links":[],"groups":[],"extra":{}});
    let mut app = App::new(doc, None, String::new());
    let [w, h] = [1024usize, 576];
    let pixels = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            // 一半不透明，另一半含周期渐变和锐利的透明度变化，覆盖源色和背景混合。
            let alpha = if x < w / 2 { 255 } else { (x + 7 * y) as u8 };
            egui::Color32::from_rgba_unmultiplied(
                (x * 3) as u8,
                (y * 5) as u8,
                (x ^ y) as u8,
                alpha,
            )
        })
        .collect();
    app.event(
        ctx,
        crate::backend::Event::Live(
            "1".into(),
            egui::ColorImage::new([w, h], pixels).into(),
            true,
        ),
    );
    app.preview_probe = Some(("1".into(), 0));
    Ok(app)
}

pub(crate) fn preview_probe(visible: bool) -> Result<()> {
    let cpu = Cpu::new();
    let app = preview_example(&cpu.ctx)?;
    println!("preview_hidden={} texture=1024x576 submitted=0", !visible);
    if visible {
        #[cfg(all(windows, feature = "metrics"))]
        {
            let mut host = Host::new(cpu, app, true, None, false)?;
            host.desktop = Some(desktop::Probe::visible());
            return host.run();
        }
        #[cfg(not(all(windows, feature = "metrics")))]
        anyhow::bail!("客户区测量需要 Windows metrics 构建");
    }
    run_window(cpu, app, true, None, true)
}

/// 搜索器诊断可使用隐藏窗口，后台滚动不会抢占用户键盘焦点。
pub fn picker_probe(app: App, hidden: bool) -> Result<()> {
    run_window(Cpu::new(), app, true, None, hidden)
}
/// 合成图走与默认压测相同的窗口、计时和显存查询。隐藏时不抢焦点，也不接受用户输入。
pub fn stress_probe(cpu: Cpu, app: App, hidden: bool) -> Result<()> {
    run_window(cpu, app, true, None, hidden)
}

pub fn run(cpu: Cpu, mut app: App, probe: bool) -> Result<()> {
    if !probe {
        app.load_user_settings(&cpu.ctx);
    }
    run_window(cpu, app, probe, None, false)
}

/// 只使用合成图和模拟指针，包含共享参数创建后首次绘制与撤销。
pub fn primitive_probe() -> Result<()> {
    run_window(Cpu::new(), App::primitive_example()?, true, None, true)
}

/// 只回放内置图的对齐与吸附。隐藏窗口屏蔽外部输入，提交和计量流程与交互窗口一致。
pub fn layout_probe() -> Result<()> {
    run_window(Cpu::new(), App::layout_example()?, true, None, true)
}

/// 隐藏窗口内反复进入标签和空白区，验证实际回显，不需要用户输入。
pub fn badge_probe() -> Result<()> {
    run_window(Cpu::new(), App::badge_example()?, true, None, true)
}

/// 框选、批量隐藏和断线使用相同的文档事务，不采集系统输入。
pub fn marquee_probe() -> Result<()> {
    run_window(Cpu::new(), App::marquee_example()?, true, None, true)
}

/// 同点的输入、输出和已连接点必须分别落在预期目标，且不发送工作流。
pub fn stacked_probe() -> Result<()> {
    run_window(Cpu::new(), App::stacked_example()?, true, None, true)
}

/// 隔离的旧分线节点回放，无后端、无系统输入，使用原生像素提交路径。
pub fn legacy_route_probe() -> Result<()> {
    run_window(Cpu::new(), App::legacy_route_example()?, true, None, true)
}

/// 计量覆盖菜单弹出与两种画布的切换，使用内置文档，不访问用户工作流。
pub fn instance_probe() -> Result<()> {
    run_window(Cpu::new(), App::instance_example()?, true, None, true)
}

/// 诊断回放仅合成错误消息。真实响应在隔离服务的集成测试中验证。
pub fn failure_probe() -> Result<()> {
    run_window(Cpu::new(), App::failure_example()?, true, None, true)
}

/// 测量 LoRA 列表预览、提交和撤销。测试不连接模型库。
pub fn lora_list_probe() -> Result<()> {
    run_window(Cpu::new(), App::lora_list_example()?, true, None, true)
}

/// 使用正常窗口提交和实际控件位置验证滚轮与词组操作。
pub fn trigger_probe() -> Result<()> {
    run_window(Cpu::new(), App::trigger_example()?, true, None, true)
}

/// 无人值守剪贴板回放只使用内置片段，不访问系统剪贴板。
pub fn clipboard_probe(hidden: bool) -> Result<()> {
    println!("clipboard_hidden={hidden}");
    run_window(Cpu::new(), App::clipboard_example()?, true, None, hidden)
}

pub fn route_probe(hidden: bool, connected: bool) -> Result<()> {
    let app = if connected {
        println!("reroute_hidden={hidden}");
        App::reroute_example()?
    } else {
        println!("floating_hidden={hidden}");
        App::floating_example()?
    };
    run_window(Cpu::new(), app, true, None, hidden)
}

/// 使用原生窗口的同一像素提交路径，后台复测导演台时不抢焦点。
pub fn director_probe(cpu: Cpu, app: App) -> Result<()> {
    println!("director_hidden=true");
    run_window(cpu, app, true, None, true)
}

/// 复用可见窗口的 CPU 绘制与提交。只在已成功打开的边界框页上回放临时轮廓，
/// 不触发键鼠输入、后台请求或文档写入。
pub fn boxes_probe(cpu: Cpu, app: App) -> Result<()> {
    println!("boxes_hidden=true");
    run_window(cpu, app, true, None, true)
}

/// 只回放已经取回的合成视频，测量期间不排队或写回。
pub fn video_edit_probe(cpu: Cpu, app: App) -> Result<()> {
    println!("video_edit_hidden=true");
    run_window(cpu, app, true, None, true)
}

/// 只显示已通过结构检查的本地分镜草稿，不提交或保存。
pub fn story_probe(cpu: Cpu, app: App) -> Result<()> {
    println!("storyboard_hidden=true");
    run_window(cpu, app, true, None, true)
}

/// 模型库的隐藏测量也等待真实缩略图，沿用可见窗口的回包和 CPU 解码检查。
pub fn model_probe(cpu: Cpu, app: App) -> Result<()> {
    anyhow::ensure!(
        app.model_probe || app.library_probe,
        "需要开启模型库或工作流库"
    );
    run_window(cpu, app, true, None, true)
}

/// 以实际窗口的 DPI 回放静态图片平移，不提交或保存工作流。
pub fn pixels_probe(cpu: Cpu, app: App) -> Result<()> {
    anyhow::ensure!(app.pixel_frames.is_some(), "需要实际像素查看器");
    run_window(cpu, app, true, None, true)
}

/// 使用与可见选图器相同的窗口提交和缩略图检查，自动回归时不抢焦点。
pub fn board_probe(cpu: Cpu, app: App) -> Result<()> {
    run_window(cpu, app, true, None, true)
}

/// 仅显示检查对话框，不注入选择、执行、保存或剪贴板操作。
pub fn dialog_probe(cpu: Cpu, app: App) -> Result<()> {
    anyhow::ensure!(
        app.expect_api
            || app.expect_branches
            || app.expect_paths
            || app.expect_timing
            || app.showing_upgrades(),
        "需要升级检查、API 导出预览、音频时段、模型路径检查或输出检查"
    );
    if app.expect_timing {
        println!("timing_hidden=true");
    } else if app.showing_upgrades() {
        println!("upgrades_hidden=true");
    } else if app.expect_api {
        println!("api_hidden=true");
    } else if app.expect_paths {
        println!("model_paths_hidden=true");
    } else {
        println!("branch_check_hidden=true");
    }
    run_window(cpu, app, true, None, true)
}

/// 和正式窗口一样提交像素。隐藏期间只注入回放自身的指针事件。
/// 默认仍要求进程内解码。WebM / MKV 的首帧和 Opus 波形来自 FFmpeg 软件解码，
/// 仅在显式选择该模式时允许。探测、首帧、连续播放的进程和前端各自验收。
pub fn embedded_probe(path: &Path, catalog: &Path, software: bool, execution: bool) -> Result<()> {
    if software {
        anyhow::ensure!(
            matches!(
                path.to_str().and_then(crate::media::extension),
                Some("webm" | "mkv" | "opus")
            ) && !crate::media::internal_only(),
            "仅 WebM、MKV 或 Opus 支持此回放模式，请先取消 BETTER_CUI_INTERNAL_ONLY=1"
        );
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("opus"))
        {
            println!(
                "poster_decoder=ffmpeg_cpu gpu_scope=frontend_ffprobe_waveform_separate muted=true"
            );
        } else {
            println!(
                "poster_decoder=ffmpeg_cpu gpu_scope=frontend_ffprobe_poster_playback_separate"
            );
        }
    } else {
        anyhow::ensure!(
            crate::media::internal_only(),
            "请先设置 BETTER_CUI_INTERNAL_ONLY=1"
        );
        println!("poster_decoder=internal gpu_scope=frontend_process_only");
    }
    let cpu = Cpu::new();
    let app = App::embedded_example(
        &cpu.ctx,
        path,
        crate::compat::read_catalog(catalog)?,
        execution,
    )?;
    run_window(cpu, app, true, None, true)
}

/// 固定图无人值守推理，实际走原生提交，不接收系统输入。仅显式延迟对照跳过 DXGI。
pub fn hidden_inference(app: App, device: &str) -> Result<()> {
    anyhow::ensure!(app.inference.is_some(), "缺少推理探针");
    if device == "paired-anima" {
        println!("paired_anima_hidden=true");
    } else if matches!(device, "cpu" | "cuda") {
        println!("tiny_hidden=true");
    } else {
        println!("checkpoint_hidden=true");
    }
    if app.inference.as_ref().is_some_and(|run| run.latency_only) {
        println!("latency_only=true dxgi_sampling=false");
    }
    let paced = app.inference.as_ref().is_some_and(|run| run.on_demand);
    let mut host = Host::new(Cpu::new(), app, true, None, true)?;
    host.paced = paced;
    host.run()
}

pub fn run_tour(cpu: Cpu, app: App, tour: Tour) -> Result<()> {
    let hidden = tour.hidden;
    run_window(cpu, app, true, Some(tour), hidden)
}

/// 经过同一查看器、窗口提交和进程计量。单独入口不接受任意工作流或服务器。
pub fn video_probe(path: &Path, full: bool) -> Result<()> {
    anyhow::ensure!(
        crate::media::internal_only(),
        "请先设置 BETTER_CUI_INTERNAL_ONLY=1"
    );
    let mut app = App::new(crate::graph::parse(crate::SAMPLE)?, None, String::new());
    let cpu = Cpu::new();
    let (poster, original) = crate::media::local(path)?;
    anyhow::ensure!(
        original.media.is_some_and(|info| info.video),
        "需要本地视频"
    );
    app.event(
        &cpu.ctx,
        crate::backend::Event::Output("6".into(), poster.into(), original, false),
    );
    app.open_viewer()?;
    if full {
        app.measure_full_video()?;
    }
    println!("video_hidden=true");
    let mut host = Host::new(cpu, app, true, None, true)?;
    if cfg!(all(windows, feature = "metrics"))
        && std::env::var_os("BETTER_CUI_VIDEO_PACED").as_deref() == Some(std::ffi::OsStr::new("1"))
    {
        host.paced = true;
        println!("video_paced=true");
    }
    host.run()
}

fn run_window(cpu: Cpu, app: App, probe: bool, tour: Option<Tour>, hidden: bool) -> Result<()> {
    Host::new(cpu, app, probe, tour, hidden)?.run()
}

impl Host {
    fn new(cpu: Cpu, app: App, probe: bool, tour: Option<Tour>, hidden: bool) -> Result<Self> {
        // 某些独显在空闲后一次查询可能阻塞几十毫秒。单独对照组保留绘制、
        // 时钟和像素核对，在创建适配器之前关闭显存测量，不产生零值占位。
        #[cfg(all(windows, feature = "metrics"))]
        let measure_memory = probe && !app.inference.as_ref().is_some_and(|run| run.latency_only);
        Ok(Self {
            #[cfg(all(windows, feature = "metrics"))]
            desktop: None,
            resize: app.is_resize_probe().then(resize::Probe::default),
            tour,
            hidden,
            cpu,
            app,
            view: None,
            clipboard_mods: Default::default(),
            #[cfg(all(windows, feature = "metrics"))]
            meter: measure_memory
                .then(crate::metrics::Meter::new)
                .transpose()?,
            repaint: Default::default(),
            paced: false,
            wake: Some(Instant::now() + Duration::from_millis(1)),
            probe: probe.then(Instant::now),
            inference_tick: Instant::now(),
            timing: Default::default(),
            error: None,
        })
    }

    fn run(mut self) -> Result<()> {
        let events = EventLoop::new()?;
        let backend = events.create_proxy();
        self.app.wake_on_delivery(move || {
            let _ = backend.send_event(());
        });
        let wake = events.create_proxy();
        let owner = std::thread::current().id();
        self.repaint.observe(&self.cpu.ctx);
        // draw 返回后，解码线程可能恰好交付首帧。此时仅修改 egui 的 repaint_delay
        // 无法唤醒已经睡眠的 winit。绘制线程本身的请求仍由本帧的输出合并处理。
        self.cpu.ctx.set_request_repaint_callback(move |info| {
            if info.delay.is_zero() && std::thread::current().id() != owner {
                let _ = wake.send_event(());
            }
        });
        events.run_app(&mut self)?;
        #[cfg(all(windows, feature = "metrics"))]
        if let Some(m) = self.meter
            && self.error.is_none()
        {
            m.report()?;
            if self.app.embedded_software_probe() {
                m.require_decoder_samples()?;
            }
        }
        if let Some(e) = self.error {
            anyhow::bail!(e)
        }
        Ok(())
    }
}

#[cfg(test)]
mod checks;
