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

/// 只信任以采样点为时基、零起点的 AAC-LC 声轨。浮点秒数或容器时长无法说明
/// 末帧有多少有效采样。其它时间轴沿用原封装器行为，不猜测偏移或帧长。
fn aac_samples(track: &Value) -> Option<u64> {
    let rate = track["sample_rate"].as_str()?.parse::<u32>().ok()?;
    let count = track["duration_ts"].as_u64()?;
    // 只在扣掉首包延迟后，解码数量与声明相差不足一包时裁尾。多段编辑列表、
    // HE-AAC 和时钟有断点的录音不能用同一个包长推算，避免截掉真实声音。
    let packets = track["nb_frames"].as_str()?.parse::<u64>().ok()?;
    let padding = packets
        .checked_sub(1)?
        .checked_mul(1024)?
        .checked_sub(count)?;
    (track["codec_name"] == "aac"
        && track["profile"] == "LC"
        && (1..1024).contains(&padding)
        && track["start_pts"] == 0
        && (8000..=192000).contains(&rate)
        && track["time_base"].as_str()? == format!("1/{rate}")
        && (1..=86400 * u64::from(rate)).contains(&count))
    .then_some(count)
}

/// 直接用视频轨道的整数刻度换算成音频采样数。ffprobe 的秒数字符串只保留
/// 六位小数，遇到半个采样点时可能先被舍到另一侧。仅在 PCM 和 FLAC 都能用
/// 原始采样时基时按点裁尾，避免 ComfyUI 导出的 FLAC 比同源 WAV 少一个点。
/// 其它格式可能有编解码延迟或重采样，仍交由原来的时间戳滤镜处理。
fn sample_clock_target(picture: &Value, sound: &Value, seconds: f64) -> Option<u64> {
    let rate = sound["sample_rate"].as_str()?.parse::<u32>().ok()?;
    let codec = sound["codec_name"].as_str()?;
    if !(codec == "flac" || codec.starts_with("pcm_"))
        || !matches!(
            rate,
            8000 | 11025
                | 12000
                | 16000
                | 22050
                | 24000
                | 32000
                | 44100
                | 48000
                | 64000
                | 88200
                | 96000
        )
        || !(sound["start_pts"].is_null() || sound["start_pts"] == 0)
        || sound["time_base"] != format!("1/{rate}")
    {
        return None;
    }
    let ticks = u128::from(picture["duration_ts"].as_u64()?);
    let (num, den) = picture["time_base"].as_str()?.split_once('/')?;
    let num = u128::from(num.parse::<u32>().ok()?);
    let den = u128::from(den.parse::<u32>().ok()?);
    // 三个因子最多 64 + 32 + 17 位。恰好居中时向上取整，避免经浮点秒数中转。
    let samples = (ticks * num * u128::from(rate) + den / 2).checked_div(den)?;
    let count = u64::try_from(samples).ok()?;
    // 不让矛盾的刻度触发任意长度的 apad。正常探测值和舍入结果最多差一个点。
    (count > 0 && (count as f64 - seconds * f64::from(rate)).abs() <= 1.).then_some(count)
}

