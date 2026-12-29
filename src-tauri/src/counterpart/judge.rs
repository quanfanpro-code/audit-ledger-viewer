use super::*;
use regex::Regex;
use std::collections::VecDeque;
#[test]
fn 摘要身份与套话边界() {
    let score = |a: &str, b: &str| {
        Evidence::new(a).compare(&Evidence::new(b), Instant::now() + Duration::from_secs(1))
    };
    for (a, b) in [
        ("计提2026年9月职工工资", "预提2026-09所属期员工薪酬"),
        ("购置设备合同号ＨＴ－００１", "设备进项税合同编号HT-001"),
        ("2026年10月1日支付9月工资", "2026-11-02支付9月工资"),
        ("支付9月工资", "支付2026年09月工资"),
    ] {
        assert!(score(a, b) >= Some(7200), "{a} {b}");
    }
    for (a, b) in [
        ("支付甲公司设备维修款", "支付甲公司设备采购款"),
        ("设备合同号HT-001 合同号HT-002", "设备合同号HT-002"),
        ("计提2025年9月工资", "计提2026年9月工资"),
        ("支付甲公司工资", "支付乙公司工资"),
    ] {
        assert_eq!(score(a, b), Some(-10000));
    }
    assert_eq!(score("支付", "收到"), None);
    assert_eq!(score("本期业务处理", "本月业务处理"), None);
    assert_eq!(score("合同号A-1", "合同号A-2"), Some(-10000));
    assert_eq!(score("计提工资", "支付工资"), Some(-10000));
    assert_eq!(score("支付工资", "支付货款"), Some(-10000));
    assert!(score("办理蓝色标牌更换", "办理绿色标牌更换") < Some(7200));
    assert_eq!(
        score("办理园区蓝色标识牌制作", "园区蓝色标识牌制作办理"),
        Some(10000)
    );
    assert_eq!(score(&"设备".repeat(1001), "设备"), None);
    assert!(score("代付甲公司设备款", "代付乙公司设备款").is_some_and(|n| (0..7200).contains(&n)));
}
static ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(合同|订单|发票)(?:编号|号码|号)\s*:?\s*([A-Za-z0-9][A-Za-z0-9_./-]*)").unwrap()
});
static UNIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:支付|代付|付款给|收到|收取|向|付|[,; ]|^)([一-鿿A-Za-z0-9]{1,40}?(?:公司|工厂|中心|事务所))").unwrap()
});
static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"20[0-9]{2}年[0-9]{1,2}月[0-9]{1,2}日|20[0-9]{2}[-/][0-9]{1,2}[-/][0-9]{1,2}")
        .unwrap()
});
static MONTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:(20[0-9]{2})年)?(1[0-2]|0?[1-9])月|(20[0-9]{2})[-/](1[0-2]|0?[1-9])").unwrap()
});
static ACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("支付|付款|收到|收取|计提|预提|办理|所属期|本月|本期|业务|处理").unwrap()
});
static BUSINESS: LazyLock<regex::RegexSet> = LazyLock::new(|| {
    regex::RegexSet::new([
        "设备|机器|机床",
        "工资|薪酬|薪资",
        "货款|材料款|商品采购",
        "办公费|办公用品",
        "结转.{0,6}成本|成本结转",
        "折旧",
        "摊销",
        "所得税",
        "增值税",
        "利息",
        "租金|租赁",
        "进项税",
    ])
    .unwrap()
});
static ACTIONS: LazyLock<regex::RegexSet> = LazyLock::new(|| {
    regex::RegexSet::new([
        "冲销|冲回|红冲",
        "计提|预提",
        "收到|收取|收回",
        "支付|付款|缴纳|代付|^付",
        "维修|修理|保养",
        "采购|购置|购买",
    ])
    .unwrap()
});

