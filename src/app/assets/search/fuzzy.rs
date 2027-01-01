//! 文件名检索。使用 UTF-16 码元与浏览器的位置代价一致。与节点搜索不同，
//! 空格也是查询的一部分，不解释前缀、引号或其他扩展语法。
use super::Item;

pub(super) struct Query {
    pattern: Vec<u16>,
    chunks: Vec<Chunk>,
}
struct Chunk {
    start: usize,
    len: usize,
    masks: std::collections::BTreeMap<u16, u32>,
}

impl Query {
    pub(super) fn new(raw: &str) -> Self {
        let pattern: Vec<_> = if raw.trim().is_empty() {
            Vec::new()
        } else {
            raw.to_lowercase().encode_utf16().collect()
        };
        // 超过 32 个码元按块查找，不足一整块的尾部与上一块重叠。
        let chunks = (0..pattern.len())
            .step_by(32)
            .map(|offset| {
                let start = offset.min(pattern.len().saturating_sub(32));
                let letters = &pattern[start..(start + 32).min(pattern.len())];
                let mut masks = std::collections::BTreeMap::new();
                for (i, &c) in letters.iter().rev().enumerate() {
                    *masks.entry(c).or_default() |= 1u32 << i;
                }
                Chunk {
                    start,
                    len: letters.len(),
                    masks,
                }
            })
            .collect();
        Self { pattern, chunks }
    }

    /// 只检索原版的 display_name 和 name。旧服务若省略展示名，
    /// 仍可用之前支持的导入相对路径区分同名文件。
    pub(super) fn score(&self, item: &Item) -> Option<f64> {
        if self.pattern.is_empty() {
            return Some(0.);
        }
        let mut result = None;
        let display = &item.meta.display;
        for value in [display.as_str(), &item.asset.name] {
            if !value.is_empty()
                && let Some(score) = self.field(value)
            {
                result = Some(result.unwrap_or(1.) * score);
            }
        }
        result.or_else(|| {
            item.loader
                .as_deref()
                .filter(|s| *s != display && *s != item.asset.name)
                .and_then(|s| self.field(s))
        })
    }

    fn field(&self, value: &str) -> Option<f64> {
        let text: Vec<_> = value.to_lowercase().encode_utf16().collect();
        let score = if self.pattern == text {
            f64::EPSILON
        } else {
            let mut found = false;
            let mut sum = 0.;
            for chunk in &self.chunks {
                let (matched, score) = chunk.distance(&text);
                found |= matched;
                sum += score;
            }
            if !found {
                return None;
            }
            sum / self.chunks.len() as f64
        };
        // 同等编辑距离时，含多个单词的长字段权重更低。
        let words = value.split(' ').filter(|w| !w.is_empty()).count().max(1);
        let norm = (1000. / (words as f64).sqrt()).round() / 1000.;
        Some(score.powf(norm))
    }
}

impl Chunk {
    /// 反向位并行编辑距离。每一位表示能否在当前编辑预算内匹配对应长度的
    /// 查询后缀，最多 32 个码元、12 次编辑。起点偏离超过 40 时必然超阈值。
    fn distance(&self, text: &[u16]) -> (bool, f64) {
        let at = self.start.min(text.len());
        let budget = self.len * 4 / 10;
        let start = at.saturating_sub(40);
        // 只需两行，各覆盖左右 40 个位置、完整查询及一位边界。字符掩码由
        // 各轮共享，行宽随着编辑次数递增而缩短，避免远端后缀影响长查询评分。
        const WIDTH: usize = 40 + 40 + 32 + 1;
        let mut symbols = [0u32; WIDTH];
        for (entry, c) in symbols.iter_mut().zip(&text[start..]) {
            *entry = self.masks.get(c).copied().unwrap_or(0);
        }
        let mut previous = [0u32; WIDTH];
        // 浏览器按允许的编辑次数逐轮缩小窗口。最优分控制下一轮能否执行，
        // 返回的分数却来自最后一次匹配，可能大于阈值。两者不可混用。
        let (mut bound, mut rank, mut found) = (0.4, 1_f64, false);
        let mut radius = 40;
        for edits in 0..=budget {
            let base = edits as f64 / self.len as f64;
            if base > bound {
                break;
            }
            while base + radius as f64 / 100. > bound {
                radius -= 1;
            }
            let mut left = at.saturating_sub(radius);
            let right = (at + radius).min(text.len()) + self.len;
            let mut row = [0u32; WIDTH];
            row[right - start] = (1 << edits) - 1;
            for pos in (start..right).rev() {
                if pos < left {
                    break;
                }
                let i = pos - start;
                let exact = ((row[i + 1] << 1) | 1) & symbols[i];
                row[i] = if edits == 0 {
                    exact
                } else {
                    // 分别允许消费一个多余字符、替换字符、补上缺失字符。
                    exact | previous[i + 1] | (previous[i + 1] << 1) | (previous[i] << 1) | 1
                };
                if row[i] & (1 << (self.len - 1)) == 0 {
                    continue;
                }
                rank = base + pos.abs_diff(at) as f64 / 100.;
                if rank <= bound {
                    found = true;
                    bound = rank;
                    if pos <= at {
                        break;
                    }
                    left = (2 * at).saturating_sub(pos + 1);
                }
            }
            previous = row;
        }
        (found, rank.max(0.001))
    }
}

#[test]
fn filename_matches_reference_for_cjk_spaces_utf16_and_chunks() {
    // 本地 1.58.5 内置 Fuse 7.0.0 的查询样例。emoji 占两个位置。
    assert_eq!(Query::new("😀蓝").field("😀😀蓝.PNG"), Some(0.02));
    assert!(Query::new("猫 PNG").field("猫 #1.png").is_none());
    assert!(Query::new("猫 #1.PNG").field("猫 #1.png").is_some());
    let q = Query::new("样片A");
    assert!(q.field("样张A.PNG").unwrap() < q.field("样片 A.png").unwrap());
    let q = Query::new("fixture-000");
    assert!((0..99).all(|i| q.field(&format!("fixture-{i:03}.png")).is_some()));
    assert!(q.field("nested/blue.png").is_none());
    let q = Query::new(&format!("{}{}", "x".repeat(32), "蓝".repeat(33)));
    assert!(
        q.field(&format!("{}{}", "y".repeat(32), "蓝".repeat(33)))
            .is_some()
    );
}
