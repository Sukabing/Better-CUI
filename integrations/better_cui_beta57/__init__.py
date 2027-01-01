"""供缺少 beta57 的后端单独安装。只扩充 ComfyUI 调度器表，不替换采样器函数。"""
from functools import partial
import logging

from comfy import samplers

# ComfyUI 通过映射识别节点包。本包仅提供调度器，所有界面都沿用现有 KSampler。
NODE_CLASS_MAPPINGS = {}


def register(api):
    """只补齐完全缺失的名称。保留已有插件、核心默认顺序及列表的引用身份。"""
    names = getattr(api, "SCHEDULER_NAMES", None)
    handlers = getattr(api, "SCHEDULER_HANDLERS", None)
    choices = getattr(getattr(api, "KSampler", None), "SCHEDULERS", None)
    present = [table is not None and "beta57" in table for table in (names, handlers, choices)]
    if any(present):
        # 其他插件也可能直接接管调度函数。保留其实现，明确提示仅有菜单项时的运行风险。
        if not all(present):
            logging.getLogger(__name__).warning(
                "beta57 仅部分注册，保留现有插件。请核对调度菜单和实际采样 "
                "(SCHEDULER_NAMES=%s, SCHEDULER_HANDLERS=%s, KSampler.SCHEDULERS=%s)", *present)
        return False
    if (not isinstance(names, list) or choices is not names or not isinstance(handlers, dict)
            or not callable(getattr(api, "SchedulerHandler", None))
            or not callable(getattr(api, "beta_scheduler", None))):
        raise RuntimeError("此后端未提供已验证的 ComfyUI 调度器接口，请使用原调度器插件")
    # 与 BetaSampling 的 0.5、0.7 参数一致。用核心实现处理步数、去重和尾端零值。
    handler = api.SchedulerHandler(partial(api.beta_scheduler, alpha=0.5, beta=0.7))
    handlers["beta57"] = handler
    names.append("beta57")
    return True


register(samplers)
