"""CPU 隔离验证 H3 原版导演时间线、Qwen 图文条件、潜变量续接和音视频编解码。

仅在 --fetch-code 时允许请求 stage_director 固定的上游 ZIP。合成条件和随机参数
在内存中生成，不读私人工作流或训练权重，不打开声卡，不把结果写入用户目录。
"""
import argparse
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from h3_loop_tiny import check_source
from h3_tiny import COMFY, SOURCE
import stage_director
from stage_loop import DEST


def director_modules(folder, fetch, paired=False):
    """按已有工具的固定 ZIP 摘要校验，在独立包中加载原导演节点及依赖。"""
    import folder_paths

    if not fetch and not (stage_director.ROOT / "director.zip").is_file():
        raise FileNotFoundError("请准备 target/director.zip 或显式指定 --fetch-code")

    # 导演会自动创建和修剪分段缓存。先检查 ComfyUI 的输出确实位于本次临时目录。
    assert Path(folder_paths.get_output_directory()).resolve().is_relative_to(folder.resolve())
    pkg = folder / "checked_h3"
    if paired:
        # 单独安装，验证配对插件实际导出的节点类与写入钩子。独立进程不监听网络。
        from pair_director import install
        install(pkg)
        sys.path.insert(0, str(folder))
        import checked_h3
        from checked_h3.director import core_sampling, h3_latent_continue
        return core_sampling, h3_latent_continue, checked_h3.NODE_CLASS_MAPPINGS["ComfyMiniMaxH3Director"]

    src = stage_director.sources()
    pkg.mkdir()
    # 保留上游的相对导入结构。跳过插件顶层入口，避免注册路由或写入插件目录。
    (pkg / "__init__.py").touch()
    for sub in ("director", "lib", "nodes"):
        (pkg / sub).mkdir()
        for rel, contents in src.items():
            name = rel.removeprefix(sub + "/").removesuffix(".py")
            if name.isidentifier() and rel == f"{sub}/{name}.py":
                (pkg / rel).write_bytes(contents.encode("utf8"))
    sys.path.insert(0, str(folder))
    from checked_h3.director import core_sampling, h3_latent_continue
    from checked_h3.nodes.director import MiniMaxH3Director
    assert Path(core_sampling.__file__).parent.resolve() == (pkg / "director").resolve()
    return core_sampling, h3_latent_continue, MiniMaxH3Director


def tiny_model(torch, text_dim=5120):
    """交给 ComfyUI 的原 ModelPatcher，保留 FLOW_AV 双路缩放和文本预处理。"""
    from comfy.model_patcher import ModelPatcher
    from comfy.supported_models import MiniMaxH3

    torch.manual_seed(7301)
    cpu = torch.device("cpu")
    config = MiniMaxH3(dict(
        image_model="minimax_h3", dtype=torch.float32,
        hidden_size=128, num_layers=1, token_refiner_num_layers=1,
        num_attention_heads=1, attention_head_dim=128, ffn_hidden_size=256,
        time_embed_hidden_size=128, time_embed_dim=64,
        latents_dim=24, audio_latents_dim=32, text_dim=text_dim,
    ))
    # 普通构造器会使用等待加载检查点的空参数。本测试用 PyTorch 默认初始化。
    config.custom_operations = torch.nn
    model = config.get_model({}, device=cpu).eval()
    model.diffusion_model.rope.inv_freq.copy_(torch.logspace(0, -4, steps=16))
    return ModelPatcher(model, load_device=cpu, offload_device=cpu)


def explicit_nodes(model, latent, positive, negative, cfg, seed, sampler):
    """独立搭建 ComfyUI 官方节点路径，与导演函数输出逐值比较。不共用导演缓存。"""
    from comfy_extras import nodes_custom_sampler as custom
    from comfy_extras.nodes_minimax_h3 import MiniMaxH3SigmaShift

    shifted = MiniMaxH3SigmaShift.execute(model, 12., 3.).args[0]
    sigmas = custom.BasicScheduler.execute(shifted, "simple", 4, 1.).args[0]
    if negative:
        guider = custom.CFGGuider.execute(shifted, positive, negative, cfg).args[0]
    else:
        guider = custom.BasicGuider.execute(shifted, positive).args[0]
    noise = custom.RandomNoise.execute(seed).args[0]
    sampler = custom.KSamplerSelect.execute(sampler).args[0]
    return custom.SamplerCustomAdvanced.execute(noise, guider, sampler, sigmas, latent).args[0]


