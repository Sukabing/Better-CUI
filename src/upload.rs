//! 只在用户选择上传、应用遮罩或拖放复用素材时发送图片或音视频。后端负责同名冲突，使用响应中的实际文件名。
//! 事件携带原节点快照，上传期间切换画布或改过输入时不写入错误节点。
use crate::{
    backend::{self, Event},
    graph::text,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value as V;
use std::{
    collections::HashSet,
    io::{Cursor, Read},
    path::Path,
    sync::mpsc,
};

/// 只有明确选择文件时才会上传本地媒体。VHS 的视频预览状态是 UI 元数据。
pub fn media_field(class: &str) -> Option<&'static str> {
    match class {
        "LoadVideo" => Some("file"),
        crate::vhs::LOAD | crate::vhs::FFMPEG => Some("video"),
        "LoadAudio" => Some("audio"),
        _ => None,
    }
}
pub fn input_name(n: &V) -> &str {
    if let Some(field) = media_field(text(&n["type"]))
        && n["widgets_values"].is_object()
    {
        text(&n["widgets_values"][field])
    } else {
        crate::mask::filename(n)
    }
}
pub fn media(base: &str, path: &Path, sub: Option<String>, original: V) -> Result<Event> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("无效文件名")?;
    // 流式上传已校验的临时副本，确保原文件在验证后被修改时不会上传不同内容。
    let (poster, source) = crate::media::read(name, std::fs::File::open(path)?)?;
    let info = source
        .media
        .context("当前文件是静态图片，请选择音视频文件")?;
    ensure!(
        if original["type"] == "LoadAudio" {
            info.has_audio()
        } else {
            info.video
        },
        "文件中没有节点所需的音视频流"
    );
    let actual = post(
        base,
        name,
        "application/octet-stream",
        std::fs::File::open(&source.path)?,
    )?;
    Ok(Event::Uploaded(sub, original, actual, poster, Some(source)))
}

pub fn send(base: &str, path: &Path, sub: Option<String>, original: V) -> Result<Event> {
    ensure!(
        std::fs::metadata(path)?.len() <= 64 << 20,
        "图片大于 64 MiB"
    );
    let bytes = std::fs::read(path)?;

    let name = path
        .file_name()
        .and_then(|x| x.to_str())
        .context("文件名无效")?;
    bytes_to_node(base, name, bytes, sub, original)
}

/// 统一由后端分配最终文件名。使用新 PNG 而非覆盖原图，撤销后仍可运行旧节点。
pub fn bytes_to_node(
    base: &str,
    name: &str,
    bytes: Vec<u8>,
    sub: Option<String>,
    original: V,
) -> Result<Event> {
    ensure!(bytes.len() <= 64 << 20, "PNG 大于 64 MiB，请导出到本地");
    let preview = backend::decode_scaled(&bytes, 1024)?.0;
    let mime = image::guess_format(&bytes)?.to_mime_type();
    let actual = post(base, name, mime, Cursor::new(bytes))?;
    Ok(Event::Uploaded(sub, original, actual, preview, None))
}
pub(crate) fn post(
    base: &str,
    name: &str,
    mime: &str,
    reader: impl Read + 'static,
) -> Result<String> {
    scoped_post(base, "", name, mime, reader)
}

/// 素材读取和复制必须使用同一账号。调用方仅传入已配置的后端地址，
/// 不使用历史任务中提供的网址，也不设置 overwrite。
pub(crate) fn scoped_post(
    base: &str,
    owner: &str,
    name: &str,
    mime: &str,
    reader: impl Read + 'static,
) -> Result<String> {
    ensure!(
        !name.contains(['"', '\r', '\n', '\\', '/']),
        "文件名包含不支持的字符"
    );
    let boundary = format!("bcui-{:032x}", rand::random::<u128>());
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
    );
    let end = format!("\r\n--{boundary}--\r\n");
    let body = Cursor::new(header).chain(reader).chain(Cursor::new(end));
    let desc: V =
        backend::media_request(backend::http().post(format!("{base}/upload/image")), owner)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .send(ureq::SendBody::from_owned_reader(body))?
            .body_mut()
            .read_json()?;
    let name = desc["name"].as_str().context("后端未返回文件名")?;
    ensure!(
        !name.trim().is_empty()
            && !name.contains(['/', '\\', '\0'])
            && (desc["type"].is_null() || desc["type"] == "input")
            && (desc["subfolder"].is_null() || desc["subfolder"].is_string()),
        "后端未返回有效输入文件"
    );
    let folder = text(&desc["subfolder"]);
    let actual = if folder.is_empty() {
        name.into()
    } else {
        format!("{folder}/{name}")
    };
    Ok(actual)
}

/// 统一处理文件选择、查看器复用和遮罩上传。旧图可能同时保存两套控件值，
/// 只改其中一份会在重新编译或重开时恢复旧文件名。连线和上传按钮占位值保留。
pub(crate) fn assign(node: &mut V, name: &str) {
    let field = media_field(text(&node["type"])).unwrap_or("image");
    let v = &mut node["widgets_values"];
    if v.is_object() {
        v[field] = V::from(name);
    } else if v.as_array().is_some_and(|a| !a.is_empty()) {
        v[0] = V::from(name);
    } else {
        *v = serde_json::json!([name]);
    }
    if node["widgets_values_named"].is_object() {
        node["widgets_values_named"][field] = V::from(name);
    }
    crate::vhs::reset_preview(node);
}

