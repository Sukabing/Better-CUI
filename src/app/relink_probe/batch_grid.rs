//! 12 张 3:2 预览排成 4×3。回放直接点击末行与控制按钮，不调用选择方法。
//! 生产实例不会进入此场景，测试只用内存中的渐变，不读取工作流或访问网络。
use super::*;

impl App {
    pub(crate) fn batch_grid_example() -> Result<Self> {
        let mut doc = parse(crate::SAMPLE)?;
        doc["nodes"][5]["size"] = json!([620, 341]);
        let mut app = Self::replay(doc, Scene::BatchGrid);
        app.canvas.fit = false;
        app.canvas.zoom = 0.83;
        app.canvas.offset = vec2(60., 214.);
        Ok(app)
    }

    /// 纹理在第一次绘制时注册在实际窗口的 egui 上下文，离屏截图也走同一条路径。
    pub(in crate::app) fn batch_grid_fixture(&mut self, ctx: &egui::Context) {
        if !self
            .relink_probe
            .is_some_and(|r| r.scene == Scene::BatchGrid)
            || self.gallery.nodes.contains_key("6")
        {
            return;
        }
        let colors = [
            [60, 193, 203],
            [115, 140, 249],
            [201, 110, 204],
            [245, 151, 85],
        ];
        for j in 0..12 {
            let mut frame = egui::ColorImage::filled([192, 128], C::BLACK);
            let [r, g, b] = colors[j % 4];
            for (i, p) in frame.pixels_mut().iter_mut().enumerate() {
                let x = (i % 192) as f32 / 191.;
                let y = (i / 192) as f32 / 127.;
                let t = match j / 4 {
                    0 => x,
                    1 => y,
                    _ => (1. - x + y) * 0.5,
                };
                let mix = |a: f32, b: u8| (a * (1. - t) + b as f32 * t) as u8;
                *p = C::from_rgb(mix(21., r), mix(31., g), mix(71., b));
            }
            self.gallery.insert(ctx, "6".into(), frame, None, j != 0);
        }
    }

    pub(super) fn batch_grid_input(&mut self, raw: &mut RawInput, phase: usize) -> Result<()> {
        raw.focused = true;
        raw.time = Some(100. + self.relink_probe.unwrap().frame as f64 / 30.);
        raw.events.clear();
        // 检查松手后的帧。上一轮结束必须回到网格，文档与编辑历史均保持原样。
        let expected = match phase {
            2 | 6 | 12 | 18 => Some(Some(11)),
            4 | 8 | 16 | 20 => Some(Some(0)),
            0 | 10 | 14 | 22 | 31 => Some(None),
            _ => None,
        };
        if let Some(expected) = expected {
            let actual = self.gallery.focused("6");
            ensure!(
                actual == expected
                    && !self.gallery.opened
                    && self.doc == self.saved
                    && self.undo.is_empty(),
                "批量预览步骤 {phase} 期望 {expected:?} 实际 {actual:?}"
            );
        }
        let key = match phase / 2 {
            2 | 8 => Some(Key::ArrowLeft),
            3 | 9 => Some(Key::ArrowRight),
            4 | 10 => Some(Key::Escape),
            _ => None,
        };
        let pressed = phase.is_multiple_of(2);
        if let Some(key) = key {
            raw.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            return Ok(());
        }
        let local = match phase / 2 {
            0 | 5 => vec2(525., 250.),
            1 => vec2(575., 275.),
            6 => vec2(575., 25.),
            7 => vec2(75., 50.),
            _ => return Ok(()),
        };
        let bounds = crate::canvas::bounds(&self.doc["nodes"][5]);
        let pos = (bounds.min + vec2(10., 61.) + local) * self.canvas.zoom + self.canvas.offset;
        raw.events.extend([
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
        Ok(())
    }
}

/// 脚本的临时服务先用随机账号自证身份。只执行仓库内不使用任何模型的
/// 渐变与反相样例，接收正常 WebSocket 输出，再走完整画布交互路径。
#[cfg(test)]
#[test]
#[ignore = "由 scripts/compat/batch_grid.py 启动隔离 CPU 后端"]
fn batch_grid_original_backend() -> Result<()> {
    use crate::app::tests::{gesture, tick};
    let Ok(account) = std::env::var("BETTER_CUI_BATCH_ACCOUNT") else {
        return Ok(());
    };
    let base = "http://127.0.0.1:18199";
    ensure!(
        account.starts_with("shelf_") && account.len() == 38,
        "测试账号错误"
    );
    let users = backend::get(&backend::http(), &format!("{base}/users"))?;
    ensure!(users["users"][&account] == "镜头组", "服务身份校验失败");
    let ctx = egui::Context::default();
    let mut doc = parse(include_str!("../../../examples/batch.json"))?;
    for i in 0..2 {
        doc["nodes"][i]["widgets_values"][2] = json!(3);
    }
    doc["nodes"][5]["size"] = json!([620, 341]);
    let mut app = App::new(doc.clone(), None, String::new());
    app.canvas.fit = false;
    app.canvas.zoom = 1.;
    app.canvas.offset = vec2(-1360., 80.);
    app.catalog = backend::catalog(base)?;
    let prompt = prompt::compile(&doc, &app.catalog)?;
    let mut images = vec![];
    let result = backend::execute(base, &doc, &prompt, |event| {
        if let backend::Event::Output(_, ref pixels, ref original, append) = event {
            // 批量解码会按张数缩小缩略图，原件尺寸和缩略图尺寸必须分别核对。
            images.push((
                original.size,
                pixels.pixels()[0],
                append,
                pixels.resolution(),
            ));
        }
        app.event(&ctx, event);
    })?;
    ensure!(
        matches!(result, backend::Event::Finished(_)),
        "后端执行失败"
    );
    ensure!(
        images.len() == 12
            && images
                .iter()
                .enumerate()
                .all(|(i, (size, _, append, thumb))| *size == [768, 512]
                    && *append == (i != 0)
                    && thumb[0] == 591
                    && (393..=395).contains(&thumb[1]))
            && images[0].1 != images[3].1
            && images
                .as_chunks::<3>()
                .0
                .iter()
                .all(|triple| triple.iter().all(|frame| frame.1 == triple[0].1)),
        "输出图片或顺序不正确 {images:?}"
    );
    ensure!(app.gallery.nodes["6"].len() == 12, "图片未全部送达");
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let origin = pos2(520., 231.);
    let last = origin + vec2(525., 250.);
    gesture(&ctx, &mut app, last, last);
    ensure!(
        app.gallery.focused("6") == Some(11) && !app.gallery.opened,
        "未选中末图"
    );
    let center = origin + vec2(300., 150.);
    gesture(&ctx, &mut app, center, center);
    ensure!(
        app.gallery.test_opened() == Some(("6", 11)) && app.doc == doc && app.undo.is_empty(),
        "查看器或历史异常"
    );
    // 走查看器的无损保存路径检查最后一张的尺寸和内嵌工作流。
    let dir = tempfile::tempdir()?;
    let exported = dir.path().join("last.png");
    app.gallery.nodes["6"][11]
        .original
        .as_ref()
        .unwrap()
        .save(&exported)?;
    ensure!(
        image::image_dimensions(&exported)? == (768, 512) && load(&exported)? == doc,
        "原件或工作流损坏"
    );
    println!(
        "batch_grid_backend outputs=12 size=768x512 thumb={:?} append=match canvas=12 viewer=12 exported=match history=unchanged model=none",
        images[0].3
    );
    Ok(())
}