def check_pair(torch, nested, shape):
    video, audio = nested.unbind()
    assert tuple(video.shape) == (1, 24, shape[0], 4, 4)
    assert tuple(audio.shape) == (1, 32, 2, shape[1])
    for t in (video, audio):
        assert t.device.type == "cpu" and torch.isfinite(t).all() and t.std() > 0


def sample(torch, core, model, latent, positive, negative, *, shape=(12, 65),
           sampler="euler", seed=71, after_shift=None, cache=None):
    """采集每次去噪的 x0。导演会截获预览函数的异常，因此一律等函数返回后断言。"""
    phases, previews = [], []
    result = core.sample_single_stage(
        model=model, latent=latent, positive=positive, negative=negative,
        seed=seed, cfg=2. if negative else 1., steps=4, sampler_name=sampler, scheduler="simple",
        shift_video=12., shift_audio=3., after_shift=after_shift, shift_cache=cache,
        on_phase=lambda phase, progress: phases.append((phase, progress)),
        on_step_preview=lambda step, total, x0: previews.append((step, total, x0)),
    )
    assert phases == [("sample", 0), ("sample", 1)]
    assert [(step, n) for step, n, _ in previews] == [(i, 4) for i in range(4)]
    for _, _, x0 in previews:
        check_pair(torch, x0, shape)
    check_pair(torch, result["samples"], shape)
    return result


def loop_cases(torch, core, plugin, model, latent, text):
    from comfy.patcher_extension import WrappersMP
    from comfy.model_management import unload_all_models

    guide = {"resolved_frame_index": 3, "latent": torch.randn(1, 24, 1, 4, 4)}
    positive = [[text, {"minimax_keyframes": [guide]}]]
    # 简单调度器四步的原始时间栅格。vid shift=12，audio shift=3，采样器的缩放比为 4。
    times = torch.tensor([1., .75, .50, .25])
    sigma = 12 * times / (1 + 11 * times)
    for views, sampler in ((1, "euler"), (2, "res_multistep")):
        calls = []

        def observe(executor, pair, timestep, context, options, **kwargs):
            # 按包装顺序在 Loop 内、DiT 前记录，所有张量和调用原样透传。
            video, audio = pair
            assert video.shape[2] == 22 and audio.shape[-1] == 121
            payload = kwargs["minimax_payload"]
            assert payload["audio_scale"] == 4.
            anchor = payload["keyframes"][0]["resolved_frame_index"]
            calls.extend((float(t), anchor) for t in timestep)
            return executor(pair, timestep, context, options, **kwargs)

        patched = plugin.MiniMaxH3Loop().patch(model, 1, views=views, rotate=True)[0]
        patched.add_wrapper_with_key(WrappersMP.DIFFUSION_MODEL, "observe_h3", observe)
        negative = [[-text, {"minimax_keyframes": [guide]}]] if views == 2 else []
        result = sample(torch, core, patched, latent, positive, negative, sampler=sampler)
        # 单视角每一步移动一个 17 帧分块。双视角的正负条件都应经过两个视角，
        # 兼容 ComfyUI 将正负条件合并为一批或分开执行的两种调度方式。
        expected = [(20,), (37,), (20,), (37,)] if views == 1 else [(20, 20, 37, 37)] * 4
        assert len(calls) == sum(map(len, expected))
        for t, anchors in zip(sigma * 1000, expected, strict=True):
            assert sorted(a for dt, a in calls if abs(dt - t.item()) < .001) == list(anchors)
        assert guide["resolved_frame_index"] == 3
        reference = explicit_nodes(patched, latent, positive, negative, 2. if negative else 1., 71, sampler)
        for actual, target in zip(result["samples"].unbind(), reference["samples"].unbind(), strict=True):
            torch.testing.assert_close(actual, target, rtol=0., atol=0.)
        print(f"h3_loop_sampler views={views} sampler={sampler} cfg={2 if negative else 1} "
              f"steps=4 view_predictions={sum(map(len, expected))} anchors=match direct_nodes=exact")
        # 外层循环模型仍存活时卸载，避免调度器保留已释放的包装器弱引用。
        unload_all_models()
    return result


