//! 固定三档倍速。正常播放直接交付解码块；其余两档在后台做波形相似性
//! 重叠相加（WSOLA）。声卡和视频时钟都以“实际消费的输出帧数”换算媒体时间。
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Speed {
    Half,
    #[default]
    Normal,
    Double,
}

impl Speed {
    pub(super) fn factor(self) -> f64 {
        match self {
            Self::Half => 0.5,
            Self::Normal => 1.,
            Self::Double => 2.,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Half => "0.5×",
            Self::Normal => "1×",
            Self::Double => "2×",
        }
    }

    /// 队列随播放会话一起销毁。关闭、暂停和切换倍速都会丢弃接收端，旧线程
    /// 不再能向新会话写入。设备回调不做搜索、分配或阻塞式读取。
    pub(super) fn stream(
        self,
        input: Receiver<Vec<u8>>,
        rate: u32,
        channels: u16,
    ) -> Receiver<Vec<u8>> {
        if self == Self::Normal {
            return input;
        }
        let (tx, rx) = mpsc::sync_channel(4);
        std::thread::spawn(move || {
            let mut audio = Stretch::new(self, rate, channels);
            for block in input {
                if !block.len().is_multiple_of(audio.channels * 4) {
                    return;
                }
                let first = audio.data.len();
                audio.data.extend(
                    block
                        .chunks_exact(4)
                        .map(|v| f32::from_le_bytes(v.try_into().unwrap())),
                );
                audio.scan_attacks(first);
                while let Some(chunk) = audio.next(false) {
                    if tx.send(chunk).is_err() {
                        return;
                    }
                }
            }
            audio.finish_attack();
            while let Some(chunk) = audio.next(true) {
                if tx.send(chunk).is_err() {
                    break;
                }
            }
        });
        rx
    }
}

struct Stretch {
    speed: Speed,
    channels: usize,
    // 单位为帧。每个窗长为两步，前半段与上一窗后半段交叉淡化。
    hop: usize,
    stride: usize,
    data: Vec<f32>,
    tail: Vec<f32>,
    base: usize,
    written: usize,
    active: Option<(usize, usize)>,
    attacks: VecDeque<(usize, Vec<f32>)>,
}

impl Stretch {
    fn new(speed: Speed, rate: u32, channels: u16) -> Self {
        Self {
            speed,
            channels: channels as usize,
            hop: (rate as usize / 100).max(1) * 2,
            stride: (rate as usize / 8000).max(1),
            data: vec![],
            tail: vec![],
            base: 0,
            written: 0,
            active: None,
            attacks: VecDeque::new(),
        }
    }

    /// 以累计输出位置计算下一窗口的理想起点。局部相位匹配产生的平移不能
    /// 累加到时间轴上，否则长片的音轨会逐渐漂移。
    fn target(&self) -> usize {
        match self.speed {
            Speed::Half => self.written / 2,
            Speed::Double => self.written * 2,
            Speed::Normal => self.written,
        }
    }

    /// 脉冲经过重叠窗会被复制，落在两个窗的零权重交界处又可能消失。
    /// 只提取低于约 -54 dB 的间隔隔开的短事件。时间戳跨解码块连续，
    /// 事件按原始采样率播放一次，多个声道不分别裁切。连续声音仍走 WSOLA。
    fn scan_attacks(&mut self, first: usize) {
        let gap = (self.hop / 4).max(1);
        for index in (first..self.data.len()).step_by(self.channels) {
            let frame = self.base + index / self.channels;
            if self.active.is_some_and(|(_, last)| frame > last + gap) {
                self.finish_attack();
            }
            if self.data[index..index + self.channels]
                .iter()
                .any(|x| x.abs() > 0.002)
            {
                self.active.get_or_insert((frame, frame)).1 = frame;
            }
        }
    }

    fn finish_attack(&mut self) {
        let Some((first, last)) = self.active.take() else {
            return;
        };
        let len = last + 1 - first;
        let end = self.base + self.data.len() / self.channels;
        // 不把整条极短素材当作脉冲，以免破坏其持续时间。
        if len > self.hop / 4 || len * 2 >= end {
            return;
        }
        let (at, keep) = match self.speed {
            Speed::Half => (first * 2, len),
            Speed::Double => {
                // 原速复制末次事件时，起点减半而波形长度不变。原片末尾的静音
                // 可能容不下后半段，优先向前借空白，不能越过上一事件或已输出的块。
                let limit = end.div_ceil(2);
                let available_from = self.attacks.back().map_or(self.written, |(at, wave)| {
                    self.written.max(*at + wave.len() / self.channels)
                });
                let start = (first / 2).min(limit - len).max(available_from);
                (start, len.min(limit.saturating_sub(start)))
            }
            Speed::Normal => (first, len),
        };
        let begin = (first - self.base) * self.channels;
        let samples = &mut self.data[begin..begin + len * self.channels];
        if keep == len {
            self.attacks.push_back((at, samples.to_vec()));
        } else if keep > 0 {
            // 两个紧邻的短事件刚好挤在片尾时，剩余空间可能放不下第二个。
            // 每组只保留绝对峰值所在的完整声道帧，兼顾最强瞬态及声道相位。
            let mut compact = Vec::with_capacity(keep * self.channels);
            for i in 0..keep {
                let left = i * len / keep * self.channels;
                let right = (i + 1) * len / keep * self.channels;
                let peak = samples[left..right]
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
                    .unwrap()
                    .0
                    / self.channels;
                let frame = left + peak * self.channels;
                compact.extend_from_slice(&samples[frame..frame + self.channels]);
            }
            self.attacks.push_back((at, compact));
        }
        samples.fill(0.);
    }

