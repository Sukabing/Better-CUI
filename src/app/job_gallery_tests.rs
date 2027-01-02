//! 使用真实任务面板的点击位置。只有脚本给出的临时任务 ID 才会访问隔离服务。
//! 在新图像到达时保留原工作流和缩放，历史查看器不应截获同号节点的输出。
use super::tests::{gesture, tick};
use super::*;

fn keypress(ctx: &egui::Context, app: &mut App, key: Key) {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    tick(ctx, app, vec![event(true), event(false)]);
}

#[test]
#[ignore = "使用 scripts/compat/job_gallery.py 的隔离服务"]
fn history_media_click() -> Result<()> {
    let Some(path) = std::env::var_os("BETTER_CUI_JOB_RESULTS") else {
        return Ok(());
    };
    let expected: V = serde_json::from_slice(&std::fs::read(path)?)?;
    let job = text(&expected["id"]);
    let base = "http://127.0.0.1:18199";
    let ctx = egui::Context::default();
    let mut app = App::new(parse(crate::SAMPLE)?, None, base.into());
    app.jobs.preload(&ctx, base)?;
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    ensure!(app.jobs.thumbnail_count() == 1, "没有检测到隔离任务缩略图");
    let hit = app.jobs.preview_hit.context("任务预览没有显示")?;
    let doc = app.doc.clone();
    let state = (
        app.tabs.id(),
        app.canvas.zoom,
        app.canvas.offset,
        app.undo.len(),
    );
    gesture(&ctx, &mut app, hit, hit);
    let mut selected = expected["active"].as_u64().unwrap() as usize;
    let count = list(&expected["assets"]).len();
    let mut path = None;
    for move_key in [
        None,
        Some(Key::ArrowRight),
        Some(Key::ArrowRight),
        Some(Key::ArrowRight),
        Some(Key::ArrowRight),
        Some(Key::ArrowLeft),
    ] {
        if let Some(k) = move_key {
            keypress(&ctx, &mut app, k);
            selected = (selected + if k == Key::ArrowLeft { count - 1 } else { 1 }) % count;
        }
        let until = std::time::Instant::now() + Duration::from_secs(12);
        loop {
            tick(&ctx, &mut app, vec![]);
            let viewer = app.jobs.viewer.as_ref().context("任务预览意外关闭")?;
            if viewer.ready(selected, &expected)? {
                let batch = &viewer.gallery.nodes[job];
                ensure!(
                    batch.iter().filter(|f| f.original.is_some()).count() <= 3,
                    "历史原件缓存超出预算"
                );
                let image = batch[selected].original.as_ref().unwrap();
                ensure!(image.size == [768, 512], "历史原图尺寸不符");
                path = Some(image.path.to_path_buf());
                if app
                    .take_blit()
                    .is_some_and(|blit| blit.image.resolution() == [768, 512])
                {
                    break;
                }
            }
            ensure!(
                std::time::Instant::now() < until,
                "第 {selected} 张历史图超时"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
        app.event(
            &ctx,
            Event::Live(
                "6".into(),
                egui::ColorImage::filled([32, 24], C::RED).into(),
                false,
            ),
        );
        ensure!(
            app.gallery.nodes["6"][0].thumb.resolution() == [32, 24] && !app.gallery.opened,
            "当前任务的采样帧进入了历史图库"
        );
    }
    keypress(&ctx, &mut app, Key::Escape);
    for _ in 0..2 {
        tick(&ctx, &mut app, vec![]);
    }
    ensure!(
        app.jobs.open && app.jobs.viewer.is_none() && !path.unwrap().exists(),
        "退出未释放历史媒体"
    );
    ensure!(
        app.doc == doc
            && state
                == (
                    app.tabs.id(),
                    app.canvas.zoom,
                    app.canvas.offset,
                    app.undo.len()
                )
            && app.gallery.nodes["6"][0].thumb.resolution() == [32, 24],
        "历史查看改动了原画布"
    );
    // 立即退出时可能仍有请求在途。它们只拥有已丢弃的专用接收端。
    let hit = app.jobs.preview_hit.context("退出后未返回任务列表")?;
    gesture(&ctx, &mut app, hit, hit);
    ensure!(app.jobs.viewer.is_some(), "再次点击未打开");
    app.jobs.clear_previews();
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    ensure!(
        app.jobs.viewer.is_none() && app.doc == doc,
        "缓存清理后重新弹出"
    );
    println!(
        "history_media items={count} active={} order=match visits=6 wrap=match live=isolated originals_max=3 close=released clear=match canvas=unchanged",
        expected["active"]
    );
    Ok(())
}

/// 使用真正的点击事件读取 CopyText 指令，不把测试文字发送到桌面剪贴板。
#[test]
#[ignore = "使用 scripts/compat/job_text.py 的隔离服务"]
fn history_text_click() -> Result<()> {
    use egui::{Event as Input, Modifiers, PointerButton};
    let Some(path) = std::env::var_os("BETTER_CUI_JOB_TEXT") else {
        return Ok(());
    };
    let cases: V = serde_json::from_slice(&std::fs::read(path)?)?;
    let base = "http://127.0.0.1:18199";
    let ctx = egui::Context::default();
    let mut app = App::new(parse(crate::SAMPLE)?, None, base.into());
    app.jobs.preload(&ctx, base)?;
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let before = (app.doc.clone(), app.tabs.id(), app.undo.len());
    let mut copied = 0;
    for (case, job) in list(&cases).iter().enumerate() {
        if case == 0 {
            let hit = app.jobs.preview_hit.context("无文件任务缺少文本按钮")?;
            gesture(&ctx, &mut app, hit, hit);
        } else {
            app.jobs.viewer = Some(Box::new(crate::gallery::history::History::from_job(
                &ctx,
                base,
                text(&job["id"]),
                false,
            )?));
        }
        let entries = list(&job["contents"]);
        let start = job["active"].as_u64().unwrap() as usize;
        for delta in 0..entries.len() {
            if delta > 0 {
                keypress(&ctx, &mut app, Key::ArrowRight);
            }
            let index = (start + delta) % entries.len();
            let end = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                tick(&ctx, &mut app, vec![]);
                let viewer = app.jobs.viewer.as_ref().context("任务查看器关闭")?;
                if let Some(expected) = entries[index].as_str() {
                    if let Some(pos) = viewer.text_ready(index, expected)? {
                        ensure!(app.take_blit().is_none(), "文本页残留了媒体图像");
                        if case == 0 {
                            // 先以真实指针走到末页，验证「复制全文」覆盖另外两页。
                            for page in 0..2 {
                                let (actual, hit) = app
                                    .jobs
                                    .viewer
                                    .as_ref()
                                    .unwrap()
                                    .page_state()
                                    .context("缺少翻页按钮")?;
                                ensure!(actual == page, "阅读页码不正确");
                                gesture(&ctx, &mut app, hit, hit);
                            }
                            ensure!(
                                app.jobs.viewer.as_ref().unwrap().page_state().unwrap().0 == 2,
                                "未进入末页"
                            );
                        }
                        let button = |pressed| Input::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        };
                        tick(&ctx, &mut app, vec![Input::PointerMoved(pos), button(true)]);
                        let result =
                            super::group_clipboard_tests::copy(&ctx, &mut app, button(false));
                        ensure!(
                            result.as_deref() == Some(expected),
                            "复制结果不同，第 {case} 项 {index}"
                        );
                        copied += 1;
                        break;
                    }
                } else if viewer.ready(index, job)? && app.take_blit().is_some() {
                    break;
                }
                ensure!(
                    std::time::Instant::now() < end,
                    "任务 {case} 输出 {index} 超时"
                );
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        keypress(&ctx, &mut app, Key::Escape);
        ensure!(app.jobs.viewer.is_none() && app.jobs.open, "未返回任务列表");
        ensure!(
            app.doc == before.0 && app.tabs.id() == before.1 && app.undo.len() == before.2,
            "阅读文本改变了画布"
        );
    }
    ensure!(copied == 5, "没有全部完成复制");
    println!(
        "history_text jobs=3 copies={copied} full=match files=match media=match canvas=unchanged"
    );
    Ok(())
}

/// 只处理脚本在专用服务创建的三条色卡记录。先取消一次全库确认，再按实际
/// 绘制的复选框坐标勾选非相邻项，最后要求刷新后的行和服务端历史完全一致。
#[test]
#[ignore = "仅由 scripts/compat/history_remove.py 运行"]
fn history_remove_isolated() -> Result<()> {
    use super::tests::text_control;
    let base = "http://127.0.0.1:18199";
    ensure!(
        std::env::var("BETTER_CUI_REMOVE_BASE")? == base,
        "需要专用隔离服务"
    );
    let text = std::env::var("BETTER_CUI_REMOVE_IDS")?;
    let ids: Vec<_> = text.split(',').collect();
    ensure!(
        ids.len() == 3
            && ids.iter().all(|id| uuid::Uuid::try_parse(id).is_ok())
            && ids.iter().collect::<std::collections::BTreeSet<_>>().len() == 3,
        "需要三条独立的测试任务"
    );
    let ctx = egui::Context::default();
    let mut app = App::new(parse(crate::SAMPLE)?, None, base.into());
    let before = app.doc.clone();
    app.jobs.preload(&ctx, base)?;
    let visible = app.jobs.test_history_ids();
    ensure!(
        visible.len() == 3 && ids.iter().all(|id| visible.contains(id)),
        "测试服务包含其他记录"
    );
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    let click = |a: &mut App, label: &str| {
        let pos = text_control(&ctx, a, label, 0.);
        gesture(&ctx, a, pos, pos);
    };
    click(&mut app, "管理历史…");
    click(&mut app, "清空全部历史…");
    click(&mut app, "返回选择");
    for index in [0, 2] {
        let hit = app.jobs.removal_hit(ids[index]).context("没有绘制选择框")?;
        gesture(&ctx, &mut app, hit, hit);
    }
    click(&mut app, "删除所选 2 条…");
    click(&mut app, "确认删除所选");
    let until = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        tick(&ctx, &mut app, vec![]);
        if app.jobs.test_history_ids() == [ids[1]] {
            break;
        }
        ensure!(std::time::Instant::now() < until, "等待删除后刷新超时");
        std::thread::sleep(Duration::from_millis(25));
    }
    ensure!(
        app.doc == before && app.undo.is_empty() && app.serial == 0,
        "工作流被改变或重新提交"
    );
    println!("history_remove ui=ok cancel_clear=ok deleted=2 kept=1 submitted=0");
    Ok(())
}

/// 由隔离服务实际完成双轨混流后，从任务面板进入预览。只访问本轮随机用户，
/// 不允许把原图替换为测试图，也不把历史输出混入实时画布。
#[test]
#[ignore = "需要 scripts/compat/media_history_suite.py 的临时双轨输出"]
fn history_mixed_video_tracks() -> Result<()> {
    use super::tests::text_control;
    let base = "http://127.0.0.1:18199";
    let account = std::env::var("BETTER_CUI_MIX_ACCOUNT")?;
    let job = std::env::var("BETTER_CUI_MIX_JOB")?;
    let users = backend::get(&backend::http(), &format!("{base}/users"))?;
    ensure!(
        account.starts_with("media_")
            && users["users"][&account] == "镜头组"
            && backend::valid_id(&job),
        "需要本轮隔离任务"
    );
    let ctx = egui::Context::default();
    let mut app = App::new(parse(crate::SAMPLE)?, None, base.into());
    let before = (app.doc.clone(), app.tabs.id(), app.undo.len());
    app.jobs.preload(&ctx, base)?;
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    let hit = app.jobs.preview_hit.context("没有成片预览入口")?;
    gesture(&ctx, &mut app, hit, hit);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let file = loop {
        tick(&ctx, &mut app, vec![]);
        let gallery = &app.jobs.viewer.as_ref().context("历史窗口已关闭")?.gallery;
        if let Some(player) = &gallery.player
            && player.frame.is_some()
        {
            let source = gallery
                .nodes
                .get(&job)
                .and_then(|v| v.first())
                .and_then(|f| f.original.as_ref())
                .context("取回了错误的历史任务")?;
            ensure!(source.size == [160, 96], "成片尺寸不匹配");
            break source.path.to_path_buf();
        }
        ensure!(std::time::Instant::now() < deadline, "预览解码超时");
        std::thread::sleep(Duration::from_millis(8));
    };
    let click = |app: &mut App, label: &str| {
        for _ in 0..4 {
            tick(&ctx, app, vec![]);
        }
        let pos = text_control(&ctx, app, label, 0.);
        gesture(&ctx, app, pos, pos);
    };
    // 用户尚未点播放，首帧应静止在零点。切轨不能打开设备或启动播放。
    let position = app
        .jobs
        .viewer
        .as_ref()
        .unwrap()
        .gallery
        .player
        .as_ref()
        .unwrap()
        .position();
    assert_eq!(position, 0.);
    text_control(&ctx, &mut app, "播放", 0.);
    text_control(&ctx, &mut app, "静音", 0.);
    click(&mut app, "1× · 音轨 1");
    click(&mut app, "音轨 2");
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    text_control(&ctx, &mut app, "1× · 音轨 2", 0.);
    let player = app
        .jobs
        .viewer
        .as_ref()
        .unwrap()
        .gallery
        .player
        .as_ref()
        .unwrap();
    assert!(!player.playing && player.position() == position && player.frame.is_some());
    keypress(&ctx, &mut app, Key::Escape);
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    ensure!(
        app.jobs.viewer.is_none() && app.jobs.open && !file.exists(),
        "未释放视频或历史窗口"
    );
    assert_eq!(before, (app.doc, app.tabs.id(), app.undo.len()));
    println!("history_mux tracks=2 switched=ok paused=kept canvas=unchanged close=released");
    Ok(())
}