/// 从成功的上传回执或用户拖入的后端素材路径更新下拉选项。这样清预览或撤销重做后，
/// 按需读取仍能找到新文件。不能把工作流里未经服务确认的任意路径加入白名单。
pub(crate) fn remember_image(catalog: &mut V, name: &str) {
    remember_file(catalog, "LoadImage", name);
}

pub(crate) fn remember_file(catalog: &mut V, class: &str, name: &str) {
    let field = media_field(class).unwrap_or("image");
    let Some(meta) = catalog.get_mut(class) else {
        return;
    };
    let group = if meta["input"]["required"][field].is_null() {
        "optional"
    } else {
        "required"
    };
    let Some(spec) = meta
        .get_mut("input")
        .and_then(|v| v.get_mut(group))
        .and_then(|v| v.get_mut(field))
    else {
        return;
    };
    let options = if spec[0].is_array() {
        spec[0].as_array_mut()
    } else if spec[0] == "COMBO" && spec[1]["options"].is_array() {
        spec[1]["options"].as_array_mut()
    } else {
        None
    };
    if let Some(options) = options
        && !name.is_empty()
        && !options.iter().any(|v| v == name)
    {
        options.push(V::from(name));
    }
}

/// 已连接的工作流可复用后端列出的输入图片。限制为当前图的前八个文件，
/// 只读取目录中实际存在的名字，离线打开文件不泄露本地文件名或路径。
#[derive(Default)]
pub struct InputPreviews {
    pending: Option<mpsc::Receiver<(String, Result<egui::ColorImage>)>>,
    failed: HashSet<String>,
}
impl InputPreviews {
    pub fn poll(
        &mut self,
        ctx: &egui::Context,
        base: &str,
        g: &V,
        catalog: &V,
        gallery: &mut crate::gallery::Gallery,
    ) {
        let options = crate::prompt::options(crate::prompt::spec(&catalog["LoadImage"], "image"));
        if options.is_empty() {
            return;
        }
        if let Some(rx) = self.pending.take() {
            match rx.try_recv() {
                Ok((name, Ok(img))) => {
                    // 上传回执可能已放入带完整原件的预览，迟到的缩略图不能覆盖它。
                    if !gallery
                        .nodes
                        .contains_key(&crate::gallery::input_key(&name))
                    {
                        gallery.input(ctx, &name, img);
                    }
                }
                Ok((name, Err(_))) => {
                    self.failed.insert(name);
                }
                Err(mpsc::TryRecvError::Empty) => self.pending = Some(rx),
                Err(_) => {}
            }
        }
        if self.pending.is_none() {
            let next = crate::graph::list(&g["nodes"])
                .iter()
                .filter(|n| n["type"] == "LoadImage")
                .map(crate::mask::filename)
                .take(8)
                .find(|name| {
                    !name.is_empty()
                        && !self.failed.contains(*name)
                        && !gallery.nodes.contains_key(&crate::gallery::input_key(name))
                        && options.iter().any(|v| v == *name)
                });
            if let Some(name) = next {
                let base = base.to_owned();
                let name = name.to_owned();
                let (tx, rx) = mpsc::channel();
                self.pending = Some(rx);
                std::thread::spawn(move || {
                    let result = crate::mask::fetch(&base, &name).map(|img| {
                        let img = if img.width().max(img.height()) > 1024 {
                            image::DynamicImage::ImageRgba8(img)
                                .thumbnail(1024, 1024)
                                .into_rgba8()
                        } else {
                            img
                        };
                        egui::ColorImage::from_rgba_unmultiplied(
                            [img.width() as usize, img.height() as usize],
                            &img,
                        )
                    });
                    let _ = tx.send((name, result));
                });
            }
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_input_options_deduplicate_and_keep_catalog_shape() {
        use serde_json::json;
        for spec in [
            json!([["old.png"], {}]),
            json!(["COMBO",{"options":["old.png"]}]),
        ] {
            let mut c = json!({"LoadImage":{"input":{"required":{"image":spec}}}});
            for _ in 0..2 {
                remember_image(&mut c, "subfolder/actual.png");
            }
            let choices = crate::prompt::options(crate::prompt::spec(&c["LoadImage"], "image"));
            assert_eq!(choices, [json!("old.png"), json!("subfolder/actual.png")]);
        }
        let mut empty = V::Null;
        remember_image(&mut empty, "image.png");
        assert!(empty.is_null());
    }

    #[test]
    #[ignore = "需要显式指定隔离测试后端，上传一张临时 PNG"]
    fn local_upload() {
        let base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("上传测试.png");
        image::RgbImage::new(12, 14).save(&path).unwrap();
        let Event::Uploaded(_, _, name, img, _) = send(&base, &path, None, V::Null).unwrap() else {
            panic!()
        };
        assert!(name.starts_with("上传测试"));
        assert_eq!(img.resolution(), [12, 14]);
    }
}
