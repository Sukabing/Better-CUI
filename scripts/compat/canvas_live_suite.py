"""在临时 ComfyUI CPU 后端串行验证画布、队列和历史，不编译或调用用户服务。

使用 target/test-venv 的 Python。本脚本只用仓库样例及 Rust 测试内生成的素材。
--extended 只执行五项额外检查，需已有 stage.py 校验的本地 TextToList 源码。
--only 可重复指定短测试名。按 ID 取消测试存在与任务完成的竞速，单独显式选择。
节点库的首次接线、搜索及逐类 CPU 预览可通过下列三个 --only 项一起运行。
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.request import urlopen

import media_history_suite as isolated


# 多个 Rust 测试强制使用 18189。复用同一个后端管理器的独占绑定、随机用户身份检查、
# 插件白名单和子进程回收策略。仅在独立脚本中改变当前进程的模块属性。
PORT = 18189
URL = f"http://127.0.0.1:{PORT}"
CANCEL = "cancel_second_keeps_first_output"
# 成功入队并完成的任务数、Rust 内部语义检查标志。历史恢复和全图校验失败不能多提交。
# 先执行恢复测试，保证三条记录都在历史首页。首批测试无日志，另查实际输出类型和数量。
CASES = {
    "consecutive_prompts_restore_history_and_batch": (3, ""),
    "asynchronous_run_and_preview": (1, ""),
    "batch_roundtrip_and_keyboard": (1, ""),
    "text_output_does_not_modify_document": (1, ""),
    "tabs_queued_roundtrip": (1, "tabs_queued images=4 background=match active=untouched"),
    "mask_editor_server_pixel_roundtrip": (1, "layer_png=4 pixels=32768 reopen=match erase=restored"),
    "preview_input_roundtrip": (2, "preview_input uploads=2 exact_bytes=2 reloaded=1"),
    "text_layout_backend": (1, "text_layout_backend nodes=4 linked=2 replacements=2 preview=match unchanged=true"),
    "notes_backend_pixels": (1, "notes_api=2 output=1 exact_rgb=393216"),
    "picker_backend_pixels": (1, "picker_pixels="),
    "state_controls_pixels": (2, "horizontal_flip=match"),
    "relink_browser_and_fanout_preview": (1, "relink_fanout_pixels="),
    "floating_browser_and_preview": (4, "floating_fanout_pixels="),
    "reroute_branch_previews": (2, "reroute_preview independent_source=2 node=8 pixels=393216"),
    "boundary_execution_and_edit": (1, "boundary_execution width=448 height=256 text=match"),
    "proxy_execution_pixels": (5, "proxy_pixels output=3 dimensions=448x320 rgb=match"),
    "switch_upstream_pixels": (2, "switch_service pixels=98304 bypass=original active=inverted"),
    "subgraph_edit_pixels": (14, "port_edits moved=393216 restored=393216 pixels matched"),
    "loop_ports_native_history_and_partial": (2, "partial=2,7,15 retained=2,5,8 document=unchanged"),
    "partial_checked_queue": (2, 'branch_check_queue targets=["6", "9"] outputs=match'),
    "partial_real_queue": (6, "partial_queue selected=6,6,9,both,11,text other_result=retained history=full"),
    "partial_check_cross_instance_queue": (1, "branch_cross_instance targets=10:6,11:9"),
    "instance_branch_queue": (2, "instance_branch targets=10:6,11:6 upstream=5,1 pixels=distinct cached=2"),
    "failure_validation_upstream": (1, "failure_validation accepted=false queued=0"),
    CANCEL: (1, ""),
}
DEFAULT = [name for name in CASES if name != CANCEL]
BATCH_CANCEL = "batch_cancel_two_windows"
ORDER = "input_order_real_catalog"
EXTENDED = {
    ORDER: (0, "submitted=0"),
    BATCH_CANCEL: (1, "batch_cancel windows=2 submitted=4 selected=3 interrupted=1 dequeued=2 other_output=match"),
    "dynamic_prompt_queue": (8, "dynamic_queue full=4 partial=4"),
    "box_layout_queue": (2, "box_queue edited=true regions=3 bounds=match"),
    "box_source_queue": (3, "box_source history_restore=match clear_media=released undo=match"),
}
CASES.update(EXTENDED)
# 逐类预览会完整绘制整个目录，独立于常规队列测试。搜索快照只写入隔离目录，
# 不在此处宣称对照过浏览器端排名。所有三项都要求任务历史没有增加。
CASES.update({
    "picker_async_first_connection": (0, ""),
    "picker_index_reference": (0, "picker_search queries="),
    "picker_every_preview": (0, "modified=0 submitted=0"),
})


def stage_extra(folder):
    """只注册真实 TextToList 与仓库的可中断等待节点，无需网络或外部插件目录。"""
    import ast
    from hashlib import sha256
    import stage

    path, digest, _ = next(item for item in stage.SOURCES if item[2] == "TextToList")
    source = (stage.ROOT / "reference" / Path(path).name).read_bytes()
    if sha256(source).hexdigest().upper() != digest:
        raise RuntimeError("请预先按 stage.py 准备固定版本的 TextToList 源码")
    node, = [n for n in ast.parse(source).body if isinstance(n, ast.ClassDef) and n.name == "TextToList"]
    # 复用 fixture.py.in 的说明常量，跳过原模块中不参与本次检查的其他节点。
    code = ('note = "Split text for compatibility tests"\n' + ast.unparse(node)
            + '\nfrom .queue_fixture import QueueMarker\n'
            + 'NODE_CLASS_MAPPINGS = {"TextToList": TextToList, "BetterTestQueueMarker": QueueMarker}\n')
    (folder / "__init__.py").write_text(code, "utf8")
    shutil.copyfile(Path(__file__).with_name("queue_fixture.py"), folder / "queue_fixture.py")


def fetch(route):
    with urlopen(URL + route, timeout=10) as response:
        return json.load(response)


def history(verify):
    """队列清空后再比对 ID，避免将上一个测试的迟到回执算进下一项。"""
    deadline = time.monotonic() + 12
    while True:
        verify()
        queue = fetch("/queue")
        if not queue["queue_running"] and not queue["queue_pending"]:
            return fetch("/history")
        if time.monotonic() >= deadline:
            raise RuntimeError("等待临时队列清空超时")
        time.sleep(0.1)


def check_jobs(name, before, after):
    expected, _ = CASES[name]
    if not before <= after.keys():
        raise RuntimeError(f"{name} 运行期间历史记录丢失")
    new = [after[key] for key in after.keys() - before]
    # 第二项可能在排队时被移除，也可能已经执行并被中断，不能把成功完成当作取消。
    if name == BATCH_CANCEL and len(new) != 2:
        raise RuntimeError("两个窗口应只剩一项中断和一项成功，等待任务不能进入历史")
    if name in (CANCEL, BATCH_CANCEL) and len(new) == 2:
        interrupted = [j for j in new if any(event[0] == "execution_interrupted"
                       for event in j["status"]["messages"])]
        if len(interrupted) != 1:
            raise RuntimeError("未发现预期的单项中断")
        new.remove(interrupted[0])
    if len(new) != expected:
        raise RuntimeError(f"{name} 新增任务 {len(new)}，预期 {expected}")
    for job in new:
        state = job["status"]
        outputs = job["outputs"]
        if state["status_str"] != "success" or not state["completed"] or not outputs:
            raise RuntimeError(f"{name} 后端任务无输出或未成功完成")
        if name == BATCH_CANCEL and outputs["2"]["text"] != ["保留其他窗口"]:
            raise RuntimeError("另一窗口的任务没有保留")
        if name == "text_output_does_not_modify_document":
            if outputs["2"]["text"] != ["文本输出测试，第一行\n第二行"]:
                raise RuntimeError(f"{name} 历史文本或换行不符")
        images = {"consecutive_prompts_restore_history_and_batch": 4, "batch_roundtrip_and_keyboard": 4,
                  "tabs_queued_roundtrip": 4, "asynchronous_run_and_preview": 1, CANCEL: 1}
        if name in images and len(outputs["6"]["images"]) != images[name]:
            raise RuntimeError(f"{name} 批次历史图片数不符")


# 本机图只供两个只读检查使用。普通套件会实际提交仓库样例，禁止把用户目录
# 注入普通用例，避免误把图中保存的路径、提示词或输出写入隔离后端。
READ_ONLY = {"failure_local_workflows": "failure_local", "partial_local_audit": "partial_local"}


def workflow_count(folder):
    # 与 Rust 的非递归、忽略扩展名大小写的枚举一致。
    return sum(p.is_file() and p.suffix.lower() == ".json" for p in folder.iterdir())


def exercise(root, exe, tests, verify, workflows=None):
    records = history(verify)
    if records:
        raise RuntimeError("临时后端初始历史非空")
    for name, case in tests.items():
        verify()
        print("running", case, flush=True)
        env = {**os.environ, "BETTER_CUI_TEST_SERVER": URL}
        if workflows:
            if name not in READ_ONLY:
                raise RuntimeError("本机目录只能用于只读审核")
            env["BETTER_CUI_TEXT_WORKFLOWS"] = str(workflows)
        if name == ORDER:
            # 对仓库的四份画布比对字段和执行图，避免只检查节点声明。
            env["BETTER_CUI_TEXT_WORKFLOWS"] = str(root / "examples")
        if name == BATCH_CANCEL:
            env["BETTER_CUI_BATCH_SNAPSHOT"] = str(root / "confirm.png")
        result = subprocess.run([exe, "--ignored", "--exact", case, "--nocapture", "--test-threads=1"],
                                cwd=root, env=env,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=180, encoding="utf8", errors="replace")
        if workflows:
            # 仅打印汇总数字。保留源目录的私密性，即使解析错误也不回显原始诊断。
            marker = f"{READ_ONLY[name]} files={workflow_count(workflows)} "
            line = next((s for s in result.stdout.splitlines() if marker in s), "")
            if (result.returncode or "test result: ok. 1 passed;" not in result.stdout
                    or not line.endswith(" submitted=0") or history(verify)):
                raise RuntimeError(f"{name} 只读检查未完成或出现意外提交")
            print(marker + line.split(marker, 1)[1], flush=True)
            continue
        print(result.stdout, flush=True)
        result.check_returncode()
        if "test result: ok. 1 passed; 0 failed; 0 ignored;" not in result.stdout or CASES[name][1] not in result.stdout:
            raise RuntimeError(f"{case} 未运行或缺少预期断言结果")
        if name == ORDER and " files=4 " not in result.stdout:
            raise RuntimeError("目录排序测试未读完四份画布")
        current = history(verify)
        check_jobs(name, set(records), current)
        print(f"PASS {case} jobs={len(current) - len(records)}", flush=True)
        records = current
    return len(records)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, required=True, help="已编译的 Rust 单元测试程序")
    parser.add_argument("--no-wmi", action="store_true", help="Windows 上禁用可能阻塞的 Python WMI 查询")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--audit-workflows", type=Path,
                           help="只读检查本机 JSON 工作流的报错定位和分支编译，不提交任务")
    selection.add_argument("--extended", action="store_true", help="只运行扩展条件测试")
    selection.add_argument("--only", action="append", choices=CASES, help="仅运行指定测试，可重复")
    parser.add_argument("--temp-root", type=Path, help="指定已存在的临时目录父路径")
    args = parser.parse_args()
    if not __debug__ or not args.test_exe.is_file():
        parser.error("需要有效测试程序且不能使用 Python -O")
    if not (isolated.COMFY / "main.py").is_file() or (isolated.COMFY / "extra_model_paths.yaml").exists():
        parser.error("需要不含额外模型路径配置的 target/comfy-test")
    if os.name == "nt" and args.no_wmi:
        sys.modules["_wmi"] = None
    workflows = args.audit_workflows.resolve(strict=True) if args.audit_workflows else None
    if workflows and (not workflows.is_dir() or not workflow_count(workflows)):
        parser.error("工作流目录内需要至少一个 JSON 文件")
    isolated.PORT, isolated.URL = PORT, URL
    with TemporaryDirectory(prefix="better-cui-canvas-", dir=args.temp_root) as temp:
        root = Path(temp).resolve()
        exe = root / ("canvas.exe" if os.name == "nt" else "canvas")
        shutil.copy2(args.test_exe, exe)
        # 测试输出、截图和上传目录全部在临时树中，避免从项目 target 误读旧产物。
        (root / "target").mkdir()
        (root / "examples").mkdir()
        for file in ("states.json", "notes.json", "gradient.json", "subgraph.json"):
            shutil.copyfile(isolated.ROOT / "examples" / file, root / "examples" / file)
        for key in list(os.environ):
            if key.upper().startswith("BETTER_CUI_") or key.upper().endswith("_PROXY") or key == "PYTHONPATH":
                del os.environ[key]
        os.environ.update(TEMP=str(root), TMP=str(root), TMPDIR=str(root), PYTHONUTF8="1",
                          NO_PROXY="127.0.0.1,localhost", HF_HUB_OFFLINE="1", CUDA_VISIBLE_DEVICES="-1",
                          HF_HOME=str(root / "hf"), TORCH_HOME=str(root / "torch"),
                          OMP_NUM_THREADS="1", MKL_NUM_THREADS="1")
        # 先从 --ignored 列表解析唯一全名。模块重组可继续使用，重名或旧程序则提前退出。
        listing = subprocess.check_output([exe, "--ignored", "--list"], cwd=root, timeout=20,
                                          encoding="utf8").splitlines()
        tests = {}
        selected = READ_ONLY if workflows else (args.only or (EXTENDED if args.extended else DEFAULT))
        for name in dict.fromkeys(selected):
            matches = [line.removesuffix(": test") for line in listing
                       if line.startswith("app::") and line.endswith(f"::{name}: test")]
            if len(matches) != 1:
                parser.error(f"测试程序缺少唯一条件测试 {name}")
            tests[name] = matches[0]
        fixture = stage_extra if tests.keys() & EXTENDED.keys() else None
        with isolated.backend(root, args.no_wmi, canvas_fixture=fixture) as (_, verify):
            count = exercise(root, exe, tests, verify, workflows)
    print(f"canvas_live passed={len(tests)} jobs={count} backend=stopped temp=removed", flush=True)


if __name__ == "__main__":
    main()
