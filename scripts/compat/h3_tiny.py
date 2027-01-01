"""用隔离 ComfyUI 的真实 MiniMaxH3Model 做 CPU 接口测试。

只用随机参数与合成潜变量，检查条件打包、联合前向和掩码。没有加载
训练权重、文本编码器、VAE 或导演节点，结果不能用于导演生产验收。
"""

import argparse
import os
from pathlib import Path
import sys
import tempfile

COMFY = Path(__file__).resolve().parents[2] / "target" / "comfy-test"
SOURCE = COMFY / "comfy" / "ldm" / "minimax" / "model.py"


def exercise(torch, h3):
    # 保留原版输入通道、文本维度、每头宽度和 RoPE 的旋转维度。
    # torch.nn 会初始化线性层及 RMSNorm，避免加载器常用的跳过初始化选项。
    torch.manual_seed(7301)
    model = h3.MiniMaxH3Model(
        hidden_size=128, num_layers=1, token_refiner_num_layers=1,
        num_attention_heads=1, attention_head_dim=128, ffn_hidden_size=256,
        time_embed_hidden_size=128, time_embed_dim=64,
        latents_dim=24, audio_latents_dim=32, text_dim=5120,
        device=torch.device("cpu"), dtype=torch.float32, operations=torch.nn,
    ).eval()
    # RoPE 的原地算子还会直接读取归一化层的参数标记。仅关闭梯度记录
    # 并不会修改 torch.nn.Parameter 的 requires_grad 属性。
    model.requires_grad_(False)
    # 原版保留了由检查点填入的空缓冲区。显式赋予确定的合成频率，
    # 防止未初始化的数值使前向偶发出现 NaN 或无法重现。
    model.rope.inv_freq.copy_(torch.logspace(0, -4, steps=16))
    params = sum(p.numel() for p in model.parameters())
    if params > 2_000_000 or any(p.device.type != "cpu" for p in model.parameters()):
        raise AssertionError("H3 测试模型超出 CPU 或参数预算")

    # 原版节点最短 5 个像素帧（24 fps）对应 2 个视频潜帧、8 步音频
    # （40 Hz）。64×64 画布经 16 倍下采样，视频每帧剩 4 个 2×2 补丁。
    video = torch.randn(1, 24, 2, 4, 4)
    audio = torch.randn(1, 32, 2, 8)
    text = torch.randn(1, 3, 5120)
    guide_v = torch.randn(1, 24, 1, 4, 4)
    guide_a = torch.randn(1, 32, 2, 3)
    timestep = torch.tensor([500.0])
    target = [("audio", 16), ("video", 8)]

    def forward(v, a, context=text, *, reference=False, masks=None):
        # 与 model_base.MiniMaxH3.extra_conds 一致，位置描述和实际条件行分开传。
        # 两项测试分别覆盖同时间轴锚点和独立音视频参考块的不同排列。
        payload = {
            "cond_video_latents": [v], "cond_audio_latents": [a], "seed": 413,
            "audio_scale": 12.0 / 3.0 if masks is None else 1.0,
        }
        if reference:
            payload["refs"] = [{
                "kind": "video_audio", "latent_t": 1, "latent_h": 4, "latent_w": 4,
                "ref_audio_t": 3, "latent": v, "audio_latent": a,
            }]
            conditions = [("ref_audio", 6), ("ref_img", 4)]
        else:
            payload["keyframes"] = [{"resolved_frame_index": 0, "latent": v, "audio_latent": a}]
            conditions = [("cond", 4), ("cond_audio", 6)]

        options = {}
        outputs = model(
            [video, audio], timestep, context, transformer_options=options,
            minimax_payload=payload, **(masks or {}),
        )
        layout = options["minimax_h3_layout"]
        segments = [(kind, end - start) for start, end, kind in layout.segments]
        if segments != [("text", 3)] + conditions + target:
            raise AssertionError(f"条件或目标片段的顺序、长度异常 {segments}")
        if layout.img_update.tolist() != [False] * 4 + [True] * 8:
            raise AssertionError("视频条件不能参与目标更新")
        if layout.audio_update.tolist() != [False] * 6 + [True] * 16:
            raise AssertionError("音频条件不能参与目标更新")
        for name, out, src in zip(("视频", "音频"), outputs, (video, audio), strict=True):
            if out.shape != src.shape or out.device != src.device or out.dtype != src.dtype:
                raise AssertionError(f"{name}输出异常 {out.shape} {out.device} {out.dtype}")
            if not torch.isfinite(out).all() or not out.count_nonzero():
                raise AssertionError(f"{name}输出含无效值或全零")
        return outputs

    # 对照同一批目标噪声。预计算文本和直接输入应等价，单独扰动每种
    # 条件必须影响两路预测，从而发现只保留段布局、丢失实际条件值的问题。
    baseline = forward(guide_v, guide_a)
    cached = forward(guide_v, guide_a, model.preprocess_text_embeds(text))
    torch.testing.assert_close(cached, baseline)
    for kind, changed in (
        ("视频", forward(-guide_v, guide_a)),
        ("音频", forward(guide_v, -guide_a)),
        ("文本", forward(guide_v, guide_a, -text)),
    ):
        for name, actual, original in zip(("视频", "音频"), changed, baseline, strict=True):
            if torch.allclose(actual, original):
                raise AssertionError(f"改变{kind}条件后，{name}预测没有变化")

    # 直接验证各流自身的速度。此处关闭采样器的音频比例变换，因为
    # 转回外层调度后，即使局部速度为零也可能含有非零的音频修正项。
    vm = torch.ones(1, 1, 2, 4, 4)
    am = torch.ones(1, 1, 2, 8)
    vm[:, :, 0] = 0
    am[:, :, 0, :3] = 0
    masked_v, masked_a = forward(guide_v, guide_a, reference=True, masks={
        "denoise_mask": vm, "audio_denoise_mask": am,
    })
    if masked_v[:, :, 0].count_nonzero() or masked_a[:, :, 0, :3].count_nonzero():
        raise AssertionError("受保护的视频帧或音频区间仍有非零速度")
    if not masked_a[:, :, 1, :3].count_nonzero():
        raise AssertionError("左声道的掩码错误影响了右声道")
    print(f"H3 tiny OK  cpu fp32  params={params}  video={tuple(video.shape)}  audio={tuple(audio.shape)}")
    print("仅通过随机参数的模型接口测试，未验证导演工作流或生成质量。")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="Windows 的 WMI 查询阻塞时使用 Python 后备查询")
    args = parser.parse_args()
    if not SOURCE.is_file():
        parser.error("隔离目录 target/comfy-test 缺少 MiniMax H3 模型实现")
    if os.name == "nt" and args.no_wmi:
        sys.modules["_wmi"] = None

    # 仅限本进程。导入 comfy.cli_args 前开启解析，否则 --cpu 会被忽略。
    sys.dont_write_bytecode = True
    os.environ.update(CUDA_VISIBLE_DEVICES="-1", HF_HUB_OFFLINE="1",
                      OMP_NUM_THREADS="1", MKL_NUM_THREADS="1")
    sys.path.insert(0, str(COMFY))
    with tempfile.TemporaryDirectory(prefix="better-cui-h3-tiny-") as work:
        sys.argv = [sys.argv[0], "--cpu", "--offline", "--disable-dynamic-vram",
                    "--use-pytorch-cross-attention", "--base-directory", work]
        import comfy.options
        comfy.options.enable_args_parsing()
        import torch
        torch.set_num_threads(1)
        torch.set_num_interop_threads(1)
        import comfy.model_management
        from comfy.ldm.minimax import model as h3

        if Path(h3.__file__).resolve() != SOURCE.resolve() or not comfy.model_management.cpu_mode():
            raise RuntimeError("请使用隔离的 ComfyUI 和 CPU 模式")
        with torch.inference_mode():
            exercise(torch, h3)


if __name__ == "__main__":
    main()
