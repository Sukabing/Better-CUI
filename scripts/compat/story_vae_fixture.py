"""隔离分镜推理的 CPU 随机 VAE。沿用 ComfyUI 的 Flux2 潜空间打包和 VAEDecode，
仅用于验证张量、设备与端到端输出；没有预训练权重，也不用于评价生成质量。
"""
import torch
from comfy import latent_formats, sd
from comfy.ldm.models.autoencoder import AutoencoderKL

from .tiny import init_weights


def _attention(q, k, v):
    """只切查询轴，保留每个位置可见的全部键值，避免 CPU 回退时分配整张注意力矩阵。"""
    # 1024×1536 在解包后有 24,576 个位置，单份完整 float32 分数矩阵约 2.25 GiB。
    # 一次处理 256 个位置，普通矩阵乘法回退时一份分数只需 24 MiB。
    query, key, value = (t.flatten(2).transpose(1, 2).unsqueeze(1).contiguous() for t in (q, k, v))
    chunks = [torch.nn.functional.scaled_dot_product_attention(part, key, value)
              for part in query.split(256, dim=2)]
    return torch.cat(chunks, dim=2).squeeze(1).transpose(1, 2).reshape_as(q)


def build_vae(stats):
    """返回供原生 VAEDecode 使用的 sd.VAE。只为实际完成的有限 CPU 解码增加计数。"""
    # 使用官方 AutoencoderKL 的 2×2 通道解包：128 通道先变为 32 通道，
    # 再由三个 2× 上采样层还原到像素空间。32 是原生 GroupNorm 的最小通道数。
    cpu = torch.device("cpu")
    params = dict(embed_dim=32, ddconfig=dict(
        double_z=True, z_channels=32, batch_norm_latent=True, resolution=256, in_channels=3,
        out_ch=3, ch=32, ch_mult=[1, 1, 1, 1], num_res_blocks=0, attn_resolutions=[], dropout=0.0))
    with torch.device(cpu):
        original = AutoencoderKL(**params)
        init_weights(original, torch.Generator(device=cpu).manual_seed(0xB3C03))
        vae = sd.VAE(sd=original.state_dict(), config={"params": params}, device=cpu, dtype=torch.float32)
    # 显式配置跳过 sd.VAE 的检查点识别，需要恢复 Flux2 的公开几何参数。
    vae.latent_channels = latent_formats.Flux2.latent_channels
    vae.downscale_ratio = vae.upscale_ratio = latent_formats.Flux2.spacial_downscale_ratio
    vae.output_device = cpu
    decoder = vae.first_stage_model.decoder
    decoder.mid.attn_1.optimized_attention = _attention
    stats.setdefault("decoder", 0)

    def check_input(module, inputs):
        latent = inputs[0]
        if (latent.ndim != 4 or latent.shape[:2] != (1, 32) or latent.device != cpu
                or not torch.isfinite(latent).all()):
            raise RuntimeError("分镜 VAE 解包后的 CPU 潜变量无效")

    def count_output(module, inputs, output):
        # 直接检查解码器的原始输出，避免后续 clamp 将无穷值隐藏成有效像素。
        height, width = inputs[0].shape[-2:]
        if (output.device != cpu or output.shape != (1, 3, height * 8, width * 8)
                or not torch.isfinite(output).all()):
            raise RuntimeError("分镜 VAE 解码输出的设备、形状或数值无效")
        stats["decoder"] += 1
        stats["decoder_device"] = output.device.type

    vae.first_stage_model.post_quant_conv.register_forward_pre_hook(check_input)
    decoder.register_forward_hook(count_output)
    return vae
