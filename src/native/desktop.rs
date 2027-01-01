//! Windows 诊断版专用。只回读本进程合成预览窗口的客户区，绝不读取桌面 DC、
//! 其他窗口或保存图像。验证 GDI 提交结果，无法测量显示器扫描输出或 DWM 的显存。
use super::{App, RawInput, keymap_probe};
use anyhow::{Context as _, Result, ensure};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Graphics::Gdi::*,
    Storage::Xps::{PW_CLIENTONLY, PrintWindow},
    UI::WindowsAndMessaging::{GetForegroundWindow, PW_RENDERFULLCONTENT},
};
use winit::{
    dpi::PhysicalSize,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

pub(super) const SAMPLES: usize = 6;
const RGB: u32 = 0x00ff_ffff;

#[derive(Default)]
pub(super) struct Probe {
    keymap: Option<keymap_probe::Replay>,
    settings: Option<keymap_probe::Settings>,
    checked: usize,
    pixels: usize,
    mesh_frames: usize,
    ordinary: Intervals,
    readback: Intervals,
}

/// 分开保留抽检和普通帧的统计，同时保留 Timing 报告中的所有原始间隔。
#[derive(Default)]
struct Intervals {
    count: usize,
    slow: usize,
    max_us: u64,
}
impl Intervals {
    fn record(&mut self, gap_us: u64) {
        self.count += 1;
        self.slow += usize::from(gap_us > 16_670);
        self.max_us = self.max_us.max(gap_us);
    }
    fn report(&self, name: &str) {
        println!(
            "{name}_intervals={} over_16_67_ms={} max_ms={:.3}",
            self.count,
            self.slow,
            self.max_us as f64 / 1000.
        );
    }
}

impl Probe {
    /// 只在可见的内置预览探针中启用，正常窗口和普通显存测量不接受测试键位。
    pub(super) fn visible() -> Self {
        let mode = std::env::var("BETTER_CUI_KEYMAP_PROBE").ok();
        Self {
            keymap: (mode.as_deref() == Some("1")).then(keymap_probe::Replay::default),
            settings: (mode.as_deref() == Some("settings")).then(keymap_probe::Settings::default),
            ..Self::default()
        }
    }

    pub(super) fn input(
        &mut self,
        ctx: &egui::Context,
        seconds: f32,
        app: &mut App,
        raw: &mut RawInput,
    ) -> Result<()> {
        if let Some(replay) = &mut self.settings {
            replay.input(ctx, self.checked, seconds, app, raw)?;
        }
        if let Some(replay) = &mut self.keymap {
            replay.input(self.checked, seconds, app, raw)?;
        }
        Ok(())
    }

    /// 快捷键回放的每个抽检点必须发生在正确的面板状态且按键已松开之后。
    /// 仍需同一帧有合成预览网格，不能用上一帧图像代替本次窗口提交。
    pub(super) fn sample(
        &mut self,
        seconds: f32,
        app: &App,
        pixels: &[u32],
    ) -> Result<Option<Vec<u32>>> {
        let count = app.preview_probe.as_ref().map_or(0, |(_, count)| *count);
        if let Some(replay) = &self.settings
            && !replay.ready(self.checked, app)?
        {
            self.mesh_frames = count;
            return Ok(None);
        }
        if let Some(replay) = &self.keymap
            && !replay.ready(self.checked, app.shortcut_panel_open())?
        {
            self.mesh_frames = count;
            return Ok(None);
        }
        let sample = self.before(seconds, count, pixels);
        if sample.is_some()
            && let Some(replay) = &self.settings
        {
            replay.check_disk(self.checked)?;
        }
        Ok(sample)
    }

    /// 用网格计数的增量确认这一帧确实包含指定预览。仅抽检时复制提交前的
    /// softbuffer，present 会消费缓冲区，回读时不能再借用其底层指针。
    pub(super) fn before(
        &mut self,
        seconds: f32,
        mesh_frames: usize,
        pixels: &[u32],
    ) -> Option<Vec<u32>> {
        let visible = mesh_frames > self.mesh_frames;
        self.mesh_frames = mesh_frames;
        (visible && self.checked < SAMPLES && seconds >= (1 + 2 * self.checked) as f32)
            .then(|| pixels.to_vec())
    }

    pub(super) fn presented(
        &mut self,
        window: &Window,
        size: PhysicalSize<u32>,
        expected: &[u32],
    ) -> Result<()> {
        ensure!(
            window.inner_size() == size
                && window.is_visible() == Some(true)
                && window.is_minimized() == Some(false),
            "回读时窗口已隐藏、最小化或改变尺寸"
        );
        let handle = window.window_handle()?;
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            anyhow::bail!("当前窗口不支持 Win32 客户区回读");
        };
        let hwnd = raw.hwnd.get() as _;
        let width = i32::try_from(size.width)?;
        let height = i32::try_from(size.height)?;
        ensure!(
            width > 0
                && height > 0
                && (width as usize).checked_mul(height as usize) == Some(expected.len())
                && expected.len() <= isize::MAX as usize / 4,
            "无效的客户区大小"
        );
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 顶行在前，32 位 BGRX 每行天然按 4 字节对齐。
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: 句柄借自同一 UI 线程的活窗口。内存 DC 和 DIB 仅在同步
        // PrintWindow 期间绑定，释放时先销毁私有 DC 以解除选择，再删除位图。
        unsafe {
            ensure!(GetForegroundWindow() != hwnd, "回读窗口已获得前台焦点");
            let mut target = Target {
                dc: CreateCompatibleDC(null_mut()),
                bitmap: null_mut(),
            };
            ensure!(!target.dc.is_null(), "无法创建回读 DC");
            let mut bits = null_mut();
            target.bitmap =
                CreateDIBSection(target.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            ensure!(
                !target.bitmap.is_null() && !bits.is_null(),
                "无法创建回读位图"
            );
            // 先写入相反的 RGB，避免 API 未覆盖的像素碰巧与预期黑色相同。
            for (index, &src) in expected.iter().enumerate() {
                // 不假设新分配的位图已初始化，先逐像素写入再建立只读切片。
                bits.cast::<u32>().add(index).write(src ^ RGB);
            }
            ensure!(
                !SelectObject(target.dc, target.bitmap).is_null(),
                "无法绑定回读位图"
            );
            // softbuffer 在本线程用 BitBlt 提交，PrintWindow 可能由另一个线程
            // 处理。先检查提交端的 GDI 批次，再单独同步回读端。只影响抽检帧，
            // 不额外提交窗口，也不在像素不符时重试或跳过该帧。
            ensure!(GdiFlush() != 0, "提交端 GDI 同步失败");
            ensure!(
                PrintWindow(hwnd, target.dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0
                    && GdiFlush() != 0,
                "Windows 客户区回读失败"
            );
            // 位图存储长度由上述宽高检查保证，GDI 完成所有写入后再创建只读切片。
            let actual = std::slice::from_raw_parts(bits.cast::<u32>(), expected.len());
            compare(expected, actual, size.width as usize).with_context(|| {
                format!(
                    "客户区第 {}/{} 次抽检，尺寸 {}×{}",
                    self.checked + 1,
                    SAMPLES,
                    width,
                    height
                )
            })?;
        }
        self.checked += 1;
        self.pixels += expected.len();
        Ok(())
    }

    pub(super) fn interval(&mut self, readback: bool, gap_us: u64) {
        if readback {
            self.readback.record(gap_us);
        } else {
            self.ordinary.record(gap_us);
        }
    }

    pub(super) fn verify(&self) -> Result<()> {
        ensure!(
            self.checked == SAMPLES && self.readback.count == SAMPLES && self.ordinary.count > 0,
            "客户区回读或帧间隔样本不足"
        );
        self.ordinary.report("ordinary");
        self.readback.report("readback");
        if let Some(replay) = &self.settings {
            replay.verify()?;
        }
        if let Some(replay) = &self.keymap {
            replay.verify()?;
        }
        println!(
            "client_rgb_exact={} pixels={} foreground_samples=0",
            self.checked, self.pixels
        );
        Ok(())
    }
}

/// 32 位 BI_RGB 的最高字节由系统保留，不参与颜色比较。任意 RGB 位变化都
/// 使整轮失败。日志只报告首个坐标和数量，避免输出内容。
fn compare(expected: &[u32], actual: &[u32], width: usize) -> Result<()> {
    ensure!(
        width != 0
            && !expected.is_empty()
            && expected.len() == actual.len()
            && expected.len().is_multiple_of(width),
        "回读帧尺寸不匹配"
    );
    let mut differences = expected
        .iter()
        .zip(actual)
        .enumerate()
        .filter(|(_, (a, b))| (*a ^ *b) & RGB != 0);
    if let Some((index, _)) = differences.next() {
        // 仅报告合成图的首个差异和反色哨兵计数。哨兵重合也可能是颜色
        // 碰巧相反，因此不能据此将差异豁免或直接归因为未覆盖。
        let inverted = expected
            .iter()
            .zip(actual)
            .filter(|(a, b)| (**a ^ **b) & RGB == RGB)
            .count();
        anyhow::bail!(
            "客户区 RGB 差异 {} 像素，首处 ({},{}) 期望 {:06x} 实测 {:06x}，反色重合 {inverted}",
            1 + differences.count(),
            index % width,
            index / width,
            expected[index] & RGB,
            actual[index] & RGB
        );
    }
    Ok(())
}

struct Target {
    dc: HDC,
    bitmap: HBITMAP,
}
impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: 不接管默认位图。即使中途失败也只释放本次调用成功创建的资源。
        unsafe {
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_rgb_rejects_one_bit_in_every_channel_and_truncated_rows() {
        let frame = [0, 0x123456, 0xabcdef, 4];
        compare(&frame, &[0xff000000, 0x123456, 0xabcdef, 4], 2).unwrap();
        for bit in 0..24 {
            let mut changed = frame;
            changed[3] ^= 1 << bit;
            assert!(compare(&frame, &changed, 2).is_err());
        }
        let report = compare(&frame, &[0, 0x123456, 0x12543210, 0xff000004], 2)
            .unwrap_err()
            .to_string();
        assert!(report.contains("差异 1 像素，首处 (0,1) 期望 abcdef 实测 543210，反色重合 1"));
        assert!(compare(&frame, &frame[..3], 2).is_err());
        assert!(compare(&frame, &frame, 3).is_err());
        assert!(compare(&[], &[], 0).is_err());
    }

    #[test]
    fn desktop_intervals_preserve_slow_frames_in_both_groups() {
        let mut probe = Probe::default();
        probe.interval(false, 16_670);
        probe.interval(true, 25_000);
        probe.interval(false, 16_671);
        assert_eq!(
            (
                probe.ordinary.count,
                probe.ordinary.slow,
                probe.ordinary.max_us
            ),
            (2, 1, 16_671)
        );
        assert_eq!(
            (
                probe.readback.count,
                probe.readback.slow,
                probe.readback.max_us
            ),
            (1, 1, 25_000)
        );
    }

    #[test]
    fn desktop_probe_requires_current_preview_and_all_samples() {
        let mut probe = Probe::default();
        assert!(probe.before(0.5, 1, &[1]).is_none());
        assert!(probe.before(1., 1, &[2]).is_none());
        assert_eq!(probe.before(1.1, 2, &[3]), Some(vec![3]));
        probe.checked = 1;
        assert!(probe.before(2.9, 3, &[4]).is_none());
        assert!(probe.verify().is_err());
        probe.checked = SAMPLES;
        assert!(probe.before(11.8, 4, &[5]).is_none());
    }
}
