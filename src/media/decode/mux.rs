//! 本地合成只拷贝视频码流，新音频在 CPU 编码为 AAC。复用解码器的格式、协议、
//! 输入尺寸限制和子进程生命周期，不解释工作流里的路径，也不向后端上传素材。
use super::{FORMATS, Startup, tool};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default)]
pub(crate) struct Options {
    pub keep_original: bool,
    pub fit_audio: bool,
}

/// 普通导出有统一的截止时间。诊断版只从 CLI 进入，沿用逐进程的 30 秒
/// 计量上限。UI 的取消令牌只传递一个标志，无需在渲染线程持有进程锁。
#[derive(Clone, Copy)]
struct Job<'a> {
    measure: bool,
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl Job<'_> {
    fn check(self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "已取消混流");
        ensure!(Instant::now() < self.deadline, "混流超时");
        Ok(())
    }

    fn capture(self, cmd: Command, stage: &str, limit: usize) -> Result<Vec<u8>> {
        self.check()?;
        if self.measure {
            return Startup::Replay.capture(cmd, stage, limit);
        }
        let mut process = super::Pipe::spawn(cmd)?;
        let pipe = process.child.stdout.take().context("缺少混流输出管道")?;
        // 让进程归作用域闭包所有。取消时先析构 Pipe 终止生产者，随后才能
        // 等待读取线程，否则阻塞在 read 的线程会导致关闭窗口时死锁。
        std::thread::scope(move |scope| {
            let reader = scope.spawn(move || super::startup::bounded_output(pipe, limit));
            loop {
                self.check()?;
                if let Some(status) = process.child.try_wait()? {
                    let bytes = reader
                        .join()
                        .map_err(|_| anyhow::anyhow!("混流读取异常"))??;
                    ensure!(status.success(), "{stage} 处理失败");
                    return Ok(bytes);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    }
}

fn probe(path: &Path, stream: &str, mode: Job<'_>) -> Result<(String, f64)> {
    let mut cmd = tool("ffprobe");
    cmd.args([
        "-select_streams",
        stream,
        "-show_entries",
        "stream=codec_name,duration:format=duration",
        "-of",
        "json",
        "-i",
    ])
    .arg(path);
    let bytes = mode
        .capture(cmd, "ffprobe", 65536)
        .context("无法探测文件，请检查 FFmpeg 和 FFprobe")?;
    let data: Value = serde_json::from_slice(&bytes)?;
    let selected = &data["streams"][0];
    let codec = selected["codec_name"]
        .as_str()
        .context("缺少需要的媒体轨道")?;
    let duration = [selected, &data["format"]]
        .iter()
        .find_map(|s| s["duration"].as_str()?.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0. && *v <= 86400.)
        .context("无法确定轨道时长，或时长超过 24 小时")?;
    Ok((codec.into(), duration))
}

/// 在目标同目录创建临时子目录。所有检查都通过后才发布，最后一次
/// persist_noclobber 还会拦截编码期间由用户或另一窗口创建的同名目标。
pub(crate) fn write(
    video: &Path,
    audio: &Path,
    out: &Path,
    options: Options,
    measure: bool,
) -> Result<()> {
    write_with_cancel(video, audio, out, options, measure, &AtomicBool::new(false))
}

pub(crate) fn write_with_cancel(
    video: &Path,
    audio: &Path,
    out: &Path,
    options: Options,
    measure: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    let mode = Job {
        measure,
        cancel,
        deadline: Instant::now() + Duration::from_secs(1800),
    };
    mode.check()?;
    ensure!(
        video.is_file() && audio.is_file(),
        "请选择本地视频和音频文件"
    );
    ensure!(
        out.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
            && !out.try_exists()?,
        "请选择尚不存在的 MP4 文件，不能覆盖原片或现有文件"
    );
    ensure!(
        !crate::media::internal_only(),
        "当前设置禁止使用外部 FFmpeg 工具"
    );
    ensure!(
        !measure || cfg!(all(windows, feature = "metrics")),
        "子进程计量需要 Windows metrics 构建"
    );
    // 相对路径中的冒号或前导短横不能被解释为协议名或工具选项。
    let video = &std::path::absolute(video)?;
    let audio = &std::path::absolute(audio)?;
    let out = &std::path::absolute(out)?;
    let (codec, duration) = probe(video, "V:0", mode)?;
    let (_, sound) = probe(audio, "a:0", mode)?;
    ensure!(
        options.fit_audio || (duration - sound).abs() <= 0.100,
        "画面 {duration:.3} 秒，声音 {sound:.3} 秒。可选择按视频时长裁切或补静音"
    );
    // 不让 FFmpeg 用 -y 重新打开已关闭的占位文件。目录必须在目标卷，
    // 才能在最后一步独占发布，取消或探测失败时由 TempDir 清理。
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder
        .prefix(".better-mux-")
        .tempdir_in(out.parent().context("缺少输出目录")?)?;
    let tmp = dir.path().join("output.mp4");
    // 每个输入都必须单独指定白名单。只映射首个非封面视频和所选音轨，
    // 不把原工作流、章节、附件或定位信息带入导出文件。
    let mut cmd = tool("ffmpeg");
    cmd.args(["-nostdin", "-n", "-xerror", "-hwaccel", "none", "-i"])
        .arg(video)
        .args([
            "-protocol_whitelist",
            "file,pipe",
            "-format_whitelist",
            FORMATS,
            "-threads",
            "2",
            "-max_pixels",
            "33554432",
            "-hwaccel",
            "none",
            "-i",
        ])
        .arg(audio)
        .args([
            "-map",
            "0:V:0",
            "-map",
            "1:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-c:v",
            "copy",
            "-c:a:0",
            "aac",
            "-b:a:0",
            "192k",
            "-disposition:a:0",
            "default",
        ]);
    if options.fit_audio {
        cmd.args(["-filter:a:0", &format!("apad,atrim=duration={duration:.9}")]);
    }
    if options.keep_original {
        cmd.args(["-map", "0:a:0?", "-c:a:1", "copy", "-disposition:a:1", "0"]);
    }
    cmd.args(["-f", "mp4"]).arg(&tmp);
    mode.capture(cmd, "ffmpeg", 1024)
        .context("合成失败，请核对原始码流是否能封装为 MP4")?;
    let (written, video_secs) = probe(&tmp, "V:0", mode)?;
    let (aac, audio_secs) = probe(&tmp, "a:0", mode)?;
    ensure!(
        written == codec
            && aac == "aac"
            && (duration - video_secs).abs() <= 0.100
            && (duration - audio_secs).abs() <= 0.150,
        "写出后的轨道或时长不匹配，已撤销导出"
    );
    mode.check()?;
    tempfile::TempPath::try_from_path(tmp)?
        .persist_noclobber(out)
        .context("无法发布视频，请检查重名或目录权限")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mux_deadline_reaps_process_with_open_pipe() -> Result<()> {
        // 让子进程保持标准输出打开。如果错误地先 join 读线程，调用就会等待
        // 完整 10 秒而非约 300 毫秒。当前测试程序本身充当无外部依赖的子进程。
        const FLAG: &str = "BETTER_CUI_TEST_STALL_MUX";
        if std::env::var_os(FLAG).is_some() {
            std::thread::sleep(Duration::from_secs(10));
            return Ok(());
        }
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg("mux_deadline_reaps_process_with_open_pipe")
            .env(FLAG, "1")
            .stdout(std::process::Stdio::piped());
        let start = Instant::now();
        let job = Job {
            measure: false,
            cancel: &AtomicBool::new(false),
            deadline: start + Duration::from_millis(300),
        };
        let err = job.capture(cmd, "probe", 65536).unwrap_err();
        assert!(err.to_string().contains("超时"));
        assert!(start.elapsed() < Duration::from_secs(6));
        Ok(())
    }

    #[test]
    fn mux_stops_before_launch_on_cancel_or_timeout() {
        let cancel = AtomicBool::new(true);
        let job = Job {
            measure: false,
            cancel: &cancel,
            deadline: Instant::now() + Duration::from_secs(1),
        };
        assert!(
            job.capture(tool("ffprobe"), "probe", 100)
                .unwrap_err()
                .to_string()
                .contains("取消")
        );
        cancel.store(false, Ordering::Relaxed);
        let expired = Job {
            deadline: Instant::now(),
            ..job
        };
        assert!(expired.check().unwrap_err().to_string().contains("超时"));
    }
    #[test]
    fn local_mux_never_overwrites_existing_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("original.mp4");
        std::fs::write(&file, b"original")?;
        let err = write(&file, &file, &file, Options::default(), false).unwrap_err();
        assert!(err.to_string().contains("不能覆盖"));
        assert_eq!(std::fs::read(file)?, b"original");
        Ok(())
    }
}
