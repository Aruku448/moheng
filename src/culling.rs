//! 按文档 y 坐标对渲染实例做视锥剔除的索引结构。
//!
//! 构建按实例下标顺序组织的层次包围区间树（BVH / 线段树），查询时严格按
//! 下标从左到右遍历，保证分组背景、文字等实例的原始绘制顺序不变，并且不假设
//! 输入实例的 y 坐标有序。

use crate::contract::Quad;
use std::ops::Range;

/// 每个叶节点包含的最大实例数。
const LEAF_SIZE: usize = 64;

/// 合并两个可见区间时允许的最大不可见实例间隔。
const MERGE_GAP: u32 = 8;

/// 用于表示无效（非有限坐标）实例的哨兵包围区间。
const EMPTY_BOUNDS: (f32, f32) = (f32::INFINITY, f32::NEG_INFINITY);

#[derive(Clone, Copy, Debug)]
struct Node {
    start: u32,
    end: u32,
    min_y: f32,
    max_y: f32,
    /// 内部节点的右子节点下标（左子节点恒为 `idx + 1`，前序布局）；叶节点为 `0`。
    right: u32,
    /// 该子树内所有实例是否均为有效区间（用于整块快速放行）。
    all_valid: bool,
}

/// 基于实例下标顺序的 y 轴层次区间索引。
#[derive(Clone, Debug)]
pub struct CullIndex {
    bounds: Vec<(f32, f32)>,
    nodes: Vec<Node>,
    /// 块级粗粒度区间 `(start, end, min_y, max_y)`，用于 O(chunks) 零重建裁剪。
    spans: Vec<(u32, u32, f32, f32)>,
}

impl CullIndex {
    /// 直接从已按绘制顺序排列的块级区间 `(start, end, min_y, max_y)` 构建剔除索引。
    pub fn from_spans(spans: Vec<(u32, u32, f32, f32)>) -> Self {
        Self {
            bounds: Vec::new(),
            nodes: Vec::new(),
            spans,
        }
    }

    /// 为给定的 `Quad` 切片构建剔除索引。
    ///
    /// - 不假设 `quads` 按 y 坐标有序。
    /// - 自动规范化负高度矩形；包含 `NaN`/`Inf` 坐标的实例将被视为无效并跳过。
    #[allow(dead_code)]
    pub fn new(quads: &[Quad]) -> Self {
        let len = u32::try_from(quads.len()).expect("quad count exceeds u32::MAX");
        if len == 0 {
            return Self {
                bounds: Vec::new(),
                nodes: Vec::new(),
                spans: Vec::new(),
            };
        }

        let bounds: Vec<(f32, f32)> = quads
            .iter()
            .map(|q| quad_y_bounds(q).unwrap_or(EMPTY_BOUNDS))
            .collect();

        let leaf_count = (bounds.len() + LEAF_SIZE - 1) / LEAF_SIZE;
        let mut nodes = Vec::with_capacity(leaf_count.saturating_mul(2).max(1));
        build_node(&mut nodes, &bounds, 0, bounds.len());

        Self {
            bounds,
            nodes,
            spans: Vec::new(),
        }
    }

    /// 查询与 `[top, bottom]` 闭区间相交的可见实例下标范围。
    ///
    /// 返回的 `Vec<Range<u32>>` 严格升序且互不重叠，保持原始绘制顺序；
    /// 相邻不可见实例数 `<= 8` 的范围会被合并以减少 draw call。
    #[allow(dead_code)]
    pub fn visible(&self, top: f32, bottom: f32) -> Vec<Range<u32>> {
        let mut out = Vec::new();
        self.visible_into(top, bottom, &mut out);
        out
    }

