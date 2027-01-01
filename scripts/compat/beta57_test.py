"""独立进程核对真实 ComfyUI 调度器表、已有插件保护和各步数的噪声序列。"""
import argparse
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest import TestCase


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true", help="Windows 上使用备用设备信息查询")
    args = parser.parse_args()
    if not __debug__:
        parser.error("请勿禁用 Python 断言")
    if os.name == "nt" and args.no_wmi:
        sys.modules["_wmi"] = None
    root = Path(__file__).resolve().parents[2]
    backend = root / "target/comfy-test"
    if not (backend / "comfy/samplers.py").is_file():
        parser.error("需要隔离 ComfyUI")
    # 模型只需提供 sigma 表。不读模型文件，采用足够稠密的线性表和容易产生重复索引的短表。
    os.environ.update(CUDA_VISIBLE_DEVICES="-1", HF_HUB_OFFLINE="1", OMP_NUM_THREADS="1")
    sys.path[:0] = [str(backend), str(root / "integrations")]
    with TemporaryDirectory(prefix="better-beta57-") as folder:
        sys.argv = [sys.argv[0], "--cpu", "--offline", "--base-directory", folder]
        import comfy.options
        comfy.options.enable_args_parsing()
        import torch
        from comfy import samplers
        assert Path(samplers.__file__).resolve() == backend / "comfy/samplers.py"
        original = list(samplers.SCHEDULER_NAMES)
        previous = samplers.SCHEDULER_HANDLERS.copy()
        assert "beta57" not in original and "beta57" not in previous
        import better_cui_beta57
        assert samplers.KSampler.SCHEDULERS == original + ["beta57"]
        assert all(samplers.SCHEDULER_HANDLERS[k] is v for k, v in previous.items())
        different = 0
        for count in (9, 1000):
            model = SimpleNamespace(sigmas=torch.linspace(0.001, 1., count))
            for steps in (1, 2, 3, 8, 20, 50, 100):
                expected = samplers.beta_scheduler(model, steps, alpha=0.5, beta=0.7)
                actual = samplers.calculate_sigmas(model, "beta57", steps)
                assert torch.equal(actual, expected) and actual[-1] == 0
                different += int(not torch.equal(actual, samplers.calculate_sigmas(model, "beta", steps)))
        assert different > 0
        # 模拟早于本包加载的第三方处理器。再次注册不能替换它，也不能重复追加名称。
        sentinel = object()
        samplers.SCHEDULER_HANDLERS["beta57"] = sentinel
        assert not better_cui_beta57.register(samplers)
        assert samplers.SCHEDULER_HANDLERS["beta57"] is sentinel
        assert samplers.SCHEDULER_NAMES == original + ["beta57"]
        # 名称和实现只装了其中一边时，不能静默假设已有插件可用，也不能覆盖它。
        for menu in (True, False):
            names = ["beta57"] if menu else []
            handlers = {} if menu else {"beta57": sentinel}
            api = SimpleNamespace(SCHEDULER_NAMES=names, SCHEDULER_HANDLERS=handlers,
                                  KSampler=SimpleNamespace(SCHEDULERS=names))
            before = names.copy(), handlers.copy()
            with TestCase().assertLogs("better_cui_beta57", level="WARNING") as log:
                assert not better_cui_beta57.register(api)
            assert (names, handlers) == before and len(log.output) == 1
            assert f"SCHEDULER_HANDLERS={not menu}" in log.output[0]
        print(f"beta57 cases=14 core=match different_from_beta={different} existing=preserved partial_warnings=2")


if __name__ == "__main__":
    main()
