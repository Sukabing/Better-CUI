# 十分钟 FLAC 混流验收

[本地混流](compat-copies.md)选中按画面时长补齐或裁尾时，FLAC 和同采样率 WAV 现在使用相同的整数换算。这个修复适用于起点为零或未声明起点、时基为每采样点一刻度、无需重采样的常见采样率。遇到时基缺失、时间信息冲突或需要重采样的音轨，仍用时长滤镜。

## 复测方法

在仓库根目录运行，使用包含 libx264、AAC 和 FLAC 的 FFmpeg、ffprobe，以及 Python 3.10 或更新版本。脚本只创建临时色卡、测试脉冲和成片，自动清理。无需后端或模型。

```powershell
cargo build --release --locked
python -B -s -X utf8 scripts/compat/long_mux.py --exe target/release/Better-CUI.exe
python -B -s -X utf8 scripts/compat/local_mux.py --exe target/release/Better-CUI.exe
python -B -s -X utf8 scripts/compat/mux_sync.py --exe target/release/Better-CUI.exe
```

[长片脚本](../scripts/compat/long_mux.py)生成 160×96、30000/1001 fps 的 18,050 帧 H.264 片段。画面总时长为 18,068,050 / 30,000 秒，约 10 分 2.268 秒。44.1 kHz 音频的截止点落在 26,560,033.5 个采样点，按最近整数、半点向上取 26,560,034。原先读取六位小数的秒数 602.268333 再换算，在交接版 [ab8ab6f](https://github.com/Sukabing/Better-CUI/commit/ab8ab6f2113c73cf81020de2c6569c7d08d18dd5) 上实际只得到 26,560,033 点。50 帧短片也从 73,574 点降为 73,573 点。改用视频轨道的整数时长后两例都恢复了目标长度。

## 2027 年 1 月 2 日实测

Windows x64，FFmpeg 8.1.1。本轮本地验证程序的 SHA-256 为 `DA91E5F917B4887101D37C8D29FC51F5C9DEFC771E27F375F51E903BC5C1E631`。以长一秒和短一秒的 FLAC 分别执行 `--mux --keep-original-audio --fit-audio`。下表每一对数字依次对应新默认音轨与保留原声，采样率分别为 44.1 和 48 kHz。

| 输入处理 | 有效采样点 | 解码脉冲数 | 最大偏移（采样点） |
| --- | --- | --- | --- |
| 裁尾一秒 | 26,560,034 / 28,908,880 | 13 / 11 | 0 / 0 |
| 补静音一秒 | 26,560,034 / 28,908,880 | 12 / 11 | 0 / 0 |

两次输出的所有显示时间戳逐帧匹配，解码命中全部 12 个闪帧。视频和原声的压缩负载 SHA-256 均与源文件一致。各轨从零开始，按轨道有效时长核对末点，允许解码器返回不足一整包的 AAC 填充。新音轨最后一个有效脉冲距输入 FLAC 或画面中较早的终点约 3 毫秒。裁尾时额外的越界脉冲消失，补静音时跳过边界后的两包再检查，其余有效区采样全为零。

[基础混流脚本](../scripts/compat/local_mux.py)与[短片及 1,500 帧对照](../scripts/compat/mux_sync.py)也通过，覆盖保留原声、拒绝覆盖、WAV 与 AAC 尾点、带时间戳间隙的 PCM 和 24 fps 双轨脉冲。以上验证针对本地导出文件。实体声卡、暂停恢复及设备切换另见[设备测试](device-output.md)，生产权重和[后端混流节点](mmaudio-mux.md)需要单独验收。
