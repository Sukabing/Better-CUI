"""仅供隔离 CPU 验收，使用 ComfyUI 原生 MOSS Image 和 Qwen3.5 的小型随机实例。

词表、聊天模板、Flow 采样和 128 通道潜空间与安装版本一致。没有预训练权重，
输出只能用于核对接线、数值和保存回读，不能作为原模型效果或附注语义的证据。
"""
from unittest.mock import patch

import torch
from comfy import model_management, model_patcher, sd, supported_models
from comfy.text_encoders import qwen35

from .tiny import init_weights


def build_text(config, stats, generator):
    # 只在构造测试模型时改变尺寸。实例构造后即恢复官方预设，避免影响后续加载。
    # 保留三层线性注意力和一层全注意力，缩小通道数，沿用实际 MOSSImageTokenizer。
    preset = dict(hidden_size=32, intermediate_size=64, num_hidden_layers=4,
                  num_attention_heads=2, num_key_value_heads=1, head_dim=32, mrope_section=[2, 1, 1],
                  linear_num_key_heads=1, linear_num_value_heads=2, linear_key_head_dim=16,
                  linear_value_head_dim=16, vision=dict(hidden_size=32, intermediate_size=64,
                                                       depth=1, num_heads=2))
    cpu = torch.device("cpu")
    with patch.dict(qwen35.QWEN35_MODELS, {"qwen35_9b": preset}):
        clip = sd.CLIP(config.clip_target({}), model_options=dict(dtype=torch.float32,
                       load_device=cpu, offload_device=cpu, initial_device=cpu))
    encoder = clip.cond_stage_model.qwen35_9b.transformer
    if encoder.num_layers != 4 or encoder.get_input_embeddings().weight.shape != (248320, 32):
        raise RuntimeError("Qwen3.5 隔离配置未生效")
    init_weights(encoder, generator)

    def encoded(_module, _args, output):
        tensor = output[0]
        if tensor.shape[-1] != 32 or tensor.is_cuda or not torch.isfinite(tensor).all():
            raise RuntimeError("Qwen3.5 文本编码无效")
        stats["text_lengths"].append(tensor.shape[1])

    encoder.register_forward_hook(encoded)
    return clip


def build_diffusion(stats, generator):
    config = supported_models.MOSSImage(dict(image_model="moss_image", dim=32, ffn_dim=64,
                                             num_heads=1, num_layers=1, text_dim=32,
                                             latent_channels=128))
    config.set_inference_dtype(torch.float32, None)
    cpu = torch.device("cpu")
    net = config.get_model({}, device=cpu)
    init_weights(net.diffusion_model, generator)

    def measured(_module, _args, out):
        if out.ndim != 4 or out.shape[1] != 128 or out.is_cuda or not torch.isfinite(out).all():
            raise RuntimeError("MOSS Image 前向输出无效")
        stats["moss"] += 1
        stats["latent_shape"] = list(out.shape)

    net.diffusion_model.register_forward_hook(measured)
    model = model_patcher.ModelPatcher(net, load_device=cpu, offload_device=cpu)
    return model, build_text(config, stats, generator)


class TinyMoss:
    RETURN_TYPES = ("MODEL", "CLIP", "VAE", "BCUI_STATS")
    FUNCTION = "load"
    CATEGORY = "Better-CUI/tests"

    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {}}

    @classmethod
    def IS_CHANGED(cls):
        return float("nan")

    def load(self):
        from .story_vae_fixture import build_vae
        if model_management.get_torch_device().type != "cpu":
            raise RuntimeError("仅限独立的 CPU 后端")
        stats = dict(moss=0, decoder=0, text_lengths=[])
        rng = torch.Generator(device="cpu").manual_seed(0xB3C01)
        model, clip = build_diffusion(stats, rng)
        return model, clip, build_vae(stats), stats


NODE_CLASS_MAPPINGS = {"BCUI_TinyMoss": TinyMoss}
