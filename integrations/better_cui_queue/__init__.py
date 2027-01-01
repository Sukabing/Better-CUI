"""Better-CUI 本机配对扩展。只新增一条等待队列移位路由，不注册节点或前端资源。

依赖 ComfyUI PromptQueue 的互斥锁、优先堆和单调递增队号。任何无法确认的快照
都应让客户端重新读取，不能取消后重发任务或触碰正在运行的任务。
"""
import heapq
import ipaddress
import json
import math
import re

from aiohttp import web
from server import PromptServer


NODE_CLASS_MAPPINGS = {}
LIMIT = 4096
MAX_BYTES = 768 * 1024
IDENTIFIER = re.compile(r"[A-Za-z0-9_-]{1,128}")


def _local(request):
    """仅接受本机直连。禁止浏览器 Origin 和代理转发，不解析 DNS。"""
    try:
        peer = ipaddress.ip_address(request.remote)
        host = request.url.host
        local_host = host == "localhost" or ipaddress.ip_address(host).is_loopback
    except (TypeError, ValueError):
        return False
    return (peer.is_loopback and local_host
            and len(request.headers.getall("Host", [])) == 1
            and request.headers.getall("X-Better-CUI-Queue", []) == ["1"]
            and not any(k.lower() in {"origin", "forwarded", "x-real-ip"}
                        or k.lower().startswith("x-forwarded-") for k in request.headers))


def _unique(pairs):
    # JSON 默认最后一个同名字段获胜，队列操作不能接受两份不同的目标。
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError
    return obj


def _valid_id(value):
    return isinstance(value, str) and IDENTIFIER.fullmatch(value) is not None


def _parse(raw):
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=_unique)
    if type(data) is not dict or data.keys() != {"pending", "id", "position"}:
        raise ValueError
    ids, job, position = data["pending"], data["id"], data["position"]
    if (type(ids) is not list or not 2 <= len(ids) <= LIMIT
            or not all(map(_valid_id, ids)) or len(set(ids)) != len(ids)
            or not _valid_id(job) or job not in ids
            or type(position) is not int or not 1 <= position <= len(ids)
            or ids[position - 1] == job):
        raise ValueError
    return ids, job, position


def _priority(rows, index, number):
    """目标已从 rows 移除。边界只跨半个普通队号，并给下次普通/置顶留足间隙。
    相邻浮点数之间可能已经没有可表示的数。此时拒绝，不重排其他任务的优先级。
    """
    if not 0 <= index <= len(rows) or type(number) is not int or not 0 < number < 2**53:
        return None
    low = rows[index - 1][0] if index else -number
    high = rows[index][0] if index < len(rows) else number
    if not -number <= low < high <= number:
        return None
    mid = (low + high) / 2
    if index == 0:
        mid = max(mid, high - 0.5)
    elif index == len(rows):
        mid = min(mid, low + 0.5)
    return mid if low < mid < high else None


def _move(server, ids, job, position):
    """在与工作线程相同的锁内校验并发布堆。仅替换目标元组第一个字段。
    其余引用原样保留，包括执行分支、敏感参数和未来可能新增的尾部字段。
    """
    queue = server.prompt_queue
    with queue.mutex:
        original = queue.queue
        if type(original) is not list or len(original) != len(ids):
            return False
        for row in original:
            if (type(row) is not tuple or len(row) < 5 or not _valid_id(row[1])
                    or type(row[0]) not in (int, float) or not abs(row[0]) < 2**53
                    or not math.isfinite(row[0])):
                return False
        # 原生堆的数组次序不等于弹出次序。只看唯一 ID 和数值优先级，绝不比较正文。
        rows = sorted(original, key=lambda row: (row[0], row[1]))
        if [row[1] for row in rows] != ids:
            return False
        target = rows.pop(ids.index(job))
        index = position - 1
        priority = _priority(rows, index, server.number)
        if priority is None:
            return False
        rows.insert(index, (priority, *target[1:]))
        heapq.heapify(rows)
        queue.queue = rows
        try:
            server.queue_updated()
        except Exception:
            # 原生通知在锁内同步发起。若无法完成，本次修改不交给工作线程。
            queue.queue = original
            return False
        return True


@PromptServer.instance.routes.post("/better_cui/queue/move")
async def move(request):
    if not _local(request):
        return web.json_response({"error": "local_only"}, status=403)
    if (request.content_type != "application/json" or "Content-Encoding" in request.headers
            or len(request.headers.getall("Content-Type", [])) != 1):
        return web.json_response({"error": "json_required"}, status=415)
    if (request.content_length or 0) > MAX_BYTES:
        return web.json_response({"error": "too_large"}, status=413)
    # 兼容分块传输，也不能借 ComfyUI 允许大型素材上传而在这里读入超长正文。
    raw = bytearray()
    async for chunk in request.content.iter_chunked(32768):
        if len(raw) + len(chunk) > MAX_BYTES:
            return web.json_response({"error": "too_large"}, status=413)
        raw.extend(chunk)
    try:
        ids, job, position = _parse(raw)
    except (ValueError, RecursionError):
        return web.json_response({"error": "invalid_move"}, status=400)
    if not _move(PromptServer.instance, ids, job, position):
        return web.json_response({"error": "queue_changed"}, status=409)
    return web.json_response({"moved": job, "position": position})
