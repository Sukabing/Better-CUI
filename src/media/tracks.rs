//! 播放器以容器中只数音频流的顺序选轨。轨道 ID 和全部流的绝对索引都不能直接作选项。
use super::{Player, Ui};
use mp4::{Mp4Reader, Mp4Track, TrackType};
use std::io::{Read, Seek};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Tracks {
    pub count: usize,
    pub default: usize,
    /// 音轨结束点。MP4 按电影时间基计，兼容管道也可从容器时长取得尾音边界。
    pub end: f64,
}

pub(super) fn mp4_audio<R: Read + Seek>(reader: &Mp4Reader<R>) -> impl Iterator<Item = &Mp4Track> {
    reader
        .moov
        .traks
        .iter()
        .filter_map(|trak| reader.tracks().get(&trak.tkhd.track_id))
        .filter(|t| matches!(t.track_type(), Ok(TrackType::Audio)))
}

impl Tracks {
    pub const SINGLE: Self = Self {
        count: 1,
        default: 0,
        end: 0.,
    };

    /// 首个启用的轨道优先。老封装器可能将所有轨道都标记为未启用，此时回到第一轨。
    fn collect(input: impl Iterator<Item = (bool, f64)>) -> Self {
        let mut tracks = Self::default();
        let mut preferred = None;
        for (enabled, end) in input {
            if enabled {
                preferred.get_or_insert(tracks.count);
            }
            tracks.count += 1;
            if end > tracks.end && end <= 86400. {
                tracks.end = end;
            }
        }
        tracks.default = preferred.unwrap_or(0);
        tracks
    }

    pub fn mp4<R: Read + Seek>(reader: &Mp4Reader<R>) -> Self {
        Self::collect(mp4_audio(reader).map(|track| {
            let header = &track.trak.tkhd;
            (
                header.flags & 1 != 0,
                header.duration as f64 / f64::from(reader.timescale()),
            )
        }))
    }

    pub fn external(streams: &[serde_json::Value], video: bool) -> Self {
        // 独立音频的波形和首轨绑定，不提供会让波形与声音不一致的切换入口。
        let audio = streams.iter().filter(|s| s["codec_type"] == "audio");
        Self::collect(
            audio
                .take(if video { usize::MAX } else { 1 })
                .map(|s| (s["disposition"]["default"] == 1, 0.)),
        )
    }
}

impl Player {
    /// 保留画面队列和当前媒体位置。暂停或静音时只保存选择，绝不主动打开声卡。
    pub(super) fn select_track(&mut self, track: usize) {
        if track < self.info.tracks.count && track != self.track {
            self.track = track;
            self.reset_clock();
            self.error.clear();
        }
    }

    pub(super) fn track_choices(&mut self, ui: &mut Ui) {
        let tracks = self.info.tracks;
        if !self.info.video || tracks.count < 2 {
            return;
        }
        ui.separator();
        ui.label("视频音轨");
        egui::ScrollArea::vertical()
            .max_height(155.)
            .show(ui, |ui| {
                for index in 0..tracks.count {
                    let suffix = if index == tracks.default {
                        " · 默认"
                    } else {
                        ""
                    };
                    if ui
                        .selectable_label(
                            self.track == index,
                            format!("音轨 {}{suffix}", index + 1),
                        )
                        .clicked()
                    {
                        self.select_track(index);
                        ui.close();
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests;
