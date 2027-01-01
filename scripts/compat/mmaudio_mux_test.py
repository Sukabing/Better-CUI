"""本地 CPU 回归。只生成测试片和短脉冲，不加载服务、工作流、模型或任何用户素材。"""

from fractions import Fraction
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import torch


ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location(
    "mux_compat", ROOT / "integrations/better_cui_compat/mmaudio.py")
mma = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mma)


def ffmpeg(*args):
    return subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-n", *args])


def video_hash(path):
    # 比较压缩视频包，不让音轨或 MP4 容器元数据的变化掩盖意外转码。
    return ffmpeg("-i", path, "-map", "0:v:0", "-c:v", "copy", "-f", "hash", "-")


def streams(path):
    raw = subprocess.check_output(["ffprobe", "-v", "error", "-show_streams", "-of", "json", path])
    return json.loads(raw)["streams"]


def decode(path, track):
    raw = ffmpeg("-i", path, "-map", f"0:a:{track}", "-ar", "44100", "-ac", "2", "-f", "f32le", "-")
    return torch.frombuffer(bytearray(raw), dtype=torch.float32).reshape(-1, 2)


class Timeline(unittest.TestCase):
    def test_declarations(self):
        timeline = mma.NODE_CLASS_MAPPINGS["MMAudioTimelineSampler"]
        mux = mma.NODE_CLASS_MAPPINGS["MMAudioMuxToSource"]
        self.assertEqual(tuple(timeline.INPUT_TYPES()["required"]),
                         ("mmaudio_model", "feature_utils", "images", "fps", "timeline", "seed", "steps", "cfg"))
        self.assertEqual(tuple(mux.INPUT_TYPES()["required"]),
                         ("audio", "source_video", "output_name", "audio_bitrate"))
        self.assertEqual(len(timeline.INPUT_TYPES()["optional"]), 11)
        for cls in (timeline, mux):
            self.assertEqual(cls.CATEGORY, "Better-CUI/compat")
            self.assertTrue(all(p[1]["forceInput"] for p in cls.INPUT_TYPES()["optional"].values()))

    def test_missing_sampler(self):
        # 未注册推理插件时必须失败，禁止回退到占位声音。
        with patch.dict(sys.modules, {"nodes": SimpleNamespace(NODE_CLASS_MAPPINGS={})}):
            with self.assertRaisesRegex(RuntimeError, "MMAudioSampler"):
                mma.MMAudioTimelineSampler().sample(None, None, None, 25, "0-1: a", 0, 25, 4.5)

    def test_boundaries(self):
        # 整数帧均分，同时验证半帧舍入、跨行提示词和 CRLF。
        parts = mma._plan("0-8.02: a\r\nb\r\n\r\n# info\r\n8.02-10: c", 25, 250)
        self.assertEqual(parts, [(0, 100, "a\nb"), (100, 201, "a\nb"), (201, 250, "c")])
        for bad in ("", "0-1:", "0-2: a\n1-3: b", "1-2: a", "0-20: a", "0-0.01: a"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                mma._plan(bad, 25, 250)
        for rate in (0, .001, float("nan"), float("inf"), True):
            with self.assertRaises(ValueError):
                mma._plan("0-2: a", rate, 200)

    def test_frames(self):
        for rate in (12, 24, 25, 30, 50):
            batch = torch.arange(rate * 4)
            clip = mma._sync_frames(batch, rate, rate, rate * 3)
            self.assertEqual(len(clip), 50)
            self.assertEqual(clip[0], rate)
            self.assertLessEqual(rate * 3 - clip[-1], max(1, rate // 25 + 1))

    def test_absolute_samples(self):
        # 只测试 PCM 拼接函数。非整数帧率下，逐段四舍五入时长再累加会产生漂移。
        fps = 30000 / 1001
        parts = mma._plan("0-4: demo", fps, 120, split=1.2)
        clips = []
        for part in parts:
            size = round((part.end - part.start) * 44100 / fps) + 512
            wave = torch.zeros(1, 2, size)
            wave[0, 1, 0] = 1
            clips.append((part.start, part.end, part.end, {"waveform": wave, "sample_rate": 44100}))
        out = mma._assemble(parts, fps, clips, 0)["waveform"]
        self.assertEqual(out.shape, (1, 2, round(120 * 44100 / fps)))
        self.assertEqual(out[0, 1].nonzero().flatten().tolist(),
                         [round(p.start * 44100 / fps) for p in parts])
        clips[0][-1]["waveform"] = torch.zeros(1, 1, 500)
        with self.assertRaises(ValueError):
            mma._assemble(parts, fps, clips, 0)

    def test_context_overlap(self):
        parts = mma._plan("0-1: a\n1-2: b", 25, 50)
        clips = [(0, 35, 30, {"waveform": torch.ones(1, 1, 22400), "sample_rate": 16000}),
                 (20, 50, 50, {"waveform": torch.zeros(1, 1, 19200), "sample_rate": 16000})]
        out = mma._assemble(parts, 25, clips, .01)["waveform"][0, 0]
        self.assertEqual(len(out), 32000)
        self.assertEqual(out[0], 0)
        self.assertEqual(out[16000], 1)
        self.assertAlmostEqual(float(out[17600]), .5, places=3)
        self.assertEqual(out[19200], 0)

    def test_sync_roundoff(self):
        # 29/25*25 会得到 28.999…；即使批次完整，上游按 duration 截取时也会丢最后一帧。
        seen = []

        class Probe:
            FUNCTION = "run"
            RETURN_TYPES = ("AUDIO",)

            def run(self, images, duration, **kwargs):
                seen.append((len(images), int(duration * 25)))
                return ({"sample_rate": 16000, "waveform": torch.zeros(1, 1, round(duration * 16000))},)

        nodes = SimpleNamespace(NODE_CLASS_MAPPINGS={"MMAudioSampler": Probe},
                                before_node_execution=lambda: None)
        counts = [29, 57, 58, 113, 114, 115, 116]
        # 以整数除法作为独立基准，检查常用整数帧率下整个分块范围的取整方向。
        for fps in (12, 24, 25, 30, 48, 50, 60, 120):
            for n in range(1, 4097):
                self.assertEqual(int(mma._sync_duration(n, fps) * 25), n * 25 // fps, (n, fps))
        self.assertEqual(int(mma._sync_duration(29, 25.00001) * 25), 28)
        with patch.dict(sys.modules, {"nodes": nodes}):
            for n in counts:
                mma.MMAudioTimelineSampler().sample(
                    None, None, torch.zeros(n, 1, 1, 3), 25, f"0-{n / 25}: cue", 0, 1, 1.)
        self.assertEqual(seen, [(n, n) for n in counts])

    def test_minute_mux(self):
        # 仅复用 02 的时长、载入帧率和五段边界。手工列出预期分块，避免用被测函数自证。
        cues = (0, 12, 28, 42, 52, 60)
        bounds = (0, 6, 12, 20, 28, 35, 42, 47, 52, 60)
        labels = (0, 0, 1, 1, 2, 2, 3, 3, 4)
        fps, rate = 25, 44100
        timeline = "\n".join(f"{a}-{b}: cue{i}" for i, (a, b) in enumerate(zip(cues, cues[1:])))
        expected = torch.zeros(1, 2, rate * cues[-1])
        marks = []
        calls = []
        for i, start in enumerate(bounds[:-1]):
            # 左右声道各在块内不同位置插入一个脉冲，便于发现整块移动、错序或声道互换。
            offsets = (rate // 4 + i * 397, rate // 2 + i * 251)
            marks.append(offsets)
            for ch, offset in enumerate(offsets):
                expected[0, ch, start * rate + offset] = .9

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source.mp4"
            ffmpeg("-f", "lavfi", "-i", "testsrc2=size=64x48:rate=25:duration=60",
                   "-threads", "2", "-c:v", "mpeg4", source)
            raw = ffmpeg("-threads", "2", "-i", source, "-filter_threads", "1", "-vf", "scale=8:6",
                         "-pix_fmt", "rgb24", "-threads", "1", "-f", "rawvideo", "-")
            batch = torch.frombuffer(bytearray(raw), dtype=torch.uint8).reshape(-1, 6, 8, 3).float() / 255
            self.assertEqual(len(batch), fps * cues[-1])
            frames = [[a * fps, b * fps] for a, b in zip(bounds, bounds[1:])]

            case = self

            class Probe:
                FUNCTION = "run"
                RETURN_TYPES = ("AUDIO",)

                def run(self, images, duration, seed, prompt, **kwargs):
                    i = len(calls)
                    first, stop = frames[i]
                    case.assertTrue(torch.equal(images, batch[first:stop]))
                    case.assertEqual((seed, prompt), (42 + i, f"cue{labels[i]}"))
                    calls.append(round(duration * rate))
                    # 模拟模型按步长补齐，在尾部写入非零哨兵，任何漏裁都会破坏完整 PCM 相等性。
                    wave = torch.zeros(1, 2, calls[-1] + 512)
                    wave[..., -512:] = -.5
                    for ch, offset in enumerate(marks[i]):
                        wave[0, ch, offset] = .9
                    return ({"sample_rate": rate, "waveform": wave},)

            nodes = SimpleNamespace(NODE_CLASS_MAPPINGS={"MMAudioSampler": Probe},
                                    before_node_execution=lambda: None)
            with patch.dict(sys.modules, {"nodes": nodes}):
                audio, info = mma.MMAudioTimelineSampler().sample(None, None, batch, fps, timeline, 42, 1, 1.)
            self.assertEqual(calls, [(b - a) * rate for a, b in zip(bounds, bounds[1:])])
            self.assertEqual(json.loads(info), {"frames": frames, "fps": fps,
                                                "sample_rate": rate, "samples": expected.shape[-1]})
            self.assertTrue(torch.equal(audio["waveform"], expected))
            path, _ = mma._mux(audio, source.name, "result", "192k", False, root, root)
            self.assertEqual(video_hash(source), video_hash(path))
            video, sound = streams(path)
            self.assertEqual(int(video["nb_frames"]), len(batch))
            self.assertEqual((sound["codec_name"], int(sound["sample_rate"])), ("aac", rate))
            for stream in (video, sound):
                self.assertEqual(int(stream["start_pts"]), 0)
                self.assertEqual(int(stream["duration_ts"]) * Fraction(stream["time_base"]), cues[-1])

            # AAC 最后一帧允许解码器保留编码填充，轨道时长仍须精确，逐段核对解码后峰位。
            pcm = decode(path, 0)
            self.assertTrue(0 <= len(pcm) - expected.shape[-1] < 1024)
            for i, (start, stop) in enumerate(zip(bounds, bounds[1:])):
                peaks = pcm[start * rate:stop * rate].abs().argmax(dim=0)
                self.assertTrue((abs(peaks - torch.tensor(marks[i])) < 5).all(), (i, peaks))


class Mux(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.inputs, cls.outputs = Path(temp.name) / "input", Path(temp.name) / "output"
        cls.outputs.mkdir()
        cls.source = cls.inputs / "子目录" / "test clip.mp4"
        cls.source.parent.mkdir(parents=True)
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=96x64:rate=25:duration=1",
               "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo:d=1",
               "-c:v", "mpeg4", "-c:a", "aac", cls.source)
        cls.original = hashlib.sha256(cls.source.read_bytes()).digest()
        wave = torch.zeros(1, 2, 44100)
        wave[0, 0, 11025] = .9
        wave[0, 1, 33075] = .9
        cls.audio = {"waveform": wave, "sample_rate": 44100}

    def mux(self, **overrides):
        args = dict(audio=self.audio, source_video="子目录/test clip.mp4", output_name="测试",
                    audio_bitrate="192k", keep_original_audio=False, inputs=self.inputs, outputs=self.outputs)
        return Path(mma._mux(**(args | overrides))[0])

    def tearDown(self):
        self.assertEqual(hashlib.sha256(self.source.read_bytes()).digest(), self.original)
        self.assertFalse(list(self.outputs.glob(".mmaudio-*")))

    def test_fractional_duration(self):
        # 37 帧、24 fps 的 48 kHz 音轨有 74000 点。毫秒时基会截去 32 点。
        src = self.inputs / "fractional.mp4"
        ffmpeg("-f", "lavfi", "-i", "color=s=64x64:r=24", "-frames:v", "37",
               "-c:v", "libx264", "-threads", "1", src)
        audio = {"waveform": torch.zeros(1, 1, 74000), "sample_rate": 48000}
        path = self.mux(source_video=src.name, audio=audio)
        self.assertEqual(video_hash(src), video_hash(path))
        sound, = json.loads(subprocess.check_output([
            "ffprobe", "-v", "error", "-select_streams", "a", "-show_streams", "-of", "json", path
        ], timeout=30))["streams"]
        self.assertEqual((sound["time_base"], sound["start_pts"], sound["duration_ts"]),
                         ("1/48000", 0, 74000))

    def test_tracks(self):
        before = video_hash(self.source)
        for keep in (False, True):
            path = self.mux(keep_original_audio=keep)
            self.assertEqual(video_hash(path), before)
            self.assertEqual(path.parent, self.outputs)
            channels = streams(path)
            self.assertEqual(len(channels), 2 + keep)
            self.assertEqual(channels[0]["nb_frames"], "25")
            self.assertEqual(channels[1]["codec_name"], "aac")
            self.assertEqual(channels[1]["disposition"]["default"], 1)
            peaks = decode(path, 0).abs().argmax(dim=0)
            self.assertTrue((abs(peaks - torch.tensor([11025, 33075])) < 5).all())
            if keep:
                self.assertEqual(channels[2]["disposition"]["default"], 0)
                self.assertEqual(decode(path, 1).abs().max(), 0)

    def test_history_preview(self):
        # 下游路径与 UI 文件描述分开。实际调用节点并核对成片，防止绝对路径进入预览字段。
        folders = SimpleNamespace(get_input_directory=lambda: self.inputs,
                                  get_output_directory=lambda: self.outputs)
        with patch.dict(sys.modules, {"folder_paths": folders}):
            node = mma.MMAudioMuxToSource()
            self.assertTrue(node.OUTPUT_NODE)
            result = node.mux(self.audio, "子目录/test clip.mp4", "preview", "192k")
        path = Path(result["result"][0])
        self.assertEqual(path.parent, self.outputs)
        self.assertTrue(path.is_file())
        self.assertEqual(result["ui"], {"gifs": [{
            "filename": path.name, "subfolder": "", "type": "output", "format": "video/mp4",
        }]})

    def test_h264_preview(self):
        # 原夹具使用 MPEG-4 Part 2。另测 H.264，确认仍会提供 VHS 的具体格式。
        source = self.inputs / "avc.mp4"
        ffmpeg("-i", self.source, "-an", "-c:v", "libx264", source)
        folders = SimpleNamespace(get_input_directory=lambda: self.inputs,
                                  get_output_directory=lambda: self.outputs)
        with patch.dict(sys.modules, {"folder_paths": folders}):
            result = mma.MMAudioMuxToSource().mux(self.audio, source.name, "avc", "192k")
        self.assertEqual(result["ui"]["gifs"][0]["format"], "video/h264-mp4")
        self.assertEqual(video_hash(Path(result["result"][0])), video_hash(source))

    def test_no_original_audio(self):
        silent = self.inputs / "video.mp4"
        ffmpeg("-i", self.source, "-map", "0:v:0", "-c:v", "copy", silent)
        out = self.mux(source_video=silent.name, keep_original_audio=True)
        self.assertEqual(len(streams(out)), 2)

    def test_replaced_source(self):
        # 保持输入文件名不变，确认缓存失效声明和新旧视频流都正确。
        target = self.inputs / "replace.mp4"
        target.write_bytes(self.source.read_bytes())
        first = self.mux(source_video=target.name)
        target.unlink()
        ffmpeg("-f", "lavfi", "-i", "color=blue:size=96x64:rate=25:duration=1",
               "-c:v", "mpeg4", target)
        self.assertTrue(math.isnan(mma.MMAudioMuxToSource.IS_CHANGED(source_video=target.name)))
        second = self.mux(source_video=target.name)
        self.assertNotEqual(first, second)
        self.assertEqual(video_hash(target), video_hash(second))
        self.assertNotEqual(video_hash(first), video_hash(second))

    def test_collision(self):
        with patch.object(mma.uuid, "uuid4") as identity:
            identity.return_value.hex = "fixed"
            target = self.mux(output_name="out.mp4")
            before = target.read_bytes()
            with self.assertRaises(FileExistsError):
                self.mux(output_name="out.mp4", keep_original_audio=True)
            self.assertEqual(target.read_bytes(), before)

    def test_reject(self):
        bad = self.inputs / "invalid.mp4"
        bad.write_bytes(b"#EXTM3U\n")
        before = set(self.outputs.iterdir())
        for key, values in {
            "source_video": ["../test.mp4", r"C:\bad.mp4", r"\\host\test.mp4", "http://bad", bad.name],
            "output_name": ["../bad.mp4", "x:y", "NUL", "", ".", r"x\bad"],
            "audio_bitrate": ["0k", "320k -y", "320k\n", "999k"],
            "keep_original_audio": [1, "false"],
            "audio": [None, self.audio | {"sample_rate": 0},
                      *[self.audio | {"waveform": w} for w in
                        (torch.zeros(1, 1, 700), torch.zeros(2, 1, 44100),
                         torch.zeros(1, 3, 44100), torch.full((1, 1, 44100), float("nan")))]],
        }.items():
            for value in values:
                with self.subTest(key=key), self.assertRaises((ValueError, RuntimeError)):
                    self.mux(**{key: value})
        self.assertEqual(set(self.outputs.iterdir()), before)


if __name__ == "__main__":
    unittest.main(verbosity=2)