def continuation(torch, core, cont, model, empty, text):
    """先采样 56 帧，假设上段实际导出到 41 帧，再从同一份结果分叉做续接对照。"""
    cache = core.ShiftedModelCache()
    positive = [[text, {}]]
    previous = sample(torch, core, model, empty(56), positive, [], shape=(17, 93), cache=cache)
    old_video, old_audio = previous["samples"].unbind()
    inputs = tuple(t.clone() for t in (old_video, old_audio))
    results = []
    for seam in (0., .1):
        next_latent, trim, gap = cont.apply_latent_continue(
            empty(39), prev_av=previous, prev_tail=None, vae=None, context_length=22,
            context_end_frame=41, pin_audio=True, audio_context_length=24, seam_min_mask=seam,
        )
        # 17 帧相位对齐，上一段最后可用窗口是 [17,39)，留出 2 帧裁切。
        # 音频独立按 24 帧上下文取 40 个时间步，39/24×40 = 65。
        assert (trim, gap) == (22, 2)
        video, audio = next_latent["samples"].unbind()
        assert torch.equal(video[:, :, :7], old_video[:, :, 5:12])
        assert torch.equal(audio[..., :40], old_audio[..., 25:65])
        assert not video[:, :, 7:].count_nonzero() and not audio[..., 40:].count_nonzero()
        masks = []

        def read_mask(module, args, kwargs, output):
            mask = kwargs["denoise_mask"]
            assert tuple(mask.shape) == (1, 1, 12, 4, 4)
            masks.append(mask.clone())

        hook = model.model.diffusion_model.register_forward_hook(read_mask, with_kwargs=True)
        try:
            result = sample(torch, core, model, next_latent, positive, [], seed=72,
                            after_shift=cont.install_continue_prefix_remask, cache=cache)
        finally:
            hook.remove()
        assert len(masks) == 4
        # 按各步 sigma 比例核对接缝的四个权重，掩码向上取整到 1/256。
        sigmas = [1., 36 / 37, 12 / 13, .8, 0.]
        for i, mask in enumerate(masks):
            ratio = sigmas[i + 1] / sigmas[i]
            ramp = torch.linspace(1., seam, 5)[1:] * max(ratio, .5 if seam else 0.)
            expected = torch.ones_like(mask)
            expected[:, :, 3:7] = (ramp.clamp_min(seam) * 256).ceil().view(1, 1, 4, 1, 1) / 256
            assert torch.equal(mask, expected)
        changed_video, changed_audio = result["samples"].unbind()
        # 最后 8 个音频时间步执行柔和释放，前 32 个应保持上一段的内容。
        torch.testing.assert_close(changed_audio[..., :32], audio[..., :32])
        assert not torch.allclose(changed_audio[..., 32:40], audio[..., 32:40])
        locked = torch.allclose(changed_video[:, :, 6], video[:, :, 6])
        assert locked == (seam == 0.)
        assert not torch.allclose(changed_video[:, :, 7:], video[:, :, 7:])
        assert all(torch.equal(a, b) for a, b in zip(previous["samples"].unbind(), inputs, strict=True))
        results.append(result)
    assert not torch.equal(results[0]["samples"].unbind()[0], results[1]["samples"].unbind()[0])
    cache.clear()
    print("h3_continue steps=4 trims=22,2 video_tokens=7 audio_ticks=40 locks=32 remask=match seams=0,0.1")
    return results[-1]