pub(super) fn normalized(s: &str) -> std::borrow::Cow<'_, str> {
    icu_normalizer::ComposingNormalizer::new_nfkc().normalize(s.trim())
}
const EQUIPMENT: u32 = 1;
const INPUT_TAX: u32 = 1 << 11;
const REPAIR: u32 = 1 << 4;
const BUY: u32 = 1 << 5;
struct Evidence {
    ids: BTreeMap<String, BTreeSet<String>>,
    objects: BTreeSet<String>,
    periods: BTreeSet<(Option<u16>, u8)>,
    business: u32,
    actions: u32,
    text: Vec<char>,
    special: bool,
}
impl Evidence {
    fn new(raw: &str) -> Self {
        let norm = normalized(raw);
        let s = if norm.chars().count() > 2000
            || ["nan", "none", "<na>"]
                .iter()
                .any(|v| norm.eq_ignore_ascii_case(v))
        {
            ""
        } else {
            &norm
        };
        let mut ids = BTreeMap::<_, BTreeSet<_>>::new();
        for m in ID.captures_iter(s) {
            ids.entry(m[1].to_owned())
                .or_default()
                .insert(m[2].to_ascii_uppercase());
        }
        let objects = UNIT
            .captures_iter(s)
            .map(|m| m[1].to_owned())
            .collect::<BTreeSet<_>>();
        let without_dates = DATE.replace_all(s, "");
        let mut periods = BTreeSet::new();
        let strip_month = |text: &str, mut periods: Option<&mut BTreeSet<_>>| {
            MONTH
                .replace_all(text, |m: &regex::Captures| {
                    let hit = m.get(0).unwrap();
                    let tail = &text[hit.end()..];
                    if m.get(3).is_some()
                        && tail.starts_with(|c: char| c == '-' || c == '/' || c.is_ascii_digit())
                        || m.get(2).is_some()
                            && tail.split_once('日').is_some_and(|(d, _)| {
                                (1..=2).contains(&d.len()) && d.bytes().all(|x| x.is_ascii_digit())
                            })
                    {
                        return hit.as_str().to_owned();
                    }
                    let year = m
                        .get(1)
                        .or(m.get(3))
                        .and_then(|x| x.as_str().parse::<u16>().ok());
                    if let Some(out) = periods.as_deref_mut() {
                        out.insert((
                            year,
                            m.get(2)
                                .or(m.get(4))
                                .unwrap()
                                .as_str()
                                .parse::<u8>()
                                .unwrap(),
                        ));
                    }
                    String::new()
                })
                .into_owned()
        };
        strip_month(&without_dates, Some(&mut periods));
        let mut text = strip_month(&ID.replace_all(&without_dates, ""), None);
        for obj in &objects {
            text = text.replace(obj, "")
        }
        for (pattern, to) in [
            ("设备采购|购置设备|购买设备", "设备"),
            ("职工工资|员工薪酬|薪酬|薪资", "工资"),
        ] {
            for word in pattern.split('|') {
                text = text.replace(word, to)
            }
        }
        let cleaned = ACTION.replace_all(&text, "");
        let text = cleaned
            .strip_prefix('付')
            .unwrap_or(&cleaned)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .trim_matches('款')
            .chars()
            .collect();
        let mask = |set: &regex::RegexSet| set.matches(s).into_iter().fold(0, |n, i| n | (1 << i));
        Self {
            ids,
            objects,
            periods,
            text,
            business: mask(&BUSINESS),
            actions: mask(&ACTIONS),
            special: ["代付", "汇总", "合并", "批量"]
                .iter()
                .any(|w| s.contains(w)),
        }
    }
    fn compare(&self, b: &Self, end: Instant) -> Option<i64> {
        let a = self;
        let different = !a.objects.is_empty() && !b.objects.is_empty() && a.objects != b.objects;
        if a.ids
            .iter()
            .any(|(kind, ns)| b.ids.get(kind).is_some_and(|v| v != ns))
            || !a.periods.is_empty()
                && !b.periods.is_empty()
                && !a.periods.iter().any(|(y, m)| {
                    b.periods
                        .iter()
                        .any(|(z, n)| m == n && (y.is_none() || z.is_none() || y == z))
                })
            || different && !a.special && !b.special
        {
            return Some(-10000);
        }
        if a.text.is_empty() || b.text.is_empty() {
            return None;
        }
        let main = |v| {
            if v & EQUIPMENT != 0 {
                v & !INPUT_TAX
            } else {
                v
            }
        };
        let (ab, bb) = (main(a.business), main(b.business));
        let disjoint = |x, y| x != 0 && y != 0 && x & y == 0;
        if disjoint(ab, bb)
            || disjoint(a.actions, b.actions)
            || a.actions & BUY != 0 && b.actions & REPAIR != 0
            || b.actions & BUY != 0 && a.actions & REPAIR != 0
        {
            return Some(-10000);
        }
        let shared = a
            .ids
            .iter()
            .any(|(kind, ns)| b.ids.get(kind).is_some_and(|v| !ns.is_disjoint(v)))
            || !a.objects.is_disjoint(&b.objects)
            || !a.periods.is_disjoint(&b.periods);
        let grams = |v: &[char]| {
            v.windows(v.len().min(2))
                .map(|x| (x[0], x.get(1).copied()))
                .collect::<BTreeSet<_>>()
        };
        let (x, y) = (grams(&a.text), grams(&b.text));
        let overlap = 2.0 * x.intersection(&y).count() as f64 / (x.len() + y.len()) as f64;
        let order = sequence_ratio(&a.text, &b.text, end)?;
        let mut score = (order + overlap) / 2.;
        if ab != 0 && ab == bb && overlap >= 0.5 {
            score = score.max(if shared { 0.8 } else { 0.74 })
        }
        if shared
            && ab & bb != 0
            && (overlap >= 0.5
                || ab & bb & EQUIPMENT != 0 && (a.business | b.business) & INPUT_TAX != 0)
        {
            score = score.max(0.9)
        }
        if !shared && ab & bb == 0 && x != y {
            score = score.min(0.65)
        }
        if a.objects.is_empty() != b.objects.is_empty() {
            score = score.min(0.76)
        }
        if different {
            score = score.min(0.55)
        }
        Some((score * 10000.).round() as i64)
    }
}

