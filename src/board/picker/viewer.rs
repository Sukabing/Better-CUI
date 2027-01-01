//! 手动查看当前搜索结果的原图。下载和解码都在工作线程，画布只持有当前预览。
//! 关闭后只等待在途请求结束，不保留像素，也不允许反复开关堆叠并发下载。
use super::{Post, posts};
use egui::{Context, Rect, TextureHandle, Ui, vec2};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Decoded = (egui::ColorImage, [usize; 2]);

#[derive(Default)]
pub(super) struct Viewer {
    id: Option<String>,
    pending: Option<Receiver<Option<Decoded>>>,
    image: Option<(TextureHandle, [usize; 2])>,
    zoom: bool,
}

impl Viewer {
    /// 对应原版 viewImage，只在独立按钮上处理主键点击，不改变卡片待选状态。
    pub(super) fn button(&mut self, ui: &mut Ui, area: Rect, base: &str, post: &Post) -> bool {
        let rect = Rect::from_min_size(area.left_bottom() - vec2(0., 23.), vec2(72., 23.));
        let response = ui.place(rect, egui::Button::new("查看原图"));
        if self.pending.is_some() {
            return response
                .on_hover_text("上一张原图仍在读取，请稍后重试。")
                .clicked();
        }
        if !response
            .on_hover_text("经当前后端读取原图，不更改选择。")
            .clicked()
        {
            return false;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.id = Some(post.id.clone());
        self.pending = Some(rx);
        self.zoom = false;
        let (ctx, base, url) = (ui.ctx().clone(), base.to_owned(), post.original.clone());
        // 把返回按钮立即画出来，不能等慢速代理响应才允许用户退出。
        ctx.request_repaint();
        std::thread::spawn(move || {
            // 错误消息可能包含私人查询或地址，只向界面报告成功与否。
            let _ = tx.send(posts::view_original(&base, &url).ok());
            ctx.request_repaint();
        });
        true
    }

    /// 使用另一层模态内容，避免一次 Esc 连同父选图器及其跨页草稿一起关闭。
    pub(super) fn show(&mut self, ctx: &Context) -> bool {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.pending = None;
                    if self.id.is_some()
                        && let Ok(Some((pixels, size))) = result
                    {
                        self.image = Some((
                            ctx.load_texture("gallery-original", pixels, Default::default()),
                            size,
                        ));
                    }
                }
            }
        }
        let Some(id) = &self.id else { return false };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("gallery-original")).show(ctx, |ui| {
            let space = (ctx.content_rect().size() - vec2(64., 150.)).max(vec2(230., 90.));
            ui.set_width(space.x.min(1100.));
            ui.horizontal_wrapped(|ui| {
                close = ui.button("返回选图").clicked();
                ui.strong(format!("原图 · #{id}"));
                if let Some((_, [w, h])) = &self.image {
                    ui.label(format!("{w} × {h}"));
                    ui.checkbox(&mut self.zoom, "放大查看");
                    if (*w).max(*h) > 2048 {
                        ui.weak("预览长边已缩至 2048 像素");
                    }
                }
            });
            if let Some((texture, _)) = &self.image {
                let size = texture.resolution_vec2();
                let fit = (ui.available_width() / size.x).min(space.y / size.y);
                let scale = if self.zoom { fit.max(1.) * 2. } else { fit };
                egui::ScrollArea::both().max_height(space.y).show(ui, |ui| {
                    ui.image((texture.id(), size * scale));
                });
            } else if self.pending.is_some() {
                ui.spinner();
                ui.label("正在读取原图…");
            } else {
                ui.label("原图读取失败，可能超出 32 MiB、格式不支持或代理不可用。");
            }
        });
        if close || modal.should_close() {
            self.id = None;
            self.image = None;
            ctx.request_repaint();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Outcome, Picker,
        run_tests::{click, frame},
    };
    use super::*;
    use std::{
        io::{BufRead, BufReader, Cursor, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    /// 用小窗口和竖幅纹理检查实际绘制范围。放大后允许滚动，但返回控件必须
    /// 位于裁剪区域之外，并保持整段文字可见，避免只验证内部开关状态。
    #[test]
    fn gallery_view_original_small_window() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(480., 350.));
        let texture = ctx.load_texture(
            "portrait",
            egui::ColorImage::filled([180, 360], egui::Color32::WHITE),
            Default::default(),
        );
        let id = texture.id();
        let mut viewer = Viewer {
            id: Some("12345678".into()),
            image: Some((texture, [720, 1440])),
            ..Default::default()
        };
        for zoom in [false, true] {
            viewer.zoom = zoom;
            let mut draw = || {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |_| assert!(viewer.show(&ctx)),
                )
            };
            for _ in 0..4 {
                let _ = draw();
            }
            let output = draw();
            let back = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == "返回选图" => {
                        Some(Rect::from_min_size(t.pos, t.galley.size()))
                    }
                    _ => None,
                })
                .expect("原图预览缺少返回按钮");
            assert!(screen.contains_rect(back));
            let (image, clip) = ctx
                .tessellate(output.shapes, output.pixels_per_point)
                .iter()
                .find_map(|s| match &s.primitive {
                    egui::epaint::Primitive::Mesh(m) if m.texture_id == id => {
                        Some((m.calc_bounds(), s.clip_rect))
                    }
                    _ => None,
                })
                .expect("未绘制原图");
            assert!(screen.intersects(image.intersect(clip)));
            assert!(!back.intersects(image.intersect(clip)));
            assert_eq!(image.height() > screen.height(), zoom);
        }
    }

    /// 回环代理不解析或访问远端域名。延后发送首轮响应，确保关闭后晚到的像素
    /// 不能重开原图；再次点击才开始另一次请求，全程不改变待选列表。
    #[test]
    fn gallery_view_original_click_close_and_zoom() -> anyhow::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let base = format!("http://{}", listener.local_addr()?);
        let ctx = Context::default();
        let mut picker = Picker::new(&base, 0, &serde_json::json!({"widgets_values":["{}","{}"]}));
        picker.items.push(Post::tag_fixture());
        picker.textures.push(None);
        let tap = |picker: &mut Picker, label| {
            assert!(matches!(
                click(&ctx, picker, label, || {}),
                Outcome::Pending
            ));
        };
        tap(&mut picker, "#12");
        assert!(listener.accept().is_err());
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::new(40, 20).write_to(&mut png, image::ImageFormat::Png)?;
        for delayed in [true, false] {
            tap(&mut picker, "查看原图");
            assert_eq!(picker.viewer.id.as_deref(), Some("12"));
            let start = Instant::now();
            let mut peer = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(start.elapsed() < Duration::from_secs(4));
                std::thread::sleep(Duration::from_millis(5));
            };
            peer.set_nonblocking(false)?;
            peer.set_read_timeout(Some(Duration::from_secs(4)))?;
            let mut headers = BufReader::new(&peer).lines();
            assert!(headers.next().unwrap()?.starts_with(
                "GET /danbooru_gallery/image_proxy?url=https%3A%2F%2Fcdn.donmai.us%2Fsky.png "
            ));
            for line in headers {
                if line?.is_empty() {
                    break;
                }
            }
            if delayed {
                tap(&mut picker, "返回选图");
            }
            write!(
                peer,
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png.get_ref().len()
            )?;
            peer.write_all(png.get_ref())?;
            while picker.viewer.pending.is_some() {
                assert!(start.elapsed() < Duration::from_secs(5));
                assert!(matches!(
                    frame(&ctx, &mut picker, vec![]).0,
                    Outcome::Pending
                ));
                std::thread::sleep(Duration::from_millis(5));
            }
            if !delayed {
                assert_eq!(picker.viewer.image.as_ref().unwrap().1, [40, 20]);
                tap(&mut picker, "放大查看");
                assert!(picker.viewer.zoom);
                tap(&mut picker, "返回选图");
            }
            assert!(picker.viewer.id.is_none() && picker.viewer.image.is_none());
            assert_eq!(picker.chosen.len(), 1);
        }
        assert!(listener.accept().is_err());
        Ok(())
    }
}
