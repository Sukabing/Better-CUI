//! PNG 工作流与执行图共用顺序读取路径。让 png 库保留对块顺序、尺寸、
//! 关键块 CRC 和尾部文本的处理，应用层只选择要解析的文本。
use super::{DOCUMENT_LIMIT, Embedded, NoGraph, check_document_size};
use anyhow::{Result, ensure};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek},
};

pub(super) const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
const BUFFER_SIZE: usize = 256 << 10;

/// 从文件开头读取。若写入方在扫描过程中追加内容，IEND 后的数据不会
/// 进入解码器，因此还要检查同一打开句柄的最终长度，保留整份文档的上限。
pub(super) fn read(file: File, size: u64, keys: &[&str]) -> Result<Embedded<String>> {
    select(open(&file, size)?.info(), keys)
}

/// 历史验收同时核对两种入口，一次扫描后独立解析。外层结果属于执行图，
/// 内层保留画布错误，避免无效的 workflow 阻止恢复有效 prompt。
#[cfg(test)]
pub(crate) fn read_png_pair(path: &std::path::Path) -> Result<(super::V, Result<super::V>)> {
    let file = File::open(path)?;
    let reader = open(&file, file.metadata()?.len())?;
    let api = select(reader.info(), &["prompt"])?.parse()?;
    let doc = select(reader.info(), &["workflow", "prompt"]).and_then(Embedded::parse);
    Ok((api, doc))
}

fn open(file: &File, size: u64) -> Result<png::Reader<impl BufRead + Seek>> {
    let result = scan(file, size);
    check_document_size(file.metadata()?.len())?;
    result
}

fn scan(input: impl Read + Seek, size: u64) -> Result<png::Reader<impl BufRead + Seek>> {
    check_document_size(size)?;
    ensure!(size >= 8, "执行图来源需要 PNG 原图");
    // take 放在缓冲区下方，使预读也受限。显式打开执行图时要区分
    // 非 PNG 和损坏的 PNG，读完签名后只在缓冲区内回退。
    let capacity = BUFFER_SIZE.min(size as usize);
    let mut input = BufReader::with_capacity(capacity, input.take(DOCUMENT_LIMIT));
    let mut signature = [0; 8];
    input.read_exact(&mut signature)?;
    ensure!(signature == SIGNATURE, "执行图来源需要 PNG 原图");
    input.seek_relative(-8)?;
    let mut decoder = png::Decoder::new(input);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info()?;
    // finish 不解压图像，但仍需消费 IDAT 以校验 CRC。即使已有 prompt，
    // 也必须读到 IEND，避免遗漏像素流后面优先级更高的 workflow。
    reader.finish()?;
    Ok(reader)
}

/// tEXt、zTXt 按 Latin-1 读取，iTXt 按 UTF-8 读取。仅解压被选中的文本。
fn select(info: &png::Info<'_>, keys: &[&str]) -> Result<Embedded<String>> {
    for &name in keys {
        let data = if let Some(t) = info
            .uncompressed_latin1_text
            .iter()
            .find(|t| t.keyword == name)
        {
            t.text.clone()
        } else if let Some(t) = info.utf8_text.iter().find(|t| t.keyword == name) {
            t.get_text()?
        } else if let Some(t) = info
            .compressed_latin1_text
            .iter()
            .find(|t| t.keyword == name)
        {
            t.get_text()?
        } else {
            continue;
        };
        return Ok(if name == "workflow" {
            Embedded::Workflow(data)
        } else {
            Embedded::Prompt(data)
        });
    }
    Err(NoGraph.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{read_data, read_png_prompt};
    use std::io::Cursor;

    /// 关闭压缩以确保 IDAT 跨多个缓冲区。工作流放在图像之后，执行图在前。
    fn fixture(workflow: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1024, 1024);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::NoCompression);
        encoder.add_text_chunk(
            "prompt".to_owned(),
            r#"{"1":{"class_type":"Example","inputs":{}}}"#.to_owned(),
        )?;
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&vec![0; 1024 * 1024])?;
        writer.write_text_chunk(&png::text_metadata::ITXtChunk::new("workflow", workflow))?;
        writer.finish()?;
        Ok(bytes)
    }

    #[test]
    fn stops_after_iend_with_bounded_readahead() -> Result<()> {
        let mut bytes = fixture(r#"{"nodes":[]}"#)?;
        let end = bytes.len();
        assert!(end > 3 * BUFFER_SIZE);
        bytes.resize(end + 3 * BUFFER_SIZE, 0);
        let mut input = Cursor::new(bytes.as_slice());
        {
            let reader = scan(&mut input, bytes.len() as u64)?;
            let doc = select(reader.info(), &["workflow", "prompt"])?.parse()?;
            assert!(doc["nodes"].is_array());
        }
        assert!((end..end + BUFFER_SIZE).contains(&(input.position() as usize)));
        // IEND 后仍属该文件。文件大小越界时，不能因解码器提前结束而放行。
        input.rewind()?;
        assert!(scan(&mut input, DOCUMENT_LIMIT + 1).is_err());
        assert_eq!(input.position(), 0);
        Ok(())
    }

    #[test]
    fn rejects_damaged_idat_and_truncated_iend_despite_valid_prompt() -> Result<()> {
        let mut bytes = fixture(r#"{"nodes":[]}"#)?;
        let at = bytes.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
        let size = bytes.len() as u64;
        bytes[at] ^= 1;
        assert!(scan(Cursor::new(&bytes), size).is_err());
        bytes[at] ^= 1;
        bytes.pop();
        assert!(scan(Cursor::new(&bytes), size - 1).is_err());
        Ok(())
    }

    #[test]
    fn skips_bad_ancillary_crc_without_losing_other_text() -> Result<()> {
        let mut bytes = fixture(r#"{"nodes":[]}"#)?;
        let size = bytes.len();
        // 最后 12 字节是空的 IEND 块。只破坏前一个 iTXt 的 CRC，
        // 确保解码器丢弃这份画布，仍可读取有效的前置执行图。
        bytes[size - 13] ^= 1;
        let reader = scan(Cursor::new(bytes), size as u64)?;
        let selected = select(reader.info(), &["workflow", "prompt"])?;
        assert!(matches!(selected, Embedded::Prompt(_)));
        Ok(())
    }

    #[test]
    fn paired_scan_matches_both_file_entries_even_with_bad_workflow() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let path = file.path();
        for workflow in [r#"{"nodes":[]}"#, "{}"] {
            std::fs::write(path, fixture(workflow)?)?;
            let (api, doc) = read_png_pair(path)?;
            assert_eq!(api, read_png_prompt(path)?);
            assert_eq!(api["1"]["class_type"], "Example");
            assert_eq!(doc.is_err(), workflow == "{}");
            assert_eq!(doc.ok(), read_data(path).ok());
        }
        Ok(())
    }
}
