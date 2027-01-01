//! 结果查看器只复制当前静态原图的像素，绝不把占位、缩略图、播放封面或画布截图
//! 交给剪贴板。复用查看器单个解码任务，较大图片等待期间仍可导航并取消复制。
use super::*;

impl Gallery {
    pub(super) fn copy_shortcut(ctx: &Context) -> bool {
        // winit 通常把快捷键转换为 Copy。嵌入式宿主也可能保留完整按键事件。
        !egui::Popup::is_any_open(ctx)
            && ctx.input(|i| {
                i.events.iter().any(|event| match event {
                    egui::Event::Copy => true,
                    egui::Event::Key {
                        key: Key::C,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } => modifiers.command && !modifiers.alt && !modifiers.shift,
                    _ => false,
                })
            })
    }

    /// 平台仅提供单向命令，通知中不声称操作系统已成功写入。
    pub(super) fn send_pixels(&mut self, ctx: &Context, pixels: egui::ColorImage) {
        let Some(source) = self.copy_image.take() else {
            return;
        };
        if pixels.resolution() != source.size {
            self.notice = "无法复制原始尺寸的图片".into();
            return;
        }
        ctx.copy_image(pixels);
        self.notice = "已发送图片到剪贴板".into();
    }

    /// 当前帧可能刚收到历史原件，或完整解码被前一张的任务延迟。只有原件身份与
    /// 尺寸都吻合才允许复制；若预览已是原始尺寸则不重复读盘或转换颜色。
    pub(super) fn copy_ready(&mut self, ctx: &Context) {
        let Some(source) = &self.copy_image else {
            return;
        };
        let frame = &self.nodes[&self.current][self.index];
        if frame
            .original
            .as_ref()
            .is_none_or(|f| !Arc::ptr_eq(f, source))
        {
            self.copy_image = None;
            return;
        }
        let pixels = self.detail.as_ref().unwrap_or(&frame.pixels);
        if pixels.resolution() == source.size {
            self.send_pixels(ctx, pixels.as_ref().clone());
        }
    }
}