fn inspect(path: &Path, stream: &str, mode: Job<'_>) -> Result<Value> {
    let mut cmd = tool("ffprobe");
    cmd.args([
        "-select_streams",
        stream,
        "-show_entries",
        "stream=codec_name,profile,nb_frames,duration,start_pts,time_base,duration_ts,sample_rate:format=duration",
        "-of",
        "json",
        "-i",
    ])
    .arg(path);
    let bytes = mode
        .capture(cmd, "ffprobe", 65536)
        .context("无法探测文件，请检查 FFmpeg 和 FFprobe")?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn timing(data: &Value) -> Result<(String, f64)> {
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
    let picture = inspect(video, "V:0", mode)?;
    let (codec, duration) = timing(&picture)?;
    let input = inspect(audio, "a:0", mode)?;
    let (_, sound) = timing(&input)?;
    let valid = aac_samples(&input["streams"][0]);
    let retained = if options.keep_original && picture["streams"][0]["start_pts"] == 0 {
        aac_samples(&inspect(video, "a:0", mode)?["streams"][0])
    } else {
        None
    };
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
    // AAC 末包解码后可能带填充。必须先去除尾端填充，再按用户要求补静音。
    // 例：32 kHz、39 帧、24 fps 有效 52000 点，完整 AAC 包解码会得到 52224 点。
    let mut filters = Vec::new();
    if let Some(samples) = valid {
        filters.push(format!("atrim=end_sample={samples}"));
    }
    if options.fit_audio {
        filters.push(
            if let Some(count) =
                sample_clock_target(&picture["streams"][0], &input["streams"][0], duration)
            {
                // 容器音轨可能有时间戳间隙。按累计解出的样本数截取会把间隙
                // 额外加在目标时长上。只在已核实的采样时基上指定截止 PTS。
                format!("apad,atrim=end_pts={count}")
            } else {
                format!("apad,atrim=duration={duration:.9}")
            },
        );
    }
    if !filters.is_empty() {
        cmd.args(["-filter:a:0", &filters.join(",")]);
    }
    if options.keep_original {
        cmd.args(["-map", "0:a:0?", "-c:a:1", "copy", "-disposition:a:1", "0"]);
    }
    if let Some(samples) = retained {
        // 流拷贝不能用 atrim。只缩短横跨有效尾端的包，不改 PTS、DTS 或压缩字节。
        let duration = format!(
            r"setts=duration=if(lt(PTS\,{samples})\,min(DURATION\,{samples}-PTS)\,DURATION)"
        );
        cmd.args(["-bsf:a:1", &duration]);
    }
    // 新音轨总是 AAC。即便输入是 WAV，MP4 编辑列表的默认毫秒时基也会
    // 舍入有效尾端（24 fps 的 37 帧在 48 kHz 下会少 32 点）。统一使用微秒
    // 时基，让导出片段再次作为剪辑素材时不会因容器舍入而积累接缝误差。
    cmd.args(["-movie_timescale", "1000000", "-f", "mp4"])
        .arg(&tmp);
    mode.capture(cmd, "ffmpeg", 1024)
        .context("合成失败，请核对原始码流是否能封装为 MP4")?;
    let (written, video_secs) = timing(&inspect(&tmp, "V:0", mode)?)?;
    let (aac, audio_secs) = timing(&inspect(&tmp, "a:0", mode)?)?;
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
    fn pcm_and_flac_fit_use_the_video_clock_at_half_samples() {
        let picture = serde_json::json!({"duration_ts":35, "time_base":"1/24"});
        let audio = serde_json::json!({"sample_rate":"44100", "time_base":"1/44100", "codec_name":"pcm_s16le"});
        assert_eq!(sample_clock_target(&picture, &audio, 1.458333), Some(64313));
        assert_eq!(sample_clock_target(&picture, &audio, 1.5), None);
        // 十分钟 30000/1001 fps 长片的终点是 26_560_033.5，先取微秒会下舍。
        let long = serde_json::json!({"duration_ts":18_050 * 1001, "time_base":"1/30000"});
        let mut flac = audio.clone();
        flac["codec_name"] = Value::from("flac");
        flac["start_pts"] = Value::from(0);
        assert_eq!(
            sample_clock_target(&long, &flac, 602.268333),
            Some(26_560_034)
        );
        flac["time_base"] = Value::from("1/1000");
        assert_eq!(sample_clock_target(&long, &flac, 602.268333), None);
        for clock in ["0/24", "1/0", "1/-24", "invalid"] {
            let other = serde_json::json!({"duration_ts":35, "time_base":clock});
            assert_eq!(sample_clock_target(&other, &audio, 1.458333), None);
        }
        for (key, value) in [
            ("start_pts", Value::from(1)),
            ("time_base", Value::from("1/1000")),
            ("codec_name", Value::from("aac")),
            ("sample_rate", Value::from("0")),
        ] {
            let mut other = audio.clone();
            other[key] = value;
            assert_eq!(sample_clock_target(&picture, &other, 1.458333), None);
        }
    }

    #[test]
    fn aac_trim_requires_unambiguous_stream_clock() {
        let track = serde_json::json!({"codec_name":"aac","profile":"LC","nb_frames":"52","start_pts":0,"sample_rate":"32000","time_base":"1/32000","duration_ts":52000});
        assert_eq!(aac_samples(&track), Some(52000));
        for (field, value) in [
            ("start_pts", Value::from(1024)),
            ("codec_name", Value::from("mp3")),
            ("profile", Value::from("HE-AAC")),
            ("nb_frames", Value::from("53")),
            ("nb_frames", Value::from("51")),
            ("nb_frames", Value::Null),
            ("time_base", Value::from("1/1000")),
            ("duration_ts", Value::from(0)),
            ("duration_ts", Value::Null),
        ] {
            let mut other = track.clone();
            other[field] = value;
            assert_eq!(aac_samples(&other), None);
        }
    }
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
