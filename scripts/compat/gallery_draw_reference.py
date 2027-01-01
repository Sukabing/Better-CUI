"""离线检查 Better-CUI list-v1 的位置分布及顺序，不推断第三方扩展的随机算法。"""

import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess


TEST = "board::worker::draw_reference::list_v1"
SPACE = 1 << 64
STEP = 0x9E3779B97F4A7C15


def draw(length, seed, count):
    """独立按 SplitMix64 生成数字，用 Python 大整数划分等长的可接受区间。"""
    pool = list(range(length))
    selected = []
    while len(selected) < count:
        seed = (seed + STEP) % SPACE
        x = ((seed ^ (seed >> 30)) * 0xBF58476D1CE4E5B9) % SPACE
        x = ((x ^ (x >> 27)) * 0x94D049BB133111EB) % SPACE
        value = x ^ (x >> 31)
        if value < SPACE % len(pool):
            continue
        # Rust 原地交换选择区前缘。这里删除首项，抽中非首项时用旧首项填空。
        index = value % len(pool)
        selected.append(pool[index])
        pool[index] = pool[0]
        pool.pop(0)
    return selected


def samples():
    assert draw(10, 0, 4) == [5, 1, 9, 7]
    assert draw(2, 42, 2) == [1, 0] and draw(2, 43, 2) == [0, 1]
    cases = []
    stats = []
    for length, size in [(3, 4096), (7, 4096), (40, 20000), (41, 20000)]:
        first, pairs = Counter(), Counter()
        # -STEP 的首个随机数必为零。对这些候选数都须跳过它，普通短回放几乎遇不到。
        for seed in [*range(size), 2**53 - 1, SPACE - 1, SPACE - STEP]:
            # 长列表的批量统计只需前两项，前 1024 个种子和边界种子检查整批。
            count = 2 if length >= 40 and 1024 <= seed < size else min(length, 40)
            order = draw(length, seed, count)
            assert len(set(order)) == count and 0 <= min(order) <= max(order) < length
            first[order[0]] += 1
            pairs[tuple(order[:2])] += 1
            cases.append((length, seed, order))
            if seed in (0, 42, SPACE - 1):
                cases.append((length, seed, order[:1]))
        # 只检查本批确定性序列的覆盖范围。每条序列还要在 Rust 中逐位置匹配。
        assert len(first) == length and len(pairs) == length * (length - 1)
        stats.append(f"candidates={length} seeds={size + 3} first_range={min(first.values())}"
                     f"..{max(first.values())} ordered_pairs={len(pairs)}")
    return cases, stats


def verify(binary):
    cases, stats = samples()
    positions = sum(len(order) for _, _, order in cases)
    result = subprocess.run(
        [binary.resolve(strict=True), "--ignored", "--exact", TEST, "--nocapture"],
        input=json.dumps(cases, separators=(",", ":")).encode("ascii"),
        stdout=subprocess.PIPE, timeout=180, check=True,
    )
    # libtest 过滤到零项也会退出成功，必须看到本轮完整样本数。
    summary = f"gallery_draw cases={len(cases)} positions={positions}"
    assert summary in result.stdout.decode("utf8", errors="replace")
    print(*stats, sep="\n")
    print(f"{summary} frontend=match paired=match text=match network=off")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, required=True, help="Rust 测试程序")
    verify(parser.parse_args().test_exe)
