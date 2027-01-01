//! 从 ComfyUI SaveAudio 系列实际写入的头部读取图。FLAC、Opus、Vorbis 使用
//! 长度前缀的 Vorbis comments，MP3 使用 ID3v2 TXXX。不能在压缩数据、封面
//! 或普通文本字段中搜 JSON，否则媒体字节或提示词就有机会被误识别为工作流。
use super::{Embedded, NoGraph};
use anyhow::{Context, Result, ensure};
use std::io::{Read, Seek, SeekFrom};

const MAX_HEADER: usize = 64 << 20;
const MAX_ITEMS: usize = 65_536;

#[derive(Default)]
struct Tags {
    graph: Option<String>,
    prompt: Option<String>,
}

impl Tags {
    fn record(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        let slot = if key.eq_ignore_ascii_case(b"workflow") {
            &mut self.graph
        } else if key.eq_ignore_ascii_case(b"prompt") {
            &mut self.prompt
        } else {
            return Ok(());
        };
        ensure!(slot.is_none(), "音频包含重复的 workflow 或 prompt");
        *slot = Some(
            std::str::from_utf8(value)?
                .trim_end_matches('\0')
                .to_owned(),
        );
        Ok(())
    }

    fn finish(self) -> Result<Embedded<String>> {
        if let Some(graph) = self.graph {
            return Ok(Embedded::Workflow(graph));
        }
        self.prompt
            .map(Embedded::Prompt)
            .ok_or_else(|| NoGraph.into())
    }
}

fn take<'a>(data: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
    let (chunk, rest) = data.split_at_checked(count).context("音频元数据字段越界")?;
    *data = rest;
    Ok(chunk)
}

fn le32(data: &mut &[u8]) -> Result<usize> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into()?) as usize)
}

/// 注释表中的长度始终按小端读取，和外层 FLAC 块头的字节序不同。
fn comments(mut data: &[u8], tags: &mut Tags) -> Result<()> {
    let vendor = le32(&mut data)?;
    take(&mut data, vendor)?;
    let count = le32(&mut data)?;
    ensure!(count <= MAX_ITEMS, "音频注释条目过多");
    for _ in 0..count {
        let len = le32(&mut data)?;
        let field = take(&mut data, len)?;
        if let Some(at) = field.iter().position(|&b| b == b'=') {
            tags.record(&field[..at], &field[at + 1..])?;
        }
    }
    Ok(())
}

fn bytes<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b).context("音频元数据被截断")?;
    Ok(b)
}

/// 不把封面或波形读入内存。所有跳转都受真实文件长度及累计头部大小限制。
fn flac(mut input: impl Read + Seek, len: u64) -> Result<Embedded<String>> {
    let mut tags = Tags::default();
    let mut at = 4u64;
    for _ in 0..MAX_ITEMS {
        let [kind, a, b, c] = bytes(&mut input)?;
        let n = u32::from_be_bytes([0, a, b, c]) as usize;
        at += 4 + n as u64;
        ensure!(at <= len && at <= MAX_HEADER as u64, "FLAC 头部越界");
        if kind & 127 == 4 {
            let mut data = vec![0; n];
            input.read_exact(&mut data)?;
            comments(&data, &mut tags)?;
        } else {
            input.seek(SeekFrom::Start(at))?;
        }
        if kind & 128 != 0 {
            return tags.finish();
        }
    }
    anyhow::bail!("FLAC 块过多")
}

