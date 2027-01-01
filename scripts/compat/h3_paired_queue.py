"""在 h3_director_tiny 的临时目录中验证真实 ComfyUI 的缓存、端口和逐次发布。"""
import asyncio
import json
from pathlib import Path
import subprocess
from unittest.mock import Mock, patch


def exercise(model, video_vae, audio_vae, clip):
    for task in ("t2v", "r2v"):
        _case(model, video_vae, audio_vae, clip, task)


def _case(model, video_vae, audio_vae, clip, task):
    import checked_h3
    import execution
    import folder_paths
    import nodes

    class SmallWeights:
        """只替换加载大权重的步骤。四个对象与小模型测试共用，经过真实端口传递。"""
        RETURN_TYPES = ("MODEL", "VAE", "VAE", "CLIP")
        FUNCTION = "load"

        @classmethod
        def INPUT_TYPES(cls):
            return {"required": {}}

        def load(self):
            return model, video_vae, audio_vae, clip

    nodes.NODE_CLASS_MAPPINGS.update(checked_h3.NODE_CLASS_MAPPINGS, SmallWeights=SmallWeights)
    server = Mock(client_id=None)
    executor = execution.PromptExecutor(server, cache_args={"ram": 0, "ram_inactive": 0})
    root = Path(folder_paths.get_output_directory()).resolve()
    data = dict(timelineMode="prompt_batch", editMode="segment", runSelectEnabled=False,
                output=dict(continuityEnabled=False, exportMode="segments", audioMode="generate",
                            width=64, height=64),
                segments=[dict(frameCount=39, prompt=p) for p in ("A", "B")])
    if task == "r2v":
        # 仿照原件的两张全局参考图和两个独立分段，使用 image_timeline 写入的合成色卡。
        # 除了运行成功，还要确认编码器确实在每一段都收到了两张图。
        task_type = "r2v — 参考主体生视频(Reference to Video)"
        refs = [dict(index=i, imageFile=f"card-{i}.png", fileName=f"card-{i}.png",
                     type="input", subfolder="") for i in range(2)]
        data["global"] = dict(taskType=task_type, commonEnabled=True, refs=refs)
        data["output"].update(mode="fixed", refImageSize="match")
        for i, segment in enumerate(data["segments"]):
            segment.update(prompt=f"<Picture 1> <Picture 2> {i}", continuityFromPrev=bool(i))
    else:
        task_type = "t2v"
    settings = dict(manifest_path="", manifest_json="", output_dir="joined",
                    delete_sources=True, verify=True, skip_signature_check=False,
                    segment_dir="minimax_seg_export/latest", after=["2", 5])
    director = dict(model=["1", 0], video_vae=["1", 1], audio_vae=["1", 2], clip=["1", 3],
                    task_type=task_type, global_prompt="", frame_rate=24, width=64, height=64,
                    ref_max_size=256, total_frames=78, timeline_data=json.dumps(data),
                    bd_grp_sample="采样设置", cfg=1.0, steps=8, sampler="euler", scheduler="simple",
                    seed=54, clear_vram_between_segments=True)
    # 重用同一个 PromptExecutor。第二次上游参数完全相同，不能复用已清理的终稿。
    for i in (1, 2):
        name = f"join_{task}_{i}"
        prompt = {
            "1": {"class_type": "SmallWeights", "inputs": {}},
            "2": {"class_type": "ComfyMiniMaxH3Director", "inputs": dict(director)},
            "3": {"class_type": "H3ConcatManifest", "inputs": dict(settings, filename=name)},
        }
        ok, reason, outputs, errors = asyncio.run(execution.validate_prompt(name, prompt, None))
        assert ok and "3" in outputs and not errors, (reason, errors)
        with patch.object(clip, "tokenize", wraps=clip.tokenize) as tokenize:
            executor.execute(prompt, name, execute_outputs=outputs)
        assert executor.success
        # 官方 ReferenceToVideo 通过 minimax_ref_items 传递图像，I2V 才使用 images。
        batches = [call.kwargs.get("minimax_ref_items", []) for call in tokenize.call_args_list]
        images = [len(items) for items in batches]
        assert images == ([2, 2] if task == "r2v" else [0, 0]), images
        if task == "r2v":
            for items in batches:
                assert all(item["type"] == "image" for item in items)
                colors = [(item["data"][0, 0, 0] * 255).round().tolist() for item in items]
                assert colors == [[245, 84, 50], [32, 177, 212]], colors
        video = root / "joined" / (name + ".mp4")
        assert video.is_file()
        assert not list((root / "minimax_seg_export").glob("*/seg_????.mp4"))
        streams = json.loads(subprocess.check_output([
            "ffprobe", "-v", "error", "-show_streams", "-of", "json", str(video)
        ]))["streams"]
        v, a = streams
        assert v["nb_frames"] == "78" and v["r_frame_rate"] == "24/1", v
        assert a["sample_rate"] == "32000" and a["duration_ts"] == 104000, a
        print(f"h3_paired task={task} refs={images} run={i} frames=78 samples=104000 segments=2 remaining=0")
