//! 本地混流只接收查看器缓存和显式选择的文件，不读取工作流里的路径或命令行。
use super::{INPUT_OPTIONS, Original, Pipe, input};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::{TempDir, TempPath};

const LIMIT: u64 = 1 << 30;
const PARTIAL: &str = "mux.tmp";
const VIDEO: &[&str] = &["mp4", "m4v", "mov", "mkv", "webm", "avi"];
const AUDIO: &[&str] = &["wav", "flac", "mp3", "m4a", "ogg", "opus", "aac"];

#[derive(Clone, Copy)]
pub(crate) enum Companion {
    Video,
    Audio,
}

impl Companion {
    pub fn for_source(source: &Original) -> Option<Self> {
        let info = source.media?;
        if info.video && VIDEO.contains(&source.extension) {
            Some(Self::Audio)
        } else if info.audio && !info.video && AUDIO.contains(&source.extension) {
            Some(Self::Video)
        } else {
            None
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Video => VIDEO,
            Self::Audio => AUDIO,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Container {
    Mp4,
    Mkv,
}

impl Container {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }
}

fn command(video: &Path, audio: &Path, output: &Path, format: Container) -> Command {
    let mut cmd = input(video, 0.);
    cmd.args(INPUT_OPTIONS)
        .args(["-hwaccel", "none", "-i"])
        .arg(audio)
        .args(["-xerror", "-abort_on", "empty_output+empty_output_stream"])
        // 大写 V 排除封面。仅取第一路画面和新音轨，不转存章节、字幕或工作流标签。
        .args(["-map", "0:V:0", "-map", "1:a:0"])
        .args([
            "-map_metadata",
            "-1",
            "-map_metadata:s",
            "-1",
            "-map_chapters",
            "-1",
        ])
        .args([
            "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2",
        ])
        // 补静音直至画面结束。长音频由 -shortest 截断，视频不经过帧率变换。
        .args(["-af", "apad", "-shortest", "-fs", &LIMIT.to_string()])
        .args([
            "-f",
            match format {
                Container::Mp4 => "mp4",
                Container::Mkv => "matroska",
            },
        ])
        // 在本次专用目录内新建，禁止 FFmpeg 覆写，最终路径不交给子进程。
        .arg("-n")
        .arg(output)
        .stdout(Stdio::null());
    cmd
}

pub(crate) struct Job {
    // 声明顺序即析构顺序。失败、取消和退出时先终止子进程，再释放输入与输出。
    process: Pipe,
    _source: Arc<Original>,
    temporary: TempDir,
    started: Instant,
    pub destination: PathBuf,
}

impl Job {
    pub fn start(
        source: Arc<Original>,
        other: &Path,
        destination: PathBuf,
        format: Container,
    ) -> Result<Self> {
        ensure!(!crate::media::internal_only(), "已禁用外部工具，无法混流");
        let kind = Companion::for_source(&source).context("请选择视频或纯音频")?;
        ensure!(
            destination
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(format.extension())),
            "请使用 .{} 扩展名",
            format.extension()
        );
        ensure!(!destination.try_exists()?, "文件已存在，请使用新文件名");
        ensure!(
            other.extension().is_some_and(|ext| kind
                .extensions()
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))),
            "不支持这种输入文件格式"
        );
        let other = std::path::absolute(other)?;
        let metadata = other.metadata().context("无法打开所选文件")?;
        ensure!(
            metadata.is_file() && (1..=LIMIT).contains(&metadata.len()),
            "所选媒体必须是非空文件，最大 1 GiB"
        );
        let (video, audio): (&Path, &Path) = match kind {
            Companion::Video => (&other, &source.path),
            Companion::Audio => (&source.path, &other),
        };
        let temporary = tempfile::tempdir_in(destination.parent().context("缺少输出目录")?)?;
        let output = temporary.path().join(PARTIAL);
        let process = Pipe::spawn(command(video, audio, &output, format))
            .context("无法启动混流，请检查 FFmpeg、BETTER_CUI_FFMPEG_DIR 或 PATH")?;
        Ok(Self {
            process,
            _source: source,
            temporary,
            started: Instant::now(),
            destination,
        })
    }

    /// 界面只轮询子进程。FFmpeg 达到 -fs 限制也可能返回成功，不能发布截断片段。
    pub fn poll(&mut self) -> Result<bool> {
        let Some(status) = self.process.child.try_wait()? else {
            ensure!(
                self.started.elapsed() < Duration::from_secs(3600),
                "混流超时"
            );
            return Ok(false);
        };
        ensure!(
            status.success(),
            "混流失败，请检查输入轨道、容器兼容性和磁盘空间"
        );
        let file = TempPath::try_from_path(self.temporary.path().join(PARTIAL))?;
        ensure!(
            (1..LIMIT).contains(&file.metadata()?.len()),
            "混流文件为空或达到 1 GiB 上限"
        );
        file.persist_noclobber(&self.destination)
            .context("无法保存混流文件，请选择可写目录和新文件名")?;
        Ok(true)
    }
}

#[test]
fn mux_limits_each_input_and_never_uses_a_shell() {
    let video = Path::new("原片 & 1.mp4");
    let audio = Path::new("-配音 %TEMP%.wav");
    let output = Path::new("out.tmp");
    let cmd = command(video, audio, output, Container::Mkv);
    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
    let mut inputs = args.split_inclusive(|&s| s == "-i");
    for part in [inputs.next().unwrap(), inputs.next().unwrap()] {
        assert!(
            part.windows(INPUT_OPTIONS.len())
                .any(|a| a == INPUT_OPTIONS)
        );
        assert!(part.ends_with(&["-hwaccel", "none", "-i"]));
    }
    let tail = inputs.next().unwrap();
    assert_eq!(tail.first(), Some(&"-配音 %TEMP%.wav"));
    assert!(tail.ends_with(&["-f", "matroska", "-n", "out.tmp"]));
    assert!(args.windows(2).any(|a| a == ["-i", "原片 & 1.mp4"]));
    assert!(args.windows(2).any(|a| a == ["-c:v", "copy"]));
}