// 与 SequenceMatcher(autojunk=False) 一致，等长时先取左串最早位置，再取右串最早位置。
fn sequence_ratio(a: &[char], b: &[char], end: Instant) -> Option<f64> {
    if a == b {
        return Some(1.);
    }
    let mut matched = 0;
    let mut todo = vec![(a, b)];
    while let Some((x, y)) = todo.pop() {
        let mut best = (0, 0, 0);
        let mut lengths = vec![0; y.len() + 1];
        for (i, ch) in x.iter().enumerate() {
            if Instant::now() >= end {
                return None;
            }
            let mut prev = 0;
            for (j, c) in y.iter().enumerate() {
                let n = if ch == c { prev + 1 } else { 0 };
                prev = std::mem::replace(&mut lengths[j + 1], n);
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
    Some(2. * matched as f64 / (a.len() + b.len()) as f64)
}
// 用剩余容量反向改配，避免一条分录占完另一条唯一能用的对方。
pub(super) fn flow(
    r: &[Line],
    g: &[usize],
    end: Instant,
    legal: Option<&[Vec<bool>]>,
) -> Option<Vec<Edge>> {
    let n = g.len();
    if n == 0
        || n > 256
        || g.iter().any(|&i| !r[i].valid())
        || g.iter().map(|&i| r[i].net() as i128).sum::<i128>() != 0
    {
        return None;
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
                return None;
            }
            if r[k].net() < 0
                && !conflict(&r[idx], &r[k])
                && match legal {
                    Some(edges) => edges[idx.min(k)][idx.max(k)],
                    None => standard(&r[idx], &r[k]),
                }
            {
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
                return None;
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
            if cap[n].iter().any(|&v| v != 0) {
                return None;
            }
            let mut out = vec![];
            for (i, &a) in g.iter().enumerate() {
                if r[a].net() <= 0 {
                    continue;
                }
                for (j, &b) in g.iter().enumerate() {
                    let amount = cap[j][i];
                    if amount > 0 {
                        out.push(Edge {
                            i: a,
                            j: b,
                            a: amount,
                            b: -amount,
                            why: "标准关系容量核对",
                        })
                    }
                }
            }
            return Some(out);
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
// 只有完整方案可参与比较。先按第一条尚未覆盖的行选组，再检查剩余每行是否仍有去处。
fn cover(
    choices: &[Plan],
    used: &mut [bool],
    path: &mut Plan,
    plans: &mut Vec<Plan>,
    budget: &mut usize,
    end: Instant,
) -> Option<()> {
    if Instant::now() >= end {
        return None;
    }
    let Some(first) = used.iter().position(|&v| !v) else {
        *budget = budget.checked_sub(used.len())?;
        plans.push(path.clone());
        return Some(());
    };
    for i in first..used.len() {
        if used[i] {
            continue;
        }
        let mut found = false;
        for g in &choices[i] {
            *budget = budget.checked_sub(1)?;
            if g.iter().all(|&j| !used[j]) {
                found = true;
                break;
            }
        }
        if !found {
            return Some(());
        }
    }
    for g in &choices[first] {
        *budget = budget.checked_sub(1)?;
        if g.iter().any(|&j| used[j]) {
            continue;
        }
        for &j in g {
            used[j] = true
        }
        path.push(g.clone());
        cover(choices, used, path, plans, budget, end)?;
        path.pop();
        for &j in g {
            used[j] = false
        }
    }
    Some(())
}

pub(super) fn decide(r: &[Line], mut plans: Vec<Plan>, end: Instant) -> Plan {
    let base = plans[0].clone();
    let n = r.len();
    if n > 256 || Instant::now() >= end || !r.iter().all(Line::valid) {
        return base;
    }
    let evidence = r.iter().map(|x| Evidence::new(&x.memo)).collect::<Vec<_>>();
    if r.iter()
        .zip(&evidence)
        .filter(|(_, ev)| !ev.text.is_empty() || !ev.ids.is_empty())
        .map(|(x, _)| normalized(&x.memo))
        .collect::<BTreeSet<_>>()
        .len()
        < 2
    {
        return base;
    }
    let mut rel = vec![vec![None; n]; n];
    let mut legal = vec![vec![false; n]; n];
    let mut adj = vec![vec![]; n];
    let mut any_standard = false;
    for i in 0..n {
        for j in i + 1..n {
            if Instant::now() >= end {
                return base;
            }
            let score = evidence[i].compare(&evidence[j], end);
            rel[i][j] = score;
            legal[i][j] = r[i].net().signum() != r[j].net().signum() && standard(&r[i], &r[j]);
            any_standard |= legal[i][j];
            if score != Some(-10000) && (legal[i][j] || score >= Some(7200)) {
                adj[i].push(j);
                adj[j].push(i);
            }
        }
    }
    let mut choices = vec![vec![]; n];
    let mut seen = vec![false; n];
    let mut budget = search::MITM_ITERATION_LIMIT;
    let mut supported = BTreeMap::new();
    for i in 0..n {
        if seen[i] {
            continue;
        }
        let mut todo = vec![i];
        let mut pool = vec![];
        while let Some(j) = todo.pop() {
            if std::mem::replace(&mut seen[j], true) {
                continue;
            }
            pool.push(j);
            todo.extend(&adj[j]);
        }
        if pool.len() < 2 {
            continue;
        }
        pool.sort_unstable();
        let values = pool.iter().map(|&j| r[j].net()).collect::<Vec<_>>();
        let Some(parts) = search::balanced(&values, end) else {
            return base;
        };
        for mask in parts {
            let size = mask.count_ones() as usize;
            let Some(left) = budget.checked_sub(size * size) else {
                return base;
            };
            budget = left;
            let g = pool
                .iter()
                .enumerate()
                .filter_map(|(k, &j)| (mask & (1 << k) != 0).then_some(j))
                .collect::<Vec<_>>();
            let coherent = g
                .iter()
                .enumerate()
                .all(|(k, &a)| g[k + 1..].iter().all(|&b| rel[a][b] >= Some(7200)));
            if coherent
                || *supported
                    .entry(g.clone())
                    .or_insert_with(|| flow(r, &g, end, Some(&legal)).is_some())
            {
                for &j in &g {
                    choices[j].push(g.clone())
                }
            }
        }
    }
    if cover(
        &choices,
        &mut vec![false; n],
        &mut vec![],
        &mut plans,
        &mut budget,
        end,
    )
    .is_none()
    {
        return base;
    }
    plans.sort_unstable();
    plans.dedup();
    let mut scores = vec![];
    for plan in &plans {
        let (mut links, mut count, mut den, mut similar) = (0, 0, 0, Some(10000));
        for g in plan {
            if Instant::now() >= end {
                return base;
            }
            links += g.windows(2).filter(|w| w[0] + 1 == w[1]).count() as i64;
            count += g.len() as i64 - 1;
            let (mut total, mut good, mut known) = (0, 0, false);
            for (k, &i) in g.iter().enumerate() {
                for &j in &g[k + 1..] {
                    if let Some(s) = rel[i][j] {
                        known = true;
                        similar = similar.map(|old: i64| old.min(s))
                    }
                    if r[i].net().signum() != r[j].net().signum() {
                        total += 1;
                        good += legal[i][j] as i64
                    }
                }
            }
            if !known {
                similar = None
            }
            if good > 0
                && *supported
                    .entry(g.clone())
                    .or_insert_with(|| flow(r, g, end, Some(&legal)).is_some())
            {
                den += 10000 * good * g.len() as i64 / total;
            }
        }
        scores.push([
            Some(10000 * links / count.max(1)),
            similar,
            any_standard.then_some(den / n as i64),
        ]);
    }
    match winner_until(&scores, end) {
        Some(i) if plans[i].len() > 1 => plans.swap_remove(i),
        _ => base,
    }
}