    fn next(&mut self, eof: bool) -> Option<Vec<u8>> {
        let ch = self.channels;
        let hop = self.hop;
        let end = self.base + self.data.len() / ch;
        let target = self.target();
        if target >= end || (!eof && end < target + 3 * hop) {
            return None;
        }
        let length = match self.speed {
            Speed::Half => 2 * end,
            Speed::Double => end.div_ceil(2),
            Speed::Normal => end,
        };
        let count = hop.min(length - self.written);
        let center = target - self.base;
        let right = end - self.base;
        // 尾窗向前收至仍能提供完整输出的位置。只有整条输入短于一步时
        // 才需要第二次使用这个短片段，始终按完整的多声道帧复制。
        let offset = self.align(center).min(right.saturating_sub(count));
        let mut bytes = Vec::with_capacity(count * ch * 4);
        for i in 0..count {
            let blend = (i + 1) as f32 / hop as f32;
            for c in 0..ch {
                let at = i * ch + c;
                let new = self.data[((offset + i) % right) * ch + c];
                let value = self
                    .tail
                    .get(at)
                    .map_or(new, |&prev| prev + (new - prev) * blend);
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        // 单次事件允许跨越输出块。分段复制维持原始波形及相位关系。
        while let Some((at, samples)) = self.attacks.front() {
            if *at >= self.written + count {
                break;
            }
            let from = self.written.saturating_sub(*at) * ch;
            let dst = at.saturating_sub(self.written) * ch;
            let n = (samples.len() - from).min(count * ch - dst);
            for (chunk, sample) in bytes[dst * 4..]
                .chunks_exact_mut(4)
                .zip(&samples[from..from + n])
            {
                chunk.copy_from_slice(&sample.to_le_bytes());
            }
            if from + n < samples.len() {
                break;
            }
            self.attacks.pop_front();
        }
        self.tail.clear();
        self.tail.extend_from_slice(
            &self.data[(offset + hop).min(right) * ch..(offset + 2 * hop).min(right) * ch],
        );
        self.written += count;
        let discard = self.target().saturating_sub(hop / 2).min(end);
        self.data.drain(..(discard - self.base) * ch);
        self.base = discard;
        Some(bytes)
    }

    /// 在理想位置两侧约 10 ms 的范围内做归一化相关搜索。选择上一窗能量
    /// 最高的声道来定位，所有声道共用一个偏移，防止左右相位错开或反相抵消。
    fn align(&self, center: usize) -> usize {
        let ch = self.channels;
        let len = self.tail.len() / ch;
        let frames = self.data.len() / ch;
        if len < self.hop / 2 || frames < len {
            return center;
        }
        let start = center.saturating_sub(self.hop / 2);
        let end = (center + self.hop / 2).min(frames - len);
        if end <= start {
            return center;
        }
        let mut energy = 1e-10;
        let mut channel = None;
        for c in 0..ch {
            let e: f32 = (0..len)
                .step_by(self.stride)
                .map(|i| self.tail[i * ch + c].powi(2))
                .sum();
            if e > energy {
                energy = e;
                channel = Some(c);
            }
        }
        let Some(c) = channel else { return center };
        let mut best = center;
        let mut score = f32::NEG_INFINITY;
        let evaluate = |at: usize, best: &mut usize, score: &mut f32| {
            let (mut dot, mut power) = (0., 0.);
            for i in (0..len).step_by(self.stride) {
                let v = self.data[(at + i) * ch + c];
                dot += self.tail[i * ch + c] * v;
                power += v * v;
            }
            // 多个周期都匹配时优先靠近目标位置。静音不应用极小的分母放大噪声。
            let corr = dot / (energy * power).sqrt().max(1e-10);
            let value = corr - 0.05 * at.abs_diff(center) as f32 / self.hop as f32;
            if value > *score {
                *best = at;
                *score = value;
            }
        };
        for i in (start..=end).step_by(self.stride) {
            evaluate(i, &mut best, &mut score);
        }
        let coarse = best;
        for i in coarse.saturating_sub(self.stride).max(start)..=(coarse + self.stride).min(end) {
            evaluate(i, &mut best, &mut score);
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 故意把解码块、窗口、瞬态和尾块错开。所有样本均为反相立体声。
    fn render(speed: Speed, input: &[f32], rate: u32, block: usize) -> Vec<f32> {
        let (tx, rx) = mpsc::channel();
        for frames in input.chunks(block) {
            tx.send(
                frames
                    .iter()
                    .flat_map(|&x| [x, -x])
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            )
            .unwrap();
        }
        drop(tx);
        let mut output = vec![];
        for bytes in speed.stream(rx, rate, 2) {
            assert!(bytes.len().is_multiple_of(8));
            for pair in bytes.chunks_exact(8) {
                let l = f32::from_le_bytes(pair[..4].try_into().unwrap());
                let r = f32::from_le_bytes(pair[4..].try_into().unwrap());
                assert!(l.is_finite() && l == -r);
                output.push(l);
            }
        }
        assert_eq!(
            output.len(),
            (input.len() as f64 / speed.factor()).ceil() as usize
        );
        output
    }

    #[test]
    fn speed_short_tails_and_silence() {
        for speed in [Speed::Half, Speed::Normal, Speed::Double] {
            for n in [
                0, 1, 2, 127, 240, 479, 480, 481, 959, 960, 961, 1920, 2881, 48001,
            ] {
                let input: Vec<_> = (0..n)
                    .map(|i| if i % 2 == 0 { 0.25 } else { -0.25 })
                    .collect();
                let wave = render(speed, &input, 48000, 127);
                if speed == Speed::Normal {
                    assert_eq!(wave, input);
                }
                if n > 0 {
                    assert!(wave.last().unwrap().abs() > 0.2, "{speed:?} {n}");
                }
                if n == 480 && speed == Speed::Half {
                    assert_eq!(wave, input.repeat(2));
                }
            }
            assert!(
                render(speed, &[0.; 4097], 44100, 113)
                    .iter()
                    .all(|&x| x == 0.)
            );
        }
    }

    #[test]
    fn speed_preserves_pitch_phase_and_length() {
        for rate in [44100, 48000] {
            for frequency in [220., 440., 997.] {
                let input: Vec<_> = (0..rate * 2 + 1)
                    .map(|i| {
                        (std::f64::consts::TAU * frequency * f64::from(i) / f64::from(rate)).sin()
                            as f32
                    })
                    .collect();
                for speed in [Speed::Half, Speed::Double] {
                    let wave = render(speed, &input, rate, 1024);
                    let cycles = wave.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count();
                    let hz = cycles as f64 * f64::from(rate) / wave.len() as f64;
                    let rms = (wave.iter().map(|x| x * x).sum::<f32>() / wave.len() as f32).sqrt();
                    assert!(
                        (hz - frequency).abs() < 2.1 && rms > 0.65,
                        "{rate} {speed:?} hz={hz} rms={rms}"
                    );
                }
            }
        }
    }

    #[test]
    fn speed_impulses_once_even_at_window_and_packet_edges() {
        let spikes = [
            0, 960, 3880, 9860, 12000, 14400, 19199, 22080, 28320, 39999, 47000, 47999,
        ];
        let mut input = vec![0.; 48000];
        for i in spikes {
            input[i] = 0.8;
        }
        for speed in [Speed::Half, Speed::Double] {
            let wave = render(speed, &input, 48000, 127);
            assert_eq!(wave, render(speed, &input, 48000, 1024));
            let peaks: Vec<_> = wave
                .iter()
                .enumerate()
                .filter_map(|(i, &x)| (x != 0.).then_some((i, x)))
                .collect();
            assert_eq!(
                peaks,
                spikes.map(|i| ((i as f64 / speed.factor()) as usize, 0.8))
            );
        }
    }

    #[test]
    fn speed_double_preserves_tail_attack_across_output_blocks() {
        // 4803 帧压到 2402 帧时，末次事件会越过输入包边界。1925 帧压到 963
        // 帧时还会跨越输出窗口边界。两种长度都必须保留左右声道的整个短事件。
        let attack = [0.1, -0.2, 0.3, -0.4, 0.5, -0.6, 0.7, -0.8, 0.9, -1.];
        for n in [1925_usize, 4803, 9600, 9601] {
            for trailing in [0, 3, 10, 31] {
                let mut input = vec![0.; n];
                let first = n - trailing - attack.len();
                input[first..first + attack.len()].copy_from_slice(&attack);
                let mut want = vec![0.; n.div_ceil(2)];
                let start = (first / 2).min(want.len() - attack.len());
                want[start..start + attack.len()].copy_from_slice(&attack);
                for block in [127, 480, 1024] {
                    assert_eq!(render(Speed::Double, &input, 48000, block), want);
                }
            }
        }
    }

    #[test]
    fn speed_double_keeps_adjacent_tail_attacks_distinct() {
        // 两个 5 ms 事件只隔 5 ms，后一段没有足够的静音可借。
        let mut input = vec![0.; 9600];
        input[8880..9120].fill(0.75);
        input[9360..].fill(-0.25);
        input[9599] = -1.;
        for block in [127, 1024] {
            let out = render(Speed::Double, &input, 48000, block);
            assert_eq!(&out[4440..4680], &[0.75; 240]);
            assert_eq!(&out[4680..4799], &[-0.25; 119]);
            assert_eq!(out[4799], -1.);
        }
    }
}