def decode(torch, plugin, loops, continued):
    from comfy.ldm.minimax.vae import MiniMaxH3VideoVAE, ViT3DDecoder
    from comfy.ldm.minimax.audio_vae import MiniMaxH3AudioVAE

    torch.manual_seed(941)
    # 直接装配两头单层的原生 ViT，跳过昂贵的 32 头、36 层默认值。
    # 音频仍经过原版七层 BigVGAN 上采样，每个 40 Hz 潜变量时间步生成 800 个双声道采样点。
    video = MiniMaxH3VideoVAE(ch=32, ch_mult=(1,) * 6, num_res_blocks=1, decoder=False)
    video.post_quant_conv = torch.nn.Conv3d(24, 24, 1)
    video.decoder = ViT3DDecoder(heads=2, dim_head=64, num_layers=1)
    audio = MiniMaxH3AudioVAE(encoder_dim=4, latent_dim=64, decoder_dim=128)
    audio.latents_mean.zero_()
    audio.latents_std.fill_(1.)
    audio.pre_block.attn.zero_k_bias.zero_()
    video.decoder.mask_token.zero_()
    # ComfyUI 的无初始化层预期从磁盘载入参数。显式设置全部权重，避免未初始化
    # 内存恰巧产生有限值。音频的通道归一化使用单位尺度，不能据此评价响度。
    for part in video, audio:
        part.eval().requires_grad_(False)
        for name, p in part.named_parameters():
            if name.startswith("encoder.") and name.endswith(".alpha"):
                p.fill_(1.)
            elif p.ndim > 1 and name.endswith("weight"):
                torch.nn.init.xavier_uniform_(p)
            elif ("norm" in name and name.endswith("weight")) or name.endswith((".scale1", ".scale2")):
                p.fill_(1.)
            else:
                p.zero_()

    class ChannelsLast:
        """输入采用 ComfyUI IMAGE 或音频的通道后置约定。保留原始输出以便独立核对 Loop 的首尾裁剪。"""
        def __init__(self, decoder):
            self.pieces = []
            self.model = decoder
            self.audio_sample_rate = getattr(decoder, "sample_rate", None)

        def encode(self, frames):
            # 视频连续帧属于同一批次。音频保持原有批次和双声道维度。
            if self.audio_sample_rate:
                return self.model.encode(frames.movedim(-1, 1))
            pixels = frames.movedim(-1, 0).unsqueeze(0)
            return self.model.encode(pixels * 2 - 1)

        def decode(self, z):
            self.input = z.clone()
            self.output = self.model.decode(z)
            self.pieces.append(self.output)
            return self.output.movedim(1, -1).clone()

    def check(images, wave, frames, samples):
        assert tuple(images.shape) == (frames, 64, 64, 3)
        assert tuple(wave.shape) == (1, 2, samples)
        for t in images, wave:
            assert t.device.type == "cpu" and t.isfinite().all() and t.std() > 0
        assert 0 <= images.min() < images.max() <= 1
        assert not torch.equal(images[0], images[-1])
        assert not torch.equal(wave[0, 0], wave[0, 1])

    v, a = continued["samples"].unbind()
    check(video.decode(v).movedim(1, -1)[0], audio.decode(a), 39, 52000)
    va, aa = ChannelsLast(video), ChannelsLast(audio)
    print("h3_decode continued=39,52000 size=64x64 channels=2 rate=32000")
    for clips, pad, loop in loops:
        frames, sound = plugin.MiniMaxH3LoopDecode().decode(loop, va, aa, pad)
        assert sound["sample_rate"] == 32000
        # 17 帧对应 28.33 个音频时间步。填充和整圈各自取整，不能按单段直接相乘。
        n, pv = clips * 5, pad * 5
        ticks, pa = round(clips * 17 * 40 / 24), round(pad * 17 * 40 / 24)
        check(frames, sound["waveform"], 17 * clips, ticks * 800)
        v, a = loop["samples"].unbind()
        # 用模索引独立验证循环两侧的内容，覆盖单侧填充比整圈还长的短片。
        assert torch.equal(va.input, v.index_select(2, torch.arange(-pv, n + pv + 2) % n))
        assert torch.equal(aa.input, a.index_select(-1, torch.arange(-pa, ticks + pa) % ticks))
        assert torch.equal(frames, va.output.movedim(1, -1)[0, 17 * pad : 17 * (pad + clips)])
        scale = (aa.output.std() * 5).clamp_min(1.)
        expected = aa.output[..., pa * 800 : (pa + ticks) * 800] / scale
        torch.testing.assert_close(sound["waveform"], expected, atol=0., rtol=0.)
        print(f"h3_loop_decode pad={pad} frames={17 * clips} samples={ticks * 800} "
              "wrap=match crop=exact")
    return va, aa


