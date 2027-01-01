"""只在独立分镜测试中注册的 CPU 随机文本编码器。保留 ComfyUI 原生 SD1 分词器、
CLIP 模型和 CLIPTextEncode 节点，只缩减层数和嵌入宽度。权重在内存中初始化。
"""
import torch
from comfy import sd, sd1_clip, supported_models_base

from .tiny import init_weights


class TinyClip:
    RETURN_TYPES = ("CLIP",)
    FUNCTION = "build"
    CATEGORY = "Better-CUI/tests"

    @classmethod
    def INPUT_TYPES(cls):
        # 复用小网络的统计对象。原有报告节点依赖解码图，读取时两次编码均已完成。
        return {"required": {"stats": ("BCUI_STATS",)}}

    def build(self, stats):
        target = supported_models_base.ClipTarget(sd1_clip.SD1Tokenizer, sd1_clip.SD1ClipModel)
        # 维数与 TinyDiffusion 的 context_dim 一致。词表及起止符沿用仓库内的 SD1 配置。
        config = dict(num_hidden_layers=1, num_attention_heads=4, hidden_size=32,
                      intermediate_size=64, projection_dim=32)
        cpu = torch.device("cpu")
        clip = sd.CLIP(target, model_options=dict(clip_l_model_config=config, dtype=torch.float32,
                                                  load_device=cpu, offload_device=cpu, initial_device=cpu))
        text = clip.cond_stage_model.clip_l.transformer
        if text.num_layers != 1 or text.get_input_embeddings().weight.shape != (49408, 32):
            raise RuntimeError("隔离环境未采用预期的小型 CLIP 配置")
        init_weights(text, torch.Generator(device="cpu").manual_seed(0xB3C02))
        stats["clip"] = 0

        def observe(module, inputs, outputs):
            # 检查真实 Transformer 输出，排除使用固定条件或无效权重仍然通过的情况。
            encoded = outputs[0]
            if encoded.device.type != "cpu" or encoded.shape[-1] != 32 or not torch.isfinite(encoded).all():
                raise RuntimeError("CLIP 输出设备、通道或数值无效")
            stats["clip"] += 1

        text.register_forward_hook(observe)
        return (clip,)


NODE_CLASS_MAPPINGS = {"BCUI_TinyClip": TinyClip}
