//! 借贷关系源于 kemu-counterpart-generator 6ba498defca17d933904d15d95cc993f67373b6a。
//! GPL-3.0，许可全文见 tests/fixtures/counterpart_golden/LICENSE。
use crate::closing::{clean, equity};
use anyhow::Result;
use rusqlite::Connection;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
    time::{Duration, Instant},
};
mod allocation;
pub mod jobs;
mod judge;
#[derive(Deserialize)]
pub struct Rules {
    pairs: Vec<(String, String)>,
    pub income: BTreeSet<String>,
}
pub static RULES: LazyLock<Rules> =
    LazyLock::new(|| serde_json::from_str(include_str!("rules.json")).unwrap());
#[derive(Clone, Default, Debug)]
pub struct Line {
    pub id: i64,
    pub verified: bool,
    pub name: String,
    pub dr: i64,
    pub cr: i64,
    pub party: String,
    pub memo: String,
    pub code: String,
    pub day: String,
}
impl Line {
    pub fn net(&self) -> i64 {
        self.dr - self.cr
    }
    pub fn valid(&self) -> bool {
        (self.dr == 0) != (self.cr == 0) && !self.name.is_empty()
    }
}
pub fn lines(c: &Connection, v: &str) -> Result<Vec<Line>> {
    let mut q=c.prepare_cached("SELECT id,name,ifnull(dr,0),ifnull(cr,0),party,memo,code,day,dims,EXISTS(SELECT 1 FROM closing z WHERE z.id=entries.id AND z.amt<>0 AND z.amt=ifnull(entries.dr,0)-ifnull(entries.cr,0) AND z.manual=0) FROM entries WHERE v=? AND k='J' ORDER BY id")?;
    let result = q
        .query_map([v], |r| {
            let mut party = crate::importer::dims::decode(&r.get::<_, String>(4)?).into_owned();
            if party.is_empty() {
                let dims: String = r.get(8)?;
                if let Some(x) = crate::importer::dims::parts(&dims).find(|s| s.starts_with("项目"))
                {
                    party = crate::importer::dims::decode(x).into_owned()
                };
            }
            Ok(Line {
                id: r.get(0)?,
                verified: r.get(9)?,
                name: r.get(1)?,
                dr: r.get(2)?,
                cr: r.get(3)?,
                party,
                memo: r.get(5)?,
                code: r.get(6)?,
                day: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(result)
}
fn standard(a: &Line, b: &Line) -> bool {
    let (x, y) = if a.dr != 0 {
        (clean(&a.name), clean(&b.name))
    } else {
        (clean(&b.name), clean(&a.name))
    };
    let exact = ["利润分配", "本年利润", "未分配利润"]
        .iter()
        .any(|s| x.contains(s) || y.contains(s));
    RULES.pairs.iter().any(|(d, c)| {
        if exact {
            x == d && y == c
        } else {
            x.contains(d) && y.contains(c)
        }
    })
}
fn conflict(a: &Line, b: &Line) -> bool {
    !a.party.is_empty() && !b.party.is_empty() && a.party != b.party
}
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub i: usize,
    pub j: usize,
    pub a: i64,
    pub b: i64,
    pub why: &'static str,
}
// 所有候选均为同一方向的绝对值。20条以内深搜，更多候选折半，按原顺序保留首解。
pub fn subset(v: &[i64], target: i64, end: Instant) -> Option<Vec<usize>> {
    if Instant::now() >= end || v.is_empty() {
        return None;
    }
    if v.iter().map(|&x| x as i128).sum::<i128>() == target as i128 {
        return Some((0..v.len()).collect());
    }
    fn dfs(v: &[i64], k: usize, t: i64, path: &mut Vec<usize>, end: Instant) -> bool {
        if t == 0 {
            return true;
        }
        for i in k..v.len() {
            if Instant::now() >= end {
                return false;
            }
            if v[i] <= t {
                path.push(i);
                if dfs(v, i + 1, t - v[i], path, end) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = vec![];
    if v.len() <= 20 {
        return dfs(v, 0, target, &mut path, end).then_some(path);
    }
    if let Some(i) = v.iter().position(|&x| x == target) {
        return Some(vec![i]);
    }
    let mid = v.len() / 2;
    let mut left = BTreeMap::new();
    // 逐层压缩相同金额，防止重复候选产生指数级重复解。
    for (start, stop) in [(0, mid), (mid, v.len())] {
        let mut sums = BTreeMap::from([(0, Vec::new())]);
        for i in start..stop {
            if Instant::now() >= end {
                return None;
            }
            let mut extra = vec![];
            for (&n, p) in &sums {
                if Instant::now() >= end {
                    return None;
                }
                if v[i] > target - n {
                    continue;
                }
                let mut ids = p.clone();
                ids.push(i);
                let t = n + v[i];
                if t == target {
                    return Some(ids);
                }
                if let Some(base) = left.get(&(target - t)) {
                    let mut a: Vec<usize> = Vec::clone(base);
                    a.extend(ids);
                    return Some(a);
                }
                extra.push((t, ids))
            }
            for (n, p) in extra {
                sums.entry(n).or_insert(p);
            }
        }
        left = sums;
    }
    None
}
type Plan = Vec<Vec<usize>>;
type Scores = [Option<i64>; 3];
pub fn winner_until(scores: &[Scores], end: Instant) -> Option<usize> {
    (0..scores.len()).find(|&i| {
        Instant::now() < end
            && (0..scores.len()).all(|j| {
                Instant::now() < end
                && (i == j
                    || (0..3)
                        .filter(
                            |&k| matches!((scores[i][k],scores[j][k]),(Some(a),Some(b)) if a>b+500),
                        )
                        .count()
                        >= 2)
            })
    })
}
fn groups(r: &[Line], end: Instant) -> Plan {
    let all = vec![(0..r.len()).collect::<Vec<_>>()];
    if r.len() < 4 || r.iter().map(|x| x.net() as i128).sum::<i128>() != 0 {
        return all;
    }
    let (red, blue): (Vec<_>, Vec<_>) = (0..r.len()).partition(|&i| r[i].dr < 0 || r[i].cr < 0);
    if !red.is_empty()
        && !blue.is_empty()
        && red.iter().map(|&i| r[i].net() as i128).sum::<i128>() == 0
    {
        return vec![red, blue];
    }
    let mut parts = vec![];
    let (mut start, mut sum) = (0, 0i128);
    for (i, x) in r.iter().enumerate() {
        sum += x.net() as i128;
        if sum == 0 {
            parts.push((start..=i).collect::<Vec<_>>());
            start = i + 1
        }
    }
    let mut plans = vec![parts];
    if plans[0] != all {
        plans.push(all.clone())
    }
    for by_party in [true, false] {
        let mut map = BTreeMap::<&str, Vec<usize>>::new();
        for (i, x) in r.iter().enumerate() {
            map.entry(if by_party { &x.party } else { &x.memo })
                .or_default()
                .push(i)
        }
        if map.len() < 2 || map.contains_key("") {
            continue;
        }
        let mut p = map.into_values().collect::<Plan>();
        p.sort();
        if p.iter()
            .all(|g| g.iter().map(|&i| r[i].net() as i128).sum::<i128>() == 0)
        {
            if by_party {
                return p;
            }
            if !plans.contains(&p) {
                plans.push(p)
            }
        }
    }
    if plans.len() <= 2 && r.iter().map(|x| &x.memo).collect::<BTreeSet<_>>().len() == 1 {
        return plans.remove(0);
    }
    judge::decide(r, plans, end)
}
pub fn split(r: &[Line], ms: u64) -> Vec<Edge> {
    let end = Instant::now()
        .checked_add(Duration::from_millis(ms))
        .unwrap_or_else(Instant::now);
    let mut out = vec![];
    let mut rem = r
        .iter()
        .map(|x| if x.valid() { x.net() } else { 0 })
        .collect::<Vec<_>>();
    let has_equity = r.iter().any(|x| equity(&x.name));
    if !has_equity
        && r.len() > 4
        && r.iter().all(Line::valid)
        && rem.iter().map(|&n| n as i128).sum::<i128>() == 0
    {
        for side in [1, -1] {
            let mut unique = rem.iter().enumerate().filter(|(_, x)| x.signum() == side);
            if let Some((i, _)) = unique.next() {
                if unique.next().is_none() && Instant::now() < end {
                    return (0..r.len())
                        .filter(|&j| j != i)
                        .map(|j| Edge {
                            i,
                            j,
                            a: -rem[j],
                            b: rem[j],
                            why: if conflict(&r[i], &r[j]) {
                                "辅助对象冲突待核实"
                            } else {
                                "单侧唯一核对"
                            },
                        })
                        .collect();
                }
            }
        }
    }
    if !has_equity && r.iter().any(|x| !x.party.is_empty()) && r.iter().all(Line::valid) {
        if let Some(pairs) = allocation::objects(r, end) {
            return pairs;
        }
    }
    let checked = has_equity && r.iter().all(|x| x.verified);
    let mut plans = if checked {
        vec![(0..r.len()).collect()]
    } else if has_equity {
        let tags = crate::closing::detect(
            r,
            end.saturating_duration_since(Instant::now()).as_millis() as u64,
        );
        let (a, b): (Vec<_>, Vec<_>) = (0..r.len()).partition(|&i| tags[i].0 != 0);
        let (annual, rest): (Vec<_>, Vec<_>) =
            b.into_iter().partition(|&i| tags[i].1 == "年度权益转账");
        if let [i, j] = annual[..] {
            out.push(Edge {
                i,
                j,
                a: rem[i],
                b: rem[j],
                why: "年度利润结转",
            });
            rem[i] = 0;
            rem[j] = 0;
            vec![a, rest]
        } else {
            vec![a, annual, rest]
        }
    } else {
        groups(r, end)
    };
    // 有权益行时第一组才是已确认的损益结转，剩余待核组不能再次按净额结转。
    for (index, g) in plans.iter_mut().enumerate() {
        if g.is_empty() {
            continue;
        }
        let total = g.iter().map(|&i| rem[i] as i128).sum::<i128>();
        let eq = g
            .iter()
            .filter(|&&i| equity(&r[i].name))
            .copied()
            .collect::<Vec<_>>();
        if index == 0
            && eq.len() > 1
            && total == 0
            && g.iter()
                .all(|&i| equity(&r[i].name) || crate::closing::income(&r[i].name))
        {
            if let Some(pairs) = allocation::closing_sides(r, g, end, checked) {
                out.extend(pairs);
                for &i in g.iter() {
                    rem[i] = 0
                }
                continue;
            }
        }
        if index == 0
            && eq.len() == 1
            && total == 0
            && (checked || Instant::now() < end)
            && g.iter()
                .all(|&i| equity(&r[i].name) || crate::closing::income(&r[i].name))
        {
            let j = eq[0];
            for &i in g.iter() {
                if i != j && rem[i] != 0 {
                    out.push(Edge {
                        i,
                        j,
                        a: rem[i],
                        b: -rem[i],
                        why: "结转损益规则",
                    });
                    rem[i] = 0
                }
            }
            rem[j] = 0;
            continue;
        }
        // 精确的标准关系先于一般组合，只有原始借贷不等才启用一分容差。
        g.sort_by_key(|&i| (rem[i] < 0, std::cmp::Reverse(rem[i].unsigned_abs())));
        let ambiguous = !eq.is_empty()
            && g.iter()
                .any(|&i| !equity(&r[i].name) && !crate::closing::income(&r[i].name))
            && g.len() > 2;
        'steps: for pass in 0..4 {
            for &i in g.iter() {
                if Instant::now() >= end {
                    break 'steps;
                }
                if rem[i] == 0 {
                    continue;
                }
                let mut candidates = vec![];
                for &j in g.iter() {
                    if Instant::now() >= end {
                        break 'steps;
                    }
                    if rem[j] == 0
                        || rem[i].signum() == rem[j].signum()
                        || pass < 3 && conflict(&r[i], &r[j])
                    {
                        continue;
                    }
                    if pass == 0 && !standard(&r[i], &r[j]) {
                        continue;
                    }
                    candidates.push(j)
                }
                candidates.sort_by_key(|&j| {
                    (
                        !r[i].party.is_empty() && r[i].party != r[j].party,
                        !r[i].memo.is_empty() && r[i].memo != r[j].memo,
                        r[i].dr.signum() != 0 && r[j].dr != 0 || r[i].cr != 0 && r[j].cr != 0,
                    )
                });
                let t = rem[i].abs();
                let values = candidates.iter().map(|&j| rem[j].abs()).collect::<Vec<_>>();
                if pass <= 1 {
                    if let Some(ids) = subset(&values, t, end) {
                        for k in ids {
                            let j = candidates[k];
                            let b = rem[j];
                            out.push(Edge {
                                i,
                                j,
                                a: -b,
                                b,
                                why: if ambiguous {
                                    "汇总归属待核实"
                                } else if pass == 0 {
                                    "标准模板"
                                } else {
                                    "精确组合"
                                },
                            });
                            rem[i] += b;
                            rem[j] = 0
                        }
                    }
                } else if pass == 2 && total != 0 {
                    if let Some(&j) = candidates
                        .iter()
                        .find(|&&j| (rem[j].abs() - t).abs() <= 100)
                    {
                        out.push(Edge {
                            i,
                            j,
                            a: rem[i],
                            b: rem[j],
                            why: "一分容差，保留原值",
                        });
                        rem[i] = 0;
                        rem[j] = 0
                    }
                } else if pass == 3 {
                    for j in candidates {
                        if rem[i] == 0 || Instant::now() >= end {
                            break;
                        }
                        let a = rem[i].signum() * rem[i].abs().min(rem[j].abs());
                        out.push(Edge {
                            i,
                            j,
                            a,
                            b: -a,
                            why: if !r[i].party.is_empty() && r[i].party == r[j].party {
                                "辅助对象核对"
                            } else {
                                "余额分配待核"
                            },
                        });
                        rem[i] -= a;
                        rem[j] += a
                    }
                }
            }
        }
    }
    for (i, n) in rem.into_iter().enumerate() {
        if n != 0 || !r[i].valid() {
            out.push(Edge {
                i,
                j: i,
                a: n,
                b: 0,
                why: if Instant::now() >= end {
                    "搜索超时待核"
                } else {
                    "剩余或辅助冲突待核"
                },
            })
        }
    }
    out
}