/// 只读首个逻辑音频流的识别包和注释包。长度为 255 的片段可能跨页，
/// 末尾恰为 255 的倍数也要等下一片（可能零字节）才算完整包。
fn ogg(mut input: impl Read) -> Result<Embedded<String>> {
    let mut serial = None;
    let mut packet = Vec::new();
    let mut prefix: Option<&[u8]> = None;
    let mut total = 0;
    for seq in 0..4096_u32 {
        let head = bytes::<27>(&mut input)?;
        ensure!(&head[..5] == b"OggS\0", "无效的 Ogg 页");
        let stream = u32::from_le_bytes(head[14..18].try_into()?);
        ensure!(
            stream == *serial.get_or_insert(stream)
                && seq == u32::from_le_bytes(head[18..22].try_into()?)
                && (head[5] & 1 == 0) == packet.is_empty(),
            "Ogg 页不连续"
        );
        let mut lengths = [0; 255];
        let count = head[26] as usize;
        input.read_exact(&mut lengths[..count])?;
        for &part in &lengths[..count] {
            let n = part as usize;
            total += n;
            ensure!(total <= MAX_HEADER, "Ogg 元数据超过 64 MiB");
            let old = packet.len();
            packet.resize(old + n, 0);
            input.read_exact(&mut packet[old..])?;
            if n == 255 {
                continue;
            }
            if let Some(marker) = prefix {
                let Some(data) = packet.strip_prefix(marker) else {
                    return Err(NoGraph.into());
                };
                let mut tags = Tags::default();
                comments(data, &mut tags)?;
                return tags.finish();
            }
            prefix = Some(if packet.starts_with(b"OpusHead") {
                b"OpusTags"
            } else if packet.starts_with(b"\x01vorbis") {
                b"\x03vorbis"
            } else {
                return Err(NoGraph.into());
            });
            packet.clear();
        }
        if head[5] & 4 != 0 {
            return Err(NoGraph.into());
        }
    }
    anyhow::bail!("Ogg 注释跨页过多")
}

fn syncsafe(raw: &[u8]) -> Result<usize> {
    ensure!(
        raw.len() == 4 && raw.iter().all(|&v| v < 128),
        "无效的 ID3 长度"
    );
    Ok(raw
        .iter()
        .fold(0usize, |acc, &b| (acc << 7) | usize::from(b)))
}

/// ID3v2.3 的帧长为大端整数，2.4 使用每字节七位。容器总长两者均为七位。
/// 只解析未压缩、未加密的 TXXX。不能把 APIC、歌词或标题当作自定义字段。
fn mp3(mut input: impl Read, len: u64) -> Result<Embedded<String>> {
    let header = bytes::<10>(&mut input)?;
    let version = header[3];
    if !matches!(version, 3 | 4) || header[5] & 0xc0 != 0 {
        return Err(NoGraph.into());
    }
    let n = syncsafe(&header[6..])?;
    ensure!(n <= MAX_HEADER && n as u64 + 10 <= len, "ID3 头部越界");
    let mut data = vec![0; n];
    input.read_exact(&mut data)?;
    let mut rest = data.as_slice();
    let mut tags = Tags::default();
    for _ in 0..MAX_ITEMS {
        if rest.is_empty() || rest[0] == 0 || rest.starts_with(b"3DI") {
            return tags.finish();
        }
        let frame = take(&mut rest, 10)?;
        let size = if version == 4 {
            syncsafe(&frame[4..8])?
        } else {
            u32::from_be_bytes(frame[4..8].try_into()?) as usize
        };
        let payload = take(&mut rest, size)?;
        if &frame[..4] != b"TXXX" || frame[9] != 0 || payload.is_empty() {
            continue;
        }
        let body = &payload[1..];
        match payload[0] {
            0 | 3 => {
                if let Some(i) = body.iter().position(|&b| b == 0) {
                    let key = &body[..i];
                    let value = &body[i + 1..];
                    if payload[0] == 0
                        && !value.is_ascii()
                        && (key.eq_ignore_ascii_case(b"workflow")
                            || key.eq_ignore_ascii_case(b"prompt"))
                    {
                        let value = value.iter().copied().map(char::from).collect::<String>();
                        tags.record(key, value.as_bytes())?;
                    } else {
                        tags.record(key, value)?
                    }
                }
            }
            1 | 2 => {
                // 2.3 常在说明和内容前各写一个 BOM。只对已识别的两个键解码长内容。
                let little = payload[0] == 1 && body.starts_with(&[255, 254]);
                let mut words = body.chunks_exact(2).map(|pair| {
                    if little {
                        u16::from_le_bytes([pair[0], pair[1]])
                    } else {
                        u16::from_be_bytes([pair[0], pair[1]])
                    }
                });
                let key: Vec<_> = words.by_ref().take_while(|&v| v != 0).take(10).collect();
                let key = String::from_utf16_lossy(&key);
                let key = key.trim_start_matches('\u{feff}');
                if key.eq_ignore_ascii_case("workflow") || key.eq_ignore_ascii_case("prompt") {
                    ensure!(body.len().is_multiple_of(2), "截断的 UTF-16 文本");
                    let value = String::from_utf16(&words.collect::<Vec<_>>())?;
                    tags.record(
                        key.as_bytes(),
                        value.trim_start_matches('\u{feff}').as_bytes(),
                    )?;
                }
            }
            _ => {}
        }
    }
    anyhow::bail!("ID3 帧过多")
}

