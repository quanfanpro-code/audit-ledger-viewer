//! 折半搜索只保存金额与原行位图。完整分组和寻找一个可行组合共用有符号剪枝。
use std::time::Instant;

const MAX_CANDIDATE_POOL_SIZE: usize = 36;
pub(super) const MITM_ITERATION_LIMIT: usize = 300_000;

fn bounds(v: &[i64]) -> (i128, i128) {
    v.iter().fold((0, 0), |(lo, hi), &x| {
        (lo + x.min(0) as i128, hi + x.max(0) as i128)
    })
}

// None 表示没搜完，不能把已经找到的部分分组拿去投票。
fn enumerate(
    v: &[i64],
    range: (i128, i128),
    left: &mut usize,
    end: Instant,
    mut visit: impl FnMut(i128, u64, &mut usize) -> Option<bool>,
) -> Option<bool> {
    let mut remaining_min = vec![0i128; v.len() + 1];
    let mut remaining_max = remaining_min.clone();
    for i in (0..v.len()).rev() {
        remaining_min[i] = remaining_min[i + 1] + v[i].min(0) as i128;
        remaining_max[i] = remaining_max[i + 1] + v[i].max(0) as i128;
    }
    let mut stack = vec![(0, 0i128, 0u64)];
    while let Some((i, sum, mask)) = stack.pop() {
        *left = left.checked_sub(1)?;
        if *left % 256 == 0 && Instant::now() >= end {
            return None;
        }
        if sum + remaining_min[i] > range.1 || sum + remaining_max[i] < range.0 {
            continue;
        }
        // 每个子集只入栈一次，不为每个“跳过”再建一个节点。
        if (range.0..=range.1).contains(&sum) && visit(sum, mask, left)? {
            return Some(true);
        }
        for j in (i..v.len()).rev() {
            stack.push((j + 1, sum + v[j] as i128, mask | (1 << j)));
        }
    }
    Some(false)
}

fn matches(v: &[i64], low: i128, high: i128, all: bool, end: Instant) -> Option<Vec<u64>> {
    // 先按较大半区的叶子数拒绝超预算输入，任意行数都不会移位溢出。
    let mid = v.len() / 2;
    if Instant::now() >= end
        || v.len() - mid > MITM_ITERATION_LIMIT.ilog2() as usize
        || v.len() > MAX_CANDIDATE_POOL_SIZE
    {
        return None;
    }
    let (a, b) = v.split_at(mid);
    let range = |other: &[i64]| {
        let (min, max) = bounds(other);
        (low - max, high - min)
    };
    let mut budget = MITM_ITERATION_LIMIT;
    let mut sums = Vec::new();
    enumerate(a, range(b), &mut budget, end, |n, m, _| {
        sums.push((n, m));
        Some(false)
    })?;
    if sums.is_empty() {
        return Some(vec![]);
    }
    sums.sort_unstable_by_key(|x| x.0);
    if Instant::now() >= end {
        return None;
    }
    // 单解搜索给两个半区各自的预算。完整分组还要计入全部拼接结果，始终共用总额。
    if !all {
        budget = MITM_ITERATION_LIMIT;
    }
    let mut result = vec![];
    enumerate(b, range(a), &mut budget, end, |n, m, left| {
        let start = sums.partition_point(|x| x.0 < low - n);
        for &(x, k) in &sums[start..] {
            if x > high - n {
                break;
            }
            *left = left.checked_sub(1)?;
            let mask = k | (m << mid);
            if mask.count_ones() >= if all { 2 } else { 1 } {
                result.push(mask);
                if !all {
                    return Some(true);
                }
            }
        }
        Some(false)
    })?;
    (Instant::now() < end).then_some(result)
}

pub(super) fn balanced(v: &[i64], end: Instant) -> Option<Vec<u64>> {
    matches(v, 0, 0, true, end)
}
pub(super) fn one(v: &[i64], target: i64, tolerance: i64, end: Instant) -> Option<Vec<usize>> {
    if v.is_empty() || Instant::now() >= end {
        return None;
    }
    let low = target as i128 - tolerance as i128;
    let high = target as i128 + tolerance as i128;
    let fits = |n| (low..=high).contains(&n);
    if fits(v.iter().map(|&x| x as i128).sum()) {
        return Some((0..v.len()).collect());
    }
    if let Some(i) = v.iter().position(|&x| fits(x as i128)) {
        return Some(vec![i]);
    }
    let signed = v.iter().any(|&x| x < 0);
    let mut ids = (0..v.len())
        .filter(|&i| signed || v[i] as i128 <= high)
        .collect::<Vec<_>>();
    if ids.len() > MAX_CANDIDATE_POOL_SIZE {
        // 截取组合池前，用一次线性扫描保住尾部的两笔精确解。
        let mut seen = std::collections::HashMap::new();
        for &i in &ids {
            if let Some(j) = target.checked_sub(v[i]).and_then(|n| seen.get(&n)) {
                return Some(vec![*j, i]);
            }
            seen.entry(v[i]).or_insert(i);
        }
        ids.sort_by_key(|&i| std::cmp::Reverse(v[i].unsigned_abs()));
        ids.truncate(MAX_CANDIDATE_POOL_SIZE);
    }
    let amounts = ids.iter().map(|&i| v[i]).collect::<Vec<_>>();
    let (min, max) = bounds(&amounts);
    if max < low || min > high {
        return None;
    }
    if !signed && amounts.iter().min().is_some_and(|&n| 2 * n as i128 > high) {
        return None;
    }
    let mut gcd = 0;
    for &x in &amounts {
        let mut n = x.unsigned_abs();
        while n != 0 {
            (gcd, n) = (n, gcd % n)
        }
    }
    if gcd != 0 && high - high.rem_euclid(gcd as i128) < low {
        return None;
    }
    let mask = if amounts.len() <= 16 {
        let mut found = None;
        let mut budget = MITM_ITERATION_LIMIT;
        enumerate(&amounts, (low, high), &mut budget, end, |_, m, _| {
            if m == 0 {
                return Some(false);
            }
            found = Some(m);
            Some(true)
        })?;
        found?
    } else {
        *matches(&amounts, low, high, false, end)?.first()?
    };
    Some(
        ids.into_iter()
            .enumerate()
            .filter_map(|(i, id)| (mask & (1 << i) != 0).then_some(id))
            .collect(),
    )
}
