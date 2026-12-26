use super::*;
use regex::Regex;
use std::collections::VecDeque;
static ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(合同|订单|发票)(?:编号|号码|号)\s*[:：]?\s*([A-Za-z0-9_./-]+)").unwrap()
});
static UNIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:支付|代付|付款给|收到|收取|向|付|[，,;； ]|^)([\p{Han}A-Za-z0-9]{1,40}?(?:公司|工厂|中心|事务所))").unwrap()
});
static MONTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:(20\d{2})年)?(1[0-2]|0?[1-9])月|(20\d{2})[-/](1[0-2]|0?[1-9])").unwrap()
});
static ACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("支付|付款|收到|收取|计提|预提|办理|所属期|本月|本期|业务|处理|[^a-zA-Z0-9\\p{Han}]")
        .unwrap()
});
fn mask(s: &str, patterns: &[&str]) -> u32 {
    patterns.iter().enumerate().fold(0, |n, (i, p)| {
        if p.split('|').any(|x| s.contains(x)) {
            n | (1 << i)
        } else {
            n
        }
    })
}
struct Evidence {
    ids: BTreeSet<String>,
    objects: BTreeSet<String>,
    periods: BTreeSet<String>,
    business: u32,
    actions: u32,
    text: Vec<char>,
    special: bool,
}
impl Evidence {
    fn new(s: &str) -> Self {
        let s = if s.chars().count() > 2000 { "" } else { s };
        let ids = ID.find_iter(s).map(|m| m.as_str().to_uppercase()).collect();
        let objects = UNIT
            .captures_iter(s)
            .map(|m| m[1].to_owned())
            .collect::<BTreeSet<_>>();
        let periods = MONTH.find_iter(s).map(|m| m.as_str().to_string()).collect();
        let mut text = MONTH.replace_all(&ID.replace_all(s, ""), "").into_owned();
        for obj in &objects {
            text = text.replace(obj, "")
        }
        for (pattern, to) in [
            ("设备采购|购置设备|购买设备", "设备"),
            ("职工工资|员工薪酬|薪酬|薪资", "工资"),
        ] {
            for w in pattern.split('|') {
                text = text.replace(w, to)
            }
        }
        let text = ACTION
            .replace_all(&text, "")
            .trim_matches('款')
            .chars()
            .collect();
        let business = mask(
            s,
            &[
                "设备|机器|机床",
                "工资|薪酬|薪资",
                "货款|材料款|商品采购",
                "办公费|办公用品",
                "成本",
                "折旧",
                "摊销",
                "所得税",
                "增值税",
                "利息",
                "租金|租赁",
                "进项税",
            ],
        );
        let actions = mask(
            s,
            &[
                "冲销|冲回|红冲",
                "计提|预提",
                "收到|收取|收回",
                "支付|付款|缴纳|代付",
                "维修|修理|保养",
                "采购|购置|购买",
            ],
        );
        Self {
            ids,
            objects,
            periods,
            business,
            actions,
            text,
            special: mask(s, &["代付|汇总|合并|批量"]) != 0,
        }
    }
    fn compare(&self, b: &Self, end: Instant) -> Option<i64> {
        let a = self;
        let incompatible = |x: u32, y: u32| x != 0 && y != 0 && x & y == 0;
        let differs = |x: &BTreeSet<String>, y: &BTreeSet<String>| {
            !x.is_empty() && !y.is_empty() && x.is_disjoint(y)
        };
        if differs(&a.ids, &b.ids)
            || differs(&a.periods, &b.periods)
            || differs(&a.objects, &b.objects) && !a.special && !b.special
            || incompatible(a.business, b.business)
            || incompatible(a.actions, b.actions)
        {
            return Some(-10000);
        }
        if a.text.is_empty() || b.text.is_empty() {
            return None;
        }
        if a.text == b.text {
            return Some(10000);
        }
        let grams = |v: &[char]| v.windows(2).map(|t| (t[0], t[1])).collect::<BTreeSet<_>>();
        let x = grams(&a.text);
        let y = grams(&b.text);
        let overlap = 20000 * x.intersection(&y).count() / (x.len() + y.len()).max(1);
        // 最长连续公共片段及两端剩余片段，保持原始词序。
        let mut matched = 0;
        let mut todo = vec![(&a.text[..], &b.text[..])];
        while let Some((x, y)) = todo.pop() {
            let mut best = (0, 0, 0);
            let mut lengths = vec![0; y.len() + 1];
            for (i, ch) in x.iter().enumerate() {
                if Instant::now() >= end {
                    return None;
                }
                for j in (0..y.len()).rev() {
                    let n = if *ch == y[j] { lengths[j] + 1 } else { 0 };
                    lengths[j + 1] = n;
                    if n > best.0 {
                        best = (n, i + 1, j + 1)
                    }
                }
            }
            let (n, i, j) = best;
            if n == 0 {
                continue;
            }
            matched += n;
            if i > n && j > n {
                todo.push((&x[..i - n], &y[..j - n]))
            }
            if i < x.len() && j < y.len() {
                todo.push((&x[i..], &y[j..]))
            }
        }
        let shared = !a.ids.is_disjoint(&b.ids)
            || !a.objects.is_disjoint(&b.objects)
            || !a.periods.is_disjoint(&b.periods);
        let mut score = (overlap + 20000 * matched / (a.text.len() + b.text.len())) / 2;
        if a.business & b.business != 0 && overlap >= 5000 {
            score = score.max(if shared { 9000 } else { 7400 })
        }
        if !shared && a.business & b.business == 0 && x != y {
            score = score.min(6500)
        }
        if a.objects.is_empty() != b.objects.is_empty() {
            score = score.min(7600)
        }
        Some(score as i64)
    }
}
// 用剩余容量反向改配，避免一条分录占完另一条唯一能用的对方。
pub(super) fn capacity(r: &[Line], g: &[usize], end: Instant) -> bool {
    let n = g.len();
    if n > 256 {
        return false;
    }
    let mut cap = vec![vec![0i64; n + 2]; n + 2];
    for (i, &idx) in g.iter().enumerate() {
        let v = r[idx].net();
        if v < 0 {
            cap[i][n + 1] = -v;
            continue;
        }
        cap[n][i] = v;
        for (j, &k) in g.iter().enumerate() {
            if Instant::now() >= end {
                return false;
            }
            if r[k].net() < 0 && standard(&r[idx], &r[k]) {
                cap[i][j] = v
            }
        }
    }
    loop {
        let mut prev = vec![usize::MAX; n + 2];
        prev[n] = n;
        let mut q = VecDeque::from([n]);
        while let Some(i) = q.pop_front() {
            if Instant::now() >= end {
                return false;
            }
            for (j, &v) in cap[i].iter().enumerate() {
                if v > 0 && prev[j] == usize::MAX {
                    prev[j] = i;
                    q.push_back(j)
                }
            }
            if prev[n + 1] != usize::MAX {
                break;
            }
        }
        if prev[n + 1] == usize::MAX {
            return cap[n].iter().all(|&v| v == 0);
        }
        let mut v = i64::MAX;
        let mut j = n + 1;
        while j != n {
            let i = prev[j];
            v = v.min(cap[i][j]);
            j = i
        }
        j = n + 1;
        while j != n {
            let i = prev[j];
            cap[i][j] -= v;
            cap[j][i] += v;
            j = i
        }
    }
}
pub(super) fn decide(r: &[Line], mut plans: Vec<Plan>, end: Instant) -> Plan {
    let base = plans[0].clone();
    if r.len() > 256 || Instant::now() >= end {
        return base;
    }
    let mut evidence = vec![];
    for x in r {
        if Instant::now() >= end {
            return base;
        }
        evidence.push(Evidence::new(&x.memo))
    }
    let mut rel = vec![vec![None; r.len()]; r.len()];
    for i in 0..r.len() {
        for j in i + 1..r.len() {
            if Instant::now() >= end {
                return base;
            }
            rel[i][j] = evidence[i].compare(&evidence[j], end)
        }
    }
    // 对候选组检查金额、证据和完整覆盖。未完成的搜索不能投票。
    if r.len() <= 14 {
        let full = (1usize << r.len()) - 1;
        let mut choices = vec![vec![]; r.len()];
        for mask in 1..full {
            if Instant::now() >= end {
                return base;
            }
            if mask.count_ones() < 2 {
                continue;
            }
            let g = (0..r.len())
                .filter(|i| mask & (1 << i) != 0)
                .collect::<Vec<_>>();
            if g.iter().map(|&i| r[i].net() as i128).sum::<i128>() != 0 {
                continue;
            }
            let coherent = g.iter().enumerate().all(|(k, &i)| {
                g[k + 1..]
                    .iter()
                    .all(|&j| rel[i][j].is_some_and(|n| n >= 7200))
            });
            if coherent || capacity(r, &g, end) {
                choices[g[0]].push((mask, g))
            }
        }
        let mut todo = vec![(full, vec![])];
        while let Some((left, path)) = todo.pop() {
            if Instant::now() >= end {
                return base;
            }
            if left == 0 {
                if !plans.contains(&path) {
                    plans.push(path)
                }
                continue;
            }
            for (g, ids) in &choices[left.trailing_zeros() as usize] {
                if left & g == *g {
                    let mut next = path.clone();
                    next.push(ids.clone());
                    todo.push((left ^ g, next))
                }
            }
        }
    }
    let mut scores = vec![];
    for plan in &plans {
        let (mut links, mut count, mut den, mut similar) = (0, 0, 0, Some(10000));
        for g in plan {
            links += g.windows(2).filter(|w| w[0] + 1 == w[1]).count() as i64;
            count += g.len() as i64 - 1;
            let (mut total, mut good, mut known) = (0, 0, false);
            for (k, &i) in g.iter().enumerate() {
                for &j in &g[k + 1..] {
                    if Instant::now() >= end {
                        return base;
                    }
                    if let Some(s) = rel[i][j] {
                        known = true;
                        similar = similar.map(|old: i64| old.min(s))
                    }
                    if r[i].net().signum() != r[j].net().signum() {
                        total += 1;
                        if standard(&r[i], &r[j]) {
                            good += 1
                        }
                    }
                }
            }
            if !known {
                similar = None
            }
            if good > 0 && capacity(r, g, end) {
                den += 10000 * good * g.len() as i64 / total.max(1);
            }
        }
        scores.push([
            Some(10000 * links / count.max(1)),
            similar,
            Some(den / r.len() as i64),
        ])
    }
    let Some(best) = winner_until(&scores, end) else {
        return base;
    };
    if plans[best].len() > 1 {
        plans.swap_remove(best)
    } else {
        base
    }
}