/// 按魔数区分缓存原件，避免将普通 MP3 的 MPEG 帧误作 JSON。
pub(super) fn read(
    mut file: impl Read + Seek,
    len: u64,
    head: &[u8; 8],
) -> Result<Embedded<String>> {
    if head.starts_with(b"fLaC") {
        file.seek(SeekFrom::Start(4))?;
        flac(file, len)
    } else {
        file.rewind()?;
        if head.starts_with(b"OggS") {
            ogg(std::io::BufReader::new(file))
        } else if head.starts_with(b"ID3") {
            mp3(file, len)
        } else {
            Err(NoGraph.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn opus_comments_cross_pages_and_prefer_canvas() -> Result<()> {
        let mut packet = b"OpusTags".to_vec();
        packet.extend(0u32.to_le_bytes());
        packet.extend(3u32.to_le_bytes());
        for item in [
            "PROMPT=bad".into(),
            "comment=".to_owned() + &"x".repeat(256),
            "Workflow={\"nodes\":[]}".into(),
        ] {
            packet.extend((item.len() as u32).to_le_bytes());
            packet.extend(item.as_bytes());
        }
        let mut stream = Vec::new();
        for (seq, piece) in [b"OpusHead".as_slice(), &packet[..255], &packet[255..]]
            .iter()
            .enumerate()
        {
            let mut h = [0; 27];
            h[..4].copy_from_slice(b"OggS");
            h[5] = [2, 0, 1][seq];
            h[18] = seq as u8;
            h[26] = 1;
            stream.extend(h);
            stream.push(piece.len() as u8);
            stream.extend(*piece);
        }
        assert_eq!(ogg(&stream[..])?.parse()?["nodes"], serde_json::json!([]));
        stream[28 * 2 + 8 + 255 + 5] = 0;
        assert!(ogg(&stream[..]).is_err());
        Ok(())
    }

    #[test]
    fn mp3_utf16_txxx_ignores_other_frames() -> Result<()> {
        let mut payload = vec![1];
        payload.extend(
            "\u{feff}workflow\0\u{feff}画布\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let mut file = b"ID3\x03\0\0\0\0\0\0TXXX\0\0\0\0\0\0".to_vec();
        file[9] = (10 + payload.len()) as u8;
        file[17] = payload.len() as u8;
        file.extend(payload);
        let len = file.len() as u64;
        assert_eq!(mp3(&file[..], len)?, Embedded::Workflow("画布".into()));
        file[10..14].copy_from_slice(b"APIC");
        assert!(mp3(&file[..], len).unwrap_err().is::<NoGraph>());
        file[9] = 128;
        assert!(mp3(&file[..], len).is_err());
        Ok(())
    }

    #[test]
    fn flac_skip_picture_and_reject_bad_lengths() {
        let mut data = b"fLaC\x86\0\0\x0aWORKFLOW=x".to_vec();
        let parse = |bytes: &[u8]| read(Cursor::new(bytes), bytes.len() as u64, b"fLaC\0\0\0\0");
        assert!(parse(&data).unwrap_err().is::<NoGraph>());
        data[4] = 132;
        assert!(parse(&data).is_err());
        data.pop();
        assert!(!parse(&data).unwrap_err().is::<NoGraph>());
        let mut tags = Tags::default();
        tags.record(b"prompt", b"{}").unwrap();
        assert!(tags.record(b"PROMPT", b"{}").is_err());
    }
}