def tiny_clip(torch):
    """真实 H3 分词器与缩小的 ComfyUI Qwen3-VL。词表、边界标记和位置编码保持不变。"""
    from unittest.mock import patch
    import comfy.sd
    from comfy.text_encoders import minimax, qwen3vl
    from comfy.supported_models_base import ClipTarget

    torch.manual_seed(2204)
    cpu = torch.device("cpu")
    opts = dict(load_device=cpu, offload_device=cpu, initial_device=cpu, dtype=torch.float32,
                qwen3vl_32b_model_config=dict(num_hidden_layers=2, hidden_size=128, intermediate_size=256,
                                              num_attention_heads=1, num_key_value_heads=1))
    # 文本层通过 CLIP 的标准配置调整。视觉参数由模块内的表决定，只在创建
    # 这个模型时临时缩小，随即恢复，不改变磁盘上的 ComfyUI 或其余模型。
    vision = dict(hidden_size=128, intermediate_size=256, num_heads=2, depth=2, deepstack_visual_indexes=[0])
    target = ClipTarget(minimax.MiniMaxH3Tokenizer, minimax.te())
    with patch.dict(qwen3vl.QWEN3VL_VISION, qwen3vl_32b=vision):
        clip = comfy.sd.CLIP(target, model_options=opts, disable_dynamic=True)
    model = clip.cond_stage_model.qwen3vl_32b.transformer
    # 默认操作符等待加载检查点，随机测试需要逐项初始化包括位置表和归一化。
    assert model.model.config.hidden_size == 128 and model.num_layers == 2
    for key, p in model.named_parameters():
        if p.ndim > 1:
            torch.nn.init.normal_(p, std=.03)
        elif key.endswith("weight"):
            p.fill_(1.)
        else:
            p.zero_()
    return clip


def multimedia(torch, core, clip, model, va, aa):
    """从官方节点的像素和音频输入开始，核对语言侧、VAE 侧和最终去噪结果。"""
    from comfy_extras.nodes_minimax_h3 import (
        MiniMaxH3ImageToVideo, MiniMaxH3AddGuide, MiniMaxH3ReferenceToVideo)

    def check_tags(condition, length, starts):
        hidden, meta = condition[0]
        # 64×64 输入分成 16 个视觉块再合并到 4 个位置。块前后两个边界
        # 也使用图像标签，普通文字及参考音频的编号使用文本标签。
        expected = torch.ones(length, dtype=torch.long)
        for i in starts:
            expected[i:i + 6] = 0
        assert torch.equal(meta["minimax_token_tags"], expected)
        assert tuple(hidden.shape) == (1, length, 128)
        assert hidden.device.type == "cpu" and hidden.isfinite().all() and hidden.std() > 0

    frames = torch.rand((39, 64, 64, 3), generator=torch.Generator().manual_seed(563))
    # 使用两个异位脉冲核对声道。3201 个样本刚好超过 4 个时间步，应补零到第 5 步。
    wave = torch.zeros((1, 2, 3201))
    wave[0, 0, 120:200] = .5
    wave[0, 1, 2300:2440] = -.3
    audio = {"waveform": wave, "sample_rate": 32000}
    sound = aa.model.encode(wave)
    assert tuple(sound.shape) == (1, 32, 2, 5) and sound.isfinite().all()
    assert not torch.allclose(sound[:, :, 0], sound[:, :, 1])
    assert torch.equal(sound, aa.model.encode(torch.nn.functional.pad(wave, (0, 799))))
    # 原版 H3 不给文本套 chat 模板。两个对白边界各自是单个扩展词元。
    prompt = "天空 <d>light rain</d>"
    tokens = clip.tokenize(prompt)["qwen3vl_32b"][0]
    assert [i for i, _ in tokens] == [101916, 220, 151669, 4145, 11174, 151670]
    check_tags(clip.encode_from_tokens_scheduled(clip.tokenize(prompt)), 6, [])
    cond, latent = MiniMaxH3ImageToVideo.execute(
        clip, va, prompt, 64, 64, 39, first_frame=frames[:1], last_frame=frames[-1:]).args
    check_tags(cond, 30, [6, 18])
    # 官方节点即使输入已是目标尺寸，仍经 PIL 的 Lanczos 路径并在转换
    # 为 RGB8 时向下取整。按这一实际像素精度独立重建上游 VAE 的输入。
    expected_pixels = (frames * 255).floor() / 255
    expected_pixels = expected_pixels.movedim(-1, 1).contiguous().movedim(1, -1)
    anchors = cond[0][1]["minimax_keyframes"]
    assert [k["resolved_frame_index"] for k in anchors] == [0, 38]
    for k in anchors:
        i = k["resolved_frame_index"]
        assert torch.equal(k["latent"], va.encode(expected_pixels[i:i + 1]))

    # 帧索引 -2 对应第 37 帧。65 个音频时间步只余 floor(65 - 37×40/24) = 3。
    guided = MiniMaxH3AddGuide.execute(cond, latent, -2, audio_vae=aa, audio=audio).args[0]
    guide = guided[0][1]["minimax_keyframes"][-1]
    assert guide["resolved_frame_index"] == 37 and len(anchors) == 2
    assert torch.equal(guide["audio_latent"], sound[..., :3])
    result = sample(torch, core, model, latent, guided, [])
    reference = explicit_nodes(model, latent, guided, [], 1., 71, "euler")
    for actual, target in zip(result["samples"].unbind(), reference["samples"].unbind(), strict=True):
        torch.testing.assert_close(actual, target, rtol=0., atol=0.)
    print("h3_clip raw_tokens=6 picture_positions=12 anchors=0,38 audio_anchor=37 audio_ticks=3 direct_nodes=exact")

    # 参考视频以 2 fps 进入 Qwen，39 帧取第 0、12、24、36 帧，分两组。
    # 原声和独立音频在文本侧只有编号，声音内容必须经各自的 VAE 潜变量起作用。
    def encode_refs(standalone):
        return MiniMaxH3ReferenceToVideo.execute(
            clip, prompt, 64, 64, 39, vae=va, audio_vae=aa, ref_images={"ref_image_1": frames[:1]},
            ref_videos={"ref_video_1": frames}, ref_video_audios={"ref_video_audio_1": audio},
            ref_audios={"ref_audio_1": standalone}).args

    refs, latent = encode_refs(audio)
    check_tags(refs, 58, [6, 29, 41])
    blocks = refs[0][1]["minimax_refs"]
    assert [b["kind"] for b in blocks] == ["image", "video_audio", "audio"]
    assert torch.equal(blocks[0]["latent"], anchors[0]["latent"])
    assert blocks[1]["latent_t"] == 12 and torch.equal(blocks[1]["latent"], va.encode(expected_pixels))
    assert all(b["ref_audio_t"] == 5 and torch.equal(b["audio_latent"], sound) for b in blocks[1:])
    changed, _ = encode_refs(dict(audio, waveform=wave.flip(1)))
    check_tags(changed, 58, [6, 29, 41])
    assert torch.equal(refs[0][0], changed[0][0])
    swapped = changed[0][1]["minimax_refs"]
    assert torch.equal(swapped[1]["audio_latent"], sound)
    torch.testing.assert_close(swapped[2]["audio_latent"], sound.flip(2))
    a = sample(torch, core, model, latent, refs, [])
    b = sample(torch, core, model, latent, changed, [])
    for before, after in zip(a["samples"].unbind(), b["samples"].unbind(), strict=True):
        assert not torch.allclose(before, after)
    print("h3_refs picture=1 video_frames=39 qwen_pairs=2 soundtrack=1 extra_audio=1 "
          "padded_samples=799 channel_swap=text_same,video_changed,audio_changed")


