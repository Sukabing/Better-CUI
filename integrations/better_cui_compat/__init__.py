"""Better-CUI 可选的 ComfyUI 节点。仅向发现本包的 Python 后端注册。

同名节点优先沿用已装版本。ComfyUI 会更新全局映射，先加载的第三方节点不能
被本包覆盖。安装时可将目录命名为 zz_better_cui_compat，最后核对 object_info。
"""
from nodes import NODE_CLASS_MAPPINGS as _installed

from . import h3, mmaudio, story

NODE_CLASS_MAPPINGS = {}
NODE_DISPLAY_NAME_MAPPINGS = {}
for _module in (h3, mmaudio, story):
    for _name, _cls in _module.NODE_CLASS_MAPPINGS.items():
        if _name in _installed:
            continue
        if _name in NODE_CLASS_MAPPINGS:
            raise ValueError(f"重复的兼容节点 {_name}")
        NODE_CLASS_MAPPINGS[_name] = _cls
        NODE_DISPLAY_NAME_MAPPINGS[_name] = getattr(
            _module, "NODE_DISPLAY_NAME_MAPPINGS", {}
        ).get(_name, f"{_name} · Better-CUI")
