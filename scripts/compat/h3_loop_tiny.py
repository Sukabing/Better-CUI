"""CPU 隔离复测。用固定版本的 H3 Loop 和单层随机 MiniMax H3 联合预测检查回卷。

不加载检查点、导演节点或 VAE，不向后端提交任务。只验证潜空间输入与输出，
不能据此判断实际生成质量、完整采样器或生产工作流是否通过。
"""
import argparse
import hashlib
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from h3_tiny import COMFY, SOURCE
from stage_loop import DEST, DIGEST


def check_source():
    """stage_loop 在原版文件后追加校准节点注册。校验原版部分并排除未知附加代码。"""
    suffix = (b"\n\nfrom .loop_fixture import Probe, Refs, Trace\n"
              b"NODE_CLASS_MAPPINGS.update(BCUI_LoopProbe=Probe, BCUI_LoopRefs=Refs, BCUI_LoopTrace=Trace)\n")
    src = (DEST / "__init__.py").read_bytes()
    adapter = Path(__file__).with_name("loop_fixture.py").read_bytes()
    if (not src.endswith(suffix) or hashlib.sha256(src[:-len(suffix)]).hexdigest() != DIGEST
            or (DEST / "loop_fixture.py").read_bytes().replace(b"\r\n", b"\n") != adapter.replace(b"\r\n", b"\n")):
        raise RuntimeError("本地 Loop 插件与 stage_loop.py 的固定版本不一致")


def exercise(torch, h3, plugin):
    # 延用 h3_tiny 的输入宽度和确定性初始化，保留实际的多模态注意力与输出头。
    torch.manual_seed(7301)
    model = h3.MiniMaxH3Model(
        hidden_size=128, num_layers=1, token_refiner_num_layers=1,
        num_attention_heads=1, attention_head_dim=128, ffn_hidden_size=256,
        time_embed_hidden_size=128, time_embed_dim=64,
        latents_dim=24, audio_latents_dim=32, text_dim=5120,
        device=torch.device("cpu"), dtype=torch.float32, operations=torch.nn,
    ).eval().requires_grad_(False)
    model.rope.inv_freq.copy_(torch.logspace(0, -4, steps=16))
    # 39 帧对应两个完整的 17 帧片段和 5 帧尾段。音频在 40 Hz 上分别
    # 取整，整圈有 57 步，半圈和单侧填充均为 28 步，不能直接对半切片。
    video = torch.randn(1, 24, 12, 4, 4)
    audio = torch.randn(1, 32, 2, 65)
    text = torch.randn(1, 3, 5120)
    guide = torch.randn(1, 24, 1, 4, 4)
    payload = {"keyframes": [{"resolved_frame_index": 3, "latent": guide}],
               "cond_video_latents": [guide], "seed": 81}
    noise_swap = torch.randn_like(video) - video
    predictions = []

    def predict(pair, timestep, context, options, minimax_payload):
        # 在真正的 DiT 入口验证中心片段、旋转和锚点，再让原版模型构建位置表。
        # 仅填充区应加入新噪声。预期值按绝对时间计算，不调用插件的回卷工具。
        shift = len(predictions)
        v, a = pair
        if tuple(v.shape) != (1, 24, 22, 4, 4) or tuple(a.shape) != (1, 32, 2, 121):
            raise AssertionError("填充后的潜变量长度或通道不符")
        vi = (torch.arange(22) - 5 - 5 * shift) % 10
        ai = (torch.arange(121) - 28 - 28 * shift) % 57
        correction = noise_swap.index_select(2, vi)
        correction[:, :, 5:15] = 0
        torch.testing.assert_close(v, video.index_select(2, vi) + correction * 0.5)
        torch.testing.assert_close(a, audio.index_select(-1, ai))
        if minimax_payload["keyframes"][0]["resolved_frame_index"] != 20 + shift * 17:
            raise AssertionError("关键帧未随视角及填充偏移")
        out = model(pair, timestep, context, transformer_options=options, minimax_payload=minimax_payload)
        if options["minimax_h3_layout"].signature != (3, 22, 4, 4, 121):
            raise AssertionError("联合注意力未按新时间轴打包")
        for stream, source in zip(out, pair, strict=True):
            if (stream.shape != source.shape or stream.device.type != "cpu"
                    or not stream.isfinite().all() or not stream.count_nonzero()):
                raise AssertionError("联合预测的输出无效")
        predictions.append((out[0][:, :, 5:15].roll(-5 * shift, 2),
                            out[1][..., 28:85].roll(-28 * shift, -1)))
        return out

    def run(views):
        predictions.clear()
        opts = {"minimax_h3_loop_pad_clips": 1, "minimax_h3_loop_views": views,
                "minimax_h3_loop_noise_swap": noise_swap, "sigmas": torch.tensor([0.5])}
        result = plugin.loop_wrapper(predict, [video, audio], torch.tensor([500.0]), text, opts,
                                     minimax_payload=payload)
        if len(predictions) != views or payload["keyframes"][0]["resolved_frame_index"] != 3:
            raise AssertionError("视角次数异常或源锚点被修改")
        # 尾段必须逐值复用首段。双视角只融合音频，权重按两个接缝的圆周距离计算。
        v, a = predictions[0]
        if views == 2:
            x = torch.arange(57) + 0.5
            d0 = torch.minimum(x, 57 - x)
            d1 = (x - 29).abs()
            a = torch.lerp(a, predictions[1][1], (d1 / (d0 + d1)).view(1, 1, 1, -1))
        torch.testing.assert_close(result[0], torch.cat((v, v[:, :, :2]), 2))
        torch.testing.assert_close(result[1], torch.cat((a, a[..., :8]), -1))
        return result

    single = run(1)
    dual = run(2)
    torch.testing.assert_close(single[0], dual[0])
    if torch.allclose(single[1], dual[1]):
        raise AssertionError("第二个视角没有影响音频")
    print("h3_loop_tiny cpu fp32 random_weights=true views=1,2 dit_calls=3 "
          "video=12->22->12 audio=65->121->65 anchors=20,37 wrapped=match mix=match director=false")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="Windows 机器信息查询阻塞时使用后备查询")
    args = parser.parse_args()
    check_source()
    if os.name == "nt" and args.no_wmi:
        sys.modules["_wmi"] = None
    os.environ.update(CUDA_VISIBLE_DEVICES="-1", OMP_NUM_THREADS="1", MKL_NUM_THREADS="1",
                      HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    sys.path.insert(0, str(COMFY))
    with TemporaryDirectory(prefix="h3-loop-") as work:
        sys.argv = [sys.argv[0], "--cpu", "--offline", "--disable-dynamic-vram",
                    "--use-pytorch-cross-attention", "--base-directory", work]
        import comfy.options
        comfy.options.enable_args_parsing()
        import torch
        torch.set_num_threads(1)
        torch.set_num_interop_threads(1)
        import comfy.model_management
        from comfy.ldm.minimax import model as h3
        from custom_nodes import better_loop_fixture as plugin

        if (not comfy.model_management.cpu_mode() or Path(h3.__file__).resolve() != SOURCE.resolve()
                or Path(plugin.__file__).resolve() != (DEST / "__init__.py").resolve()):
            raise RuntimeError("请使用隔离 ComfyUI 和固定版 Loop")
        with torch.inference_mode():
            exercise(torch, h3, plugin)


if __name__ == "__main__":
    main()
