"""在临时 CPU 服务对照小模型预览、进度事件和成图。三个任务均使用内置合成权重。"""
import argparse
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image

import compare
import inference
from progress_reference import ROOT, isolated, require


def run():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe-exe", required=True, type=Path, help="启用 metrics 的原生程序")
    parser.add_argument("--test-exe", required=True, type=Path, help="对应的 Rust 测试程序")
    parser.add_argument("--no-wmi", action="store_true")
    timing = parser.add_mutually_exclusive_group()
    timing.add_argument("--latency-only", action="store_true", help="仅测按需延迟和像素，关闭 DXGI 显存查询")
    timing.add_argument("--on-demand", action="store_true", help="按窗口唤醒绘制，固定镜头，核对交付到提交的时延")
    args = parser.parse_args()
    probe = args.probe_exe.resolve(strict=True)
    tests = args.test_exe.resolve(strict=True)
    # 浏览器保存前后的 API 导出也走本次编译，避免误用上次安装的二进制。
    compare.EXE = probe
    with TemporaryDirectory(dir=ROOT / "target") as td, isolated(Path(td), args.no_wmi, tiny=True) as server:
        env = {**os.environ, "BETTER_CUI_INFERENCE_DEVICE": "cpu", "BETTER_CUI_INTERNAL_ONLY": "1"}
        folder = Path(td) / "client"
        target = folder / "target"
        target.mkdir(parents=True)

        def invoke(cmd):
            proc = subprocess.run(cmd, cwd=folder, env=env, timeout=150, capture_output=True)
            output = proc.stdout.decode("utf8", "replace")
            print(output, flush=True)
            if proc.returncode:
                print(proc.stderr.decode("utf8", "replace"))
                proc.check_returncode()
            return output

        # 冷启动无缓存。六个节点只有 PreviewImage 与 DeviceReport 回报 executed。
        mode = "on_demand" if args.on_demand or args.latency_only else "stress"
        flag = "--on-demand" if args.on_demand else "--hidden"
        report = invoke([probe, "--inference-probe", "cpu", "--latency-only" if args.latency_only else flag])
        # 只对该八步慢速小模型要求逐帧显示。正常运行时一帧内可能合并多条消息。
        require(f"preview_latency mode={mode} shown=8 skipped=0 " in report
                and "preview_audit frames=9 " in report
                and re.search(r"preview_window_pixels exact_rgb=true live_frames=8 live_pixels=[1-9]\d* "
                              r"final_frames=1 final_pixels=[1-9]\d*", report),
                "预览延迟记录、逐帧像素校验或成图核对缺失")
        require("overall=2/6 overall_cleared=true" in report and "numbered_steps=8 " in report,
                "未覆盖全图计数、复位及 8 个采样步")
        if args.latency_only:
            require("latency_only=true dxgi_sampling=false" in report
                    and "peak_local_bytes=" not in report and "adapter=" not in report,
                    "延迟对照组不应启用显存采样或报告显存结果")
        else:
            require(re.search(r"(?m)^samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0\r?$", report),
                    "缺少零显存采样结果")

        # 隔离写出，避免覆盖 target 下以前保存的手工检查截图。
        replay = invoke([tests, "--ignored", "tiny_live_inference_roundtrip", "--nocapture"])
        require("1 passed" in replay, "缺少真实推理回放")
        with Image.open(target / "tiny-cpu-result.png") as png:
            actual = png.convert("RGB")
        expected = inference.execute(inference.reference(), "cpu")
        require(actual.size == expected.size == (256, 192) and actual.tobytes() == expected.tobytes(),
                "Rust 与原版的成图像素不一致")
        history = server.request("/history")
        require(server.snapshot() == ([], []) and len(history) == 3
                and all(job["status"]["status_str"] == "success" for job in history.values()),
                "隔离推理历史不匹配")
        print("cpu_jobs=3 rgb_pixels=49152 changed=0 queue_idle=1")


if __name__ == "__main__":
    run()