    /// 复用调用方缓冲区查询可见实例下标范围，避免每帧堆分配。
    pub fn visible_into(&self, top: f32, bottom: f32, out: &mut Vec<Range<u32>>) {
        out.clear();
        if top.is_nan() || bottom.is_nan() || top > bottom {
            return;
        }
        if !self.spans.is_empty() {
            for &(start, end, min_y, max_y) in &self.spans {
                if start < end && min_y <= max_y && max_y >= top && min_y <= bottom {
                    push_range(out, start, end);
                }
            }
            return;
        }
        if self.nodes.is_empty() {
            return;
        }

        // 按 u32 下标二分至 LEAF_SIZE，树深不超过 27；64 槽位栈足够且无堆分配。
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let idx = stack[sp] as usize;
            let node = self.nodes[idx];

            // 空子树（全部无效）或与视口完全不相交，整棵剪枝。
            if node.min_y > node.max_y || node.max_y < top || node.min_y > bottom {
                continue;
            }

            // 快速路径：整个节点无无效实例且完全落在视口内。
            if node.all_valid && node.min_y >= top && node.max_y <= bottom {
                push_range(out, node.start, node.end);
                continue;
            }

            if node.right == 0 {
                let mut i = node.start as usize;
                let end = node.end as usize;
                while i < end {
                    let (y0, y1) = self.bounds[i];
                    if y0 <= y1 && y1 >= top && y0 <= bottom {
                        let run_start = i as u32;
                        i += 1;
                        while i < end {
                            let (ny0, ny1) = self.bounds[i];
                            if ny0 <= ny1 && ny1 >= top && ny0 <= bottom {
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        push_range(out, run_start, i as u32);
                    } else {
                        i += 1;
                    }
                }
            } else {
                // 先压右后压左，确保先弹出左子节点以维持下标升序。
                stack[sp] = node.right;
                stack[sp + 1] = (idx + 1) as u32;
                sp += 2;
            }
        }
    }
}

#[inline]
fn quad_y_bounds(q: &Quad) -> Option<(f32, f32)> {
    let y = q.rect[1];
    let h = q.rect[3];
    if !y.is_finite() || !h.is_finite() {
        return None;
    }
    let y2 = y + h;
    if !y2.is_finite() {
        return None;
    }
    if y <= y2 {
        Some((y, y2))
    } else {
        Some((y2, y))
    }
}

#[inline]
fn push_range(out: &mut Vec<Range<u32>>, start: u32, end: u32) {
    if start >= end {
        return;
    }
    if let Some(last) = out.last_mut() {
        if start <= last.end.saturating_add(MERGE_GAP) {
            if end > last.end {
                last.end = end;
            }
            return;
        }
    }
    out.push(start..end);
}

fn build_node(nodes: &mut Vec<Node>, bounds: &[(f32, f32)], start: usize, end: usize) -> usize {
    let idx = nodes.len();
    nodes.push(Node {
        start: start as u32,
        end: end as u32,
        min_y: f32::INFINITY,
        max_y: f32::NEG_INFINITY,
        right: 0,
        all_valid: true,
    });

    if end - start <= LEAF_SIZE {
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut all_valid = true;
        for &(y0, y1) in &bounds[start..end] {
            if y0 <= y1 {
                if y0 < min_y {
                    min_y = y0;
                }
                if y1 > max_y {
                    max_y = y1;
                }
            } else {
                all_valid = false;
            }
        }
        nodes[idx] = Node {
            start: start as u32,
            end: end as u32,
            min_y,
            max_y,
            right: 0,
            all_valid,
        };
        return idx;
    }

    let mid = start + (end - start) / 2;
    let left_idx = build_node(nodes, bounds, start, mid);
    debug_assert_eq!(left_idx, idx + 1);
    let right_idx = build_node(nodes, bounds, mid, end);

    let left = nodes[left_idx];
    let right = nodes[right_idx];
    nodes[idx] = Node {
        start: start as u32,
        end: end as u32,
        min_y: left.min_y.min(right.min_y),
        max_y: left.max_y.max(right.max_y),
        right: right_idx as u32,
        all_valid: left.all_valid && right.all_valid,
    };
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_quad(y: f32, h: f32) -> Quad {
        Quad {
            rect: [0.0, y, 100.0, h],
            uv: [0.0; 4],
            color: [1.0; 4],
            border: [0.0; 4],
            params: [0.0; 4],
        }
    }

    fn brute_force(quads: &[Quad], top: f32, bottom: f32) -> Vec<Range<u32>> {
        if top.is_nan() || bottom.is_nan() || top > bottom {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, q) in quads.iter().enumerate() {
            let Some((y0, y1)) = quad_y_bounds(q) else {
                continue;
            };
            if y1 >= top && y0 <= bottom {
                let idx = i as u32;
                push_range(&mut out, idx, idx + 1);
            }
        }
        out
    }

    fn assert_strictly_sorted_disjoint(ranges: &[Range<u32>]) {
        for r in ranges {
            assert!(r.start < r.end, "empty or inverted range: {r:?}");
        }
        for w in ranges.windows(2) {
            assert!(
                w[0].end + MERGE_GAP < w[1].start,
                "ranges should have been merged or are out of order: {:?}, {:?}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn empty_and_invalid_viewport() {
        let empty = CullIndex::new(&[]);
        assert!(empty.visible(0.0, 100.0).is_empty());

        let idx = CullIndex::new(&[make_quad(0.0, 10.0), make_quad(20.0, 10.0)]);
        assert!(idx.visible(50.0, 10.0).is_empty());
        assert!(idx.visible(f32::NAN, 10.0).is_empty());
        assert!(idx.visible(0.0, f32::NAN).is_empty());
    }

    #[test]
    fn boundary_negative_and_zero_height() {
        let quads = vec![
            make_quad(-30.0, 10.0), // [-30, -20]
            make_quad(0.0, 10.0),   // [0, 10]
            make_quad(10.0, 0.0),   // [10, 10] 零高度水平线
            make_quad(30.0, -10.0), // [20, 30] 负高度
            make_quad(100.0, 5.0),  // [100, 105]
        ];
        let idx = CullIndex::new(&quads);

        let r = idx.visible(10.0, 20.0);
        assert_eq!(r, vec![1..4]);

        let all = idx.visible(f32::NEG_INFINITY, f32::INFINITY);
        assert_eq!(all, vec![0..5]);

        let neg = idx.visible(-25.0, -21.0);
        assert_eq!(neg, vec![0..1]);

        let miss = idx.visible(50.0, 99.0);
        assert!(miss.is_empty());
    }

    #[test]
    fn merge_gap_boundary() {
        // 不可见间隔恰好为 8：应合并
        let mut quads_merge = vec![make_quad(1000.0, 10.0); 10];
        quads_merge[0] = make_quad(0.0, 10.0);
        quads_merge[9] = make_quad(0.0, 10.0);
        let idx_merge = CullIndex::new(&quads_merge);
        assert_eq!(idx_merge.visible(0.0, 10.0), vec![0..10]);

        // 不可见间隔为 9：不应合并
        let mut quads_split = vec![make_quad(1000.0, 10.0); 11];
        quads_split[0] = make_quad(0.0, 10.0);
        quads_split[10] = make_quad(0.0, 10.0);
        let idx_split = CullIndex::new(&quads_split);
        assert_eq!(idx_split.visible(0.0, 10.0), vec![0..1, 10..11]);
    }

    #[test]
    fn grouped_background_and_text_preserves_order() {
        // 先 200 个背景，再 200 个文字，两者 y 范围交错但分组存储
        let mut quads = Vec::with_capacity(400);
        for i in 0..200 {
            quads.push(make_quad(i as f32 * 20.0, 18.0));
        }
        for i in 0..200 {
            quads.push(make_quad(i as f32 * 20.0 + 2.0, 14.0));
        }

        let idx = CullIndex::new(&quads);
        let got = idx.visible(1000.0, 1100.0);
        let expected = brute_force(&quads, 1000.0, 1100.0);
        assert_strictly_sorted_disjoint(&got);
        assert_eq!(got, expected);
        // 应返回两段：背景段在前，文字段在后
        assert_eq!(got.len(), 2);
        assert!(got[0].end < 200);
        assert!(got[1].start >= 200);
    }

    #[test]
    fn non_finite_quads_do_not_corrupt_neighbors() {
        let mut quads = Vec::with_capacity(150);
        for i in 0..150 {
            quads.push(make_quad(i as f32 * 10.0, 8.0));
        }
        quads[0] = make_quad(f32::NAN, 10.0);
        quads[63] = make_quad(f32::INFINITY, 10.0);
        quads[64] = make_quad(10.0, f32::NAN);
        quads[120] = make_quad(f32::NEG_INFINITY, 10.0);

        let idx = CullIndex::new(&quads);
        for (top, bottom) in [
            (0.0, 100.0),
            (600.0, 700.0),
            (1100.0, 1300.0),
            (f32::NEG_INFINITY, f32::INFINITY),
        ] {
            let got = idx.visible(top, bottom);
            let expected = brute_force(&quads, top, bottom);
            assert_strictly_sorted_disjoint(&got);
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn unsorted_and_giant_spanning_quad_match_brute_force() {
        let n = 10_000usize;
        let mut quads = Vec::with_capacity(n + 1);
        // 下标 0 为整篇文档纸张背景，跨度极长
        quads.push(make_quad(0.0, 200_000.0));

        // 伪随机打乱 y 坐标（确定性 LCG，不引入外部依赖）
        let mut seed: u64 = 0x1234_5678_9abc_def0;
        for _ in 0..n {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let y = ((seed >> 33) % 200_000) as f32;
            let h = 10.0 + ((seed >> 20) % 24) as f32;
            quads.push(make_quad(y, h));
        }

        let idx = CullIndex::new(&quads);
        for window in [
            (0.0, 800.0),
            (50_000.0, 50_800.0),
            (199_500.0, 201_000.0),
            (100_000.0, 100_000.0),
        ] {
            let got = idx.visible(window.0, window.1);
            let expected = brute_force(&quads, window.0, window.1);
            assert_strictly_sorted_disjoint(&got);
            assert_eq!(got, expected);
            assert_eq!(got[0].start, 0, "paper background quad must remain first");
        }
    }
}