def timeline(torch, model, va, aa, director, clip):
    """直接用 Director.execute 编码合成文本，检查全跑、选择运行与裁尾。"""
    import folder_paths
    from unittest.mock import patch

    # 默认「保完整」让后两段保留 73 - 22 = 51 帧。关闭后各保留 39 帧，
    # 第三段的相位对齐还会从第二段末尾裁去 5 帧。首段均从 41 帧裁至 39。
    video, audio = [], []
    for keep, partial in ((True, False), (True, True), (False, False)):
        va.pieces.clear()
        aa.pieces.clear()
        names = "ADC" if partial else "ABC"
        lengths = (39, 51, 51) if keep else (39, 34, 39)
        uid = "keep" if keep else "crop"
        data = dict(
            timelineMode="prompt_batch", editMode="segment", runSelectEnabled=partial,
            runSelection=[1], output=dict(
                continuityEnabled=True, continuityMode="continue", continuityOverlapFrames=22,
                continuityKeepTail=keep, exportMode="all", audioMode="generate", width=64, height=64,
            ),
            segments=[dict(frameCount=n, prompt=name) for n, name in zip((41, 39, 35), names, strict=True)],
        )
        with patch.object(clip, "tokenize", wraps=clip.tokenize) as tokenize:
            frames, sounds, fps, count, _, report, _ = director().execute(
                model=model, video_vae=va, audio_vae=aa, clip=clip, task_type="t2v",
                global_prompt="", frame_rate=24, width=64, height=64, ref_max_size=256,
                total_frames=115, timeline_data=json.dumps(data), unique_id=uid, steps=4,
                seed=54, clear_vram_between_segments=False,
            )
        prompts = [c.args[0] for c in tokenize.call_args_list]
        assert "".join(prompts) == ("D" if partial else names)
        assert len(va.pieces) == len(aa.pieces) == len(prompts)
        if partial:
            assert report.count("loaded from cache") == 2
            assert not torch.equal(video[1], va.pieces[0])
            assert not torch.equal(audio[1], aa.pieces[0])
            video[1], audio[1] = va.pieces[0], aa.pieces[0]
        else:
            video, audio = va.pieces.copy(), aa.pieces.copy()
        assert len(frames) == len(sounds) == 1 and count == sum(lengths) and fps == 24
        assert sounds[0]["sample_rate"] == 32000
        merged, wave = frames[0], sounds[0]["waveform"]
        assert tuple(merged.shape) == (count, 64, 64, 3)
        assert torch.isfinite(merged).all()
        path = Path(folder_paths.get_output_directory()) / "minimax_seg_cache" / uid
        start, parts = 0, []
        for i, (n, v, a) in enumerate(zip(lengths, video, audio, strict=True)):
            head = 22 if i else 0
            meta = json.loads((path / f"seg_{i:04d}.handoff.json").read_bytes())
            assert meta["sample_frames"] == v.shape[2] == (73 if i else 56)
            assert meta["export_frames"] == n and meta["trim_frames"] == head
            assert meta.get("phase_align_trim", 0) == (2, 0 if keep else 5, 0)[i]
            # 上游会调整接缝处的亮度。跳过前 16 帧，从段内一直比到末帧。
            # 未重跑的片段由上游缓存恢复，像素经过一次 8 位量化，音频保持浮点。
            body = v.movedim(1, -1)[0, head + 16 : head + n]
            if partial and i != 1:
                body = (body * 255).round() / 255
            assert torch.equal(merged[start + 16 : start + n], body)
            start += n
            # 直接从解码器未裁切的原输出重建，逐个采样点比较归一化及段间拼接。
            norm = a / (a.std() * 5).clamp_min(1.)
            offset = round(head * 32000 / fps)
            parts.append(norm[..., offset : offset + round(n * 32000 / fps)])
        assert tuple(wave.shape) == (1, 2, round(count * 32000 / fps))
        torch.testing.assert_close(wave, torch.cat(parts, dim=-1), atol=0., rtol=0.)
        print(f"h3_timeline keep={int(keep)} partial={int(partial)} prompts={''.join(prompts)} "
              f"frames={count} samples={wave.shape[-1]} cuts=match audio=exact")


