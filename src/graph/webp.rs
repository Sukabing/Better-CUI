//! WebP 的 RIFF/EXIF 只读路径。ComfyUI 用 Make，LoRA Manager 用
//! ImageDescription。两者都把画布 JSON 放进第一个 TIFF 目录的 ASCII 值中。
//! 不解码像素、不递归追踪任意 IFD，不从图像数据或提示词中搜索 JSON。
use super::{Embedded, NoGraph};
use anyhow::{Context, Result, ensure};

fn description(exif: &[u8]) -> Option<Embedded<&str>> {
    let data = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let le = match data.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let word = |s: &[u8]| -> Option<u16> {
        let v = s.get(..2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        })
    };
    let offset = |s: &[u8]| -> Option<usize> {
        let v = s.get(..4)?.try_into().ok()?;
        let n = if le {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        };
        Some(n as usize)
    };
    let dir = data.get(offset(&data[4..])?..)?;
    let entries = word(dir)? as usize;
    let mut prompt = None;
    for row in dir.get(2..2 + entries * 12)?.as_chunks::<12>().0 {
        // 核心节点从 010F 开始，按 extra_pnginfo 的键序逐项递减。
        let tag = word(row)?;
        if !(0x0100..=0x0110).contains(&tag) || word(&row[2..])? != 2 {
            continue;
        }
        let size = offset(&row[4..])?;
        // 不超过 4 字节的内联值不可能包含 workflow: 或 prompt:。
        if size <= 4 {
            continue;
        }
        let Some(bytes) = data.get(offset(&row[8..])?..).and_then(|b| b.get(..size)) else {
            continue;
        };
        if let Some((name, json)) = std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.split_once(':'))
        {
            let value = json.trim_end_matches('\0');
            if tag <= 0x010f && name.eq_ignore_ascii_case("workflow") {
                return Some(Embedded::Workflow(value));
            }
            // ComfyUI 的 Model 为 0x0110。Make 等其它标签即使写了
            // prompt 前缀也不作为执行图，避免误读相机数据。
            if tag == 0x0110 && name.eq_ignore_ascii_case("prompt") {
                prompt = Some(Embedded::Prompt(value));
            }
        }
    }
    prompt
}

/// 由 graph::read_data 校验 RIFF 和 WEBP 标识及文件总大小。块长不包括偶数字节填充。
pub(super) fn workflow(bytes: &[u8]) -> Result<Embedded<&str>> {
    let size = |b: &[u8]| u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
    let mut data = bytes[8..]
        .get(..size(bytes))
        .and_then(|b| b.get(4..))
        .context("WebP 文件长度异常")?;
    let mut prompt = None;
    while data.len() >= 8 {
        let len = size(data);
        ensure!(len <= data.len() - 8, "WebP 块被截断");
        if &data[..4] == b"EXIF"
            && let Some(doc) = description(&data[8..8 + len])
        {
            match doc {
                Embedded::Workflow(_) => return Ok(doc),
                Embedded::Prompt(_) => prompt = Some(doc),
            }
        }
        data = data.get(8 + len + len % 2..).context("WebP 缺少填充字节")?;
    }
    prompt.ok_or_else(|| NoGraph.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 两个 EXIF 块分别提供执行图和画布。先遇到 Model 不应提前结束查找。
    #[test]
    fn embedded_webp_model_tag_and_later_canvas() {
        let mut exif =
            b"II*\0\x08\0\0\0\x01\0\x10\x01\x02\0\x0a\0\0\0\x1a\0\0\0\0\0\0\0prompt:{}\0".to_vec();
        assert_eq!(description(&exif), Some(Embedded::Prompt("{}")));
        let mut riff = b"RIFF\0\0\0\0WEBP".to_vec();
        let mut add = |exif: &[u8]| {
            riff.extend(b"EXIF");
            riff.extend((exif.len() as u32).to_le_bytes());
            riff.extend(exif);
            let len = (riff.len() - 8) as u32;
            riff[4..8].copy_from_slice(&len.to_le_bytes());
            riff.clone()
        };
        assert_eq!(workflow(&add(&exif)).unwrap(), Embedded::Prompt("{}"));
        exif[10] = 0x0f;
        assert_eq!(description(&exif), None);
        exif[14] = 12;
        exif.truncate(26);
        exif.extend(b"workflow:{}\0");
        assert_eq!(workflow(&add(&exif)).unwrap(), Embedded::Workflow("{}"));
    }

    #[test]
    fn save_webp_offsets_and_padding() {
        let mut exif =
            b"Exif\0\0II*\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x0c\0\0\0\x1a\0\0\0\0\0\0\0workflow:{}\0"
                .to_vec();
        assert_eq!(description(&exif), Some(Embedded::Workflow("{}")));
        let mut riff = b"RIFF\0\0\0\0WEBPJUNK\x01\0\0\0a\0EXIF".to_vec();
        riff.extend((exif.len() as u32).to_le_bytes());
        riff.extend(&exif);
        let length = (riff.len() - 8) as u32;
        riff[4..8].copy_from_slice(&length.to_le_bytes());
        assert_eq!(workflow(&riff).unwrap(), Embedded::Workflow("{}"));
        for end in 12..riff.len() {
            assert!(workflow(&riff[..end]).is_err())
        }
        exif[24..28].fill(255);
        assert_eq!(description(&exif), None);
        riff[16..20].fill(255);
        assert!(workflow(&riff).is_err());
    }
}