def image_timeline(torch, model, va, aa, director, clip):
    """两段分别提供首帧。后段应由其独立首帧锚定，不能被续接重绘的上下文替代。"""
    from unittest.mock import patch
    import folder_paths
    from PIL import Image

    root = Path(folder_paths.get_input_directory())
    assert root.resolve().is_relative_to(Path(folder_paths.get_output_directory()).resolve().parent)
    root.mkdir(parents=True, exist_ok=True)
    segments = []
    expected = []
    for i, rgb in enumerate(((245, 84, 50), (32, 177, 212))):
        name = f"card-{i}.png"
        Image.new("RGB", (64, 64), rgb).save(root / name)
        expected.append(torch.tensor(rgb).float().view(1, 1, 1, 3).expand(1, 64, 64, 3) / 255.)
        segments.append(dict(frameCount=39, prompt="天空", genImage=dict(imageFile=name, width=64, height=64)))
    data = dict(timelineMode="image_batch", editMode="segment", segments=segments, output=dict(
        continuityEnabled=True, continuityMode="continue", continuityOverlapFrames=22,
        continuityKeepTail=True, exportMode="all", audioMode="generate", mode="fixed", width=64, height=64))
    va.pieces.clear()
    aa.pieces.clear()
    with patch.object(clip, "tokenize", wraps=clip.tokenize) as tokenize:
        frames, sounds, fps, count, _, _, _ = director().execute(
            model=model, video_vae=va, audio_vae=aa, clip=clip, task_type="i2v", global_prompt="",
            frame_rate=24, width=64, height=64, ref_max_size=256, total_frames=78,
            timeline_data=json.dumps(data), unique_id="image", steps=4,
            seed=54, clear_vram_between_segments=False,
        )
    assert len(frames) == len(sounds) == 1 and fps == 24 and count == 78
    assert tuple(frames[0].shape) == (78, 64, 64, 3)
    assert sounds[0]["sample_rate"] == 32000 and tuple(sounds[0]["waveform"].shape) == (1, 2, 104000)
    assert len(va.pieces) == len(aa.pieces) == 2
    path = Path(folder_paths.get_output_directory()) / "minimax_seg_cache" / "image"
    for i, (call, image) in enumerate(zip(tokenize.call_args_list, expected, strict=True)):
        assert call.args[0] == "天空"
        first, = call.kwargs["images"]
        assert torch.equal(first, image)
        meta = json.loads((path / f"seg_{i:04d}.handoff.json").read_bytes())
        assert meta["sample_frames"] == meta["export_frames"] == 39 and meta["trim_frames"] == 0
        assert not meta.get("phase_align_trim")
        assert torch.equal(frames[0][39 * i + 16 : 39 * (i + 1)], va.pieces[i].movedim(1, -1)[0, 16:])
    reference = torch.cat([a / (a.std() * 5).clamp_min(1.) for a in aa.pieces], dim=-1)
    assert torch.equal(sounds[0]["waveform"], reference)
    print("h3_image_timeline frames=39+39 samples=104000 fresh_anchors=2 trim=0 audio=exact")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="Windows 机器信息查询阻塞时使用后备查询")
    parser.add_argument("--fetch-code", action="store_true", help="允许下载固定版本的原导演代码并核对摘要")
    parser.add_argument("--paired", action="store_true", help="用配对安装和 ComfyUI 执行器验证分段拼接与清理")
    args = parser.parse_args()
    if not __debug__:
        parser.error("请勿禁用 Python 断言")
    check_source()
    if os.name == "nt" and args.no_wmi:
        sys.modules["_wmi"] = None
    os.environ.update(CUDA_VISIBLE_DEVICES="-1", OMP_NUM_THREADS="1", MKL_NUM_THREADS="1",
                      HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    sys.path.insert(0, str(COMFY))
    with TemporaryDirectory(prefix="better-h3-director-") as work:
        sys.argv = [sys.argv[0], "--cpu", "--offline", "--disable-dynamic-vram",
                    "--use-pytorch-cross-attention", "--base-directory", work]
        import comfy.options
        comfy.options.enable_args_parsing()
        import torch
        torch.set_num_threads(1)
        torch.set_num_interop_threads(1)
        import comfy.model_management
        import comfy.model_patcher
        import comfy.utils
        from comfy.ldm.minimax import model as h3
        from comfy_extras.nodes_minimax_h3 import EmptyMiniMaxH3LatentAV
        from custom_nodes import better_loop_fixture as plugin

        assert comfy.model_management.cpu_mode() and Path(h3.__file__).resolve() == SOURCE.resolve()
        assert Path(plugin.__file__).resolve() == (DEST / "__init__.py").resolve()
        comfy.utils.PROGRESS_BAR_ENABLED = False
        core, cont, director = director_modules(Path(work), args.fetch_code, args.paired)

        def empty(frames):
            return EmptyMiniMaxH3LatentAV.execute(64, 64, frames).args[0]

        with torch.inference_mode():
            model = tiny_model(torch)
            text = torch.randn(1, 3, 5120)
            looped = loop_cases(torch, core, plugin, model, empty(39), text)
            loops = [(2, 1, looped)]
            for clips, pad, shape in ((1, 2, (7, 37)), (3, 1, (17, 93))):
                wrapped = plugin.MiniMaxH3Loop().patch(model, pad, views=1, rotate=True)[0]
                latent = sample(torch, core, wrapped, empty(17 * clips + 5), [[text, {}]], [], shape=shape)
                loops.append((clips, pad, latent))
                comfy.model_management.unload_all_models()
            continued = continuation(torch, core, cont, model, empty, text)
            comfy.model_management.unload_all_models()
            va, aa = decode(torch, plugin, loops, continued)
            # 前面的接口对照保持原生 5120 维。此处同时缩小 DiT 的输入和 Qwen
            # 的输出宽度，二者直接相连，不使用随机向量替换实际编码结果。
            model = tiny_model(torch, text_dim=128)
            clip = tiny_clip(torch)
            multimedia(torch, core, clip, model, va, aa)
            timeline(torch, model, va, aa, director, clip)
            image_timeline(torch, model, va, aa, director, clip)
            if args.paired:
                from h3_paired_queue import exercise
                exercise(model, va, aa, clip)
            comfy.model_management.unload_all_models()
            assert not comfy.model_management.current_loaded_models
            print(f"h3_director revision={stage_director.REV[:8]} cpu=true random=true pretrained=false")


if __name__ == "__main__":
    main()
