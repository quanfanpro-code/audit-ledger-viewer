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
mod search;
pub const SPLIT_MS: u64 = 30_000;
#[cfg(test)]
mod tests;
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
    pub party_kind: String,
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
            let dims: String = r.get(8)?;
            let party_kind = crate::importer::dims::parts(&dims)
                .filter_map(|s| s.split_once(':'))
                .find(|(k, v)| {
                    matches!(*k, "供应商" | "客户") && crate::importer::dims::decode(v) == party
                })
                .map(|(k, _)| k.to_owned())
                .unwrap_or_default();
            if party.is_empty() {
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
                party_kind,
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
    if exact {
        return RULES.pairs.iter().any(|(d, c)| x == d && y == c);
    }
    // 批量匹配时只查借方名称命中的模板，关键词按字面量处理。
    static DEBITS: LazyLock<regex::RegexSet> = LazyLock::new(|| {
        regex::RegexSet::new(RULES.pairs.iter().map(|(d, _)| regex::escape(d))).unwrap()
    });
    DEBITS
        .matches(x)
        .into_iter()
        .any(|i| y.contains(&RULES.pairs[i].1))
}
fn priority(a: &Line, b: &Line) -> (bool, bool, bool) {
    (
        !a.party.is_empty() && a.party != b.party,
        !a.memo.is_empty() && a.memo != b.memo,
        (a.dr != 0) == (b.dr != 0),
    )
}
fn conflict(a: &Line, b: &Line) -> bool {
    !a.party.is_empty()
        && !b.party.is_empty()
        && a.party != b.party
        && (a.party_kind.is_empty() || b.party_kind.is_empty() || a.party_kind == b.party_kind)
}
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub i: usize,
    pub j: usize,
    pub a: i64,
    pub b: i64,
    pub why: &'static str,
}
pub fn subset(v: &[i64], target: i64, end: Instant) -> Option<Vec<usize>> {
    search::one(v, target, 0, end)
}
type Plan = Vec<Vec<usize>>;
type Scores = [Option<i64>; 3];
pub fn winner_until(scores: &[Scores], end: Instant) -> Option<usize> {
    let beats = |i: usize, j: usize| {
        (0..3)
            .filter(|&k| matches!((scores[i][k],scores[j][k]),(Some(a),Some(b)) if a>b+500))
            .count()
            >= 2
    };
    // 全面胜者在任何两两淘汰顺序下都会留下，最后仍须逐个复核。
    let mut best = 0;
    for i in 1..scores.len() {
        if Instant::now() >= end {
            return None;
        }
        if !beats(best, i) {
            best = i
        }
    }
    (!scores.is_empty()
        && (0..scores.len()).all(|j| Instant::now() < end && (j == best || beats(best, j))))
    .then_some(best)
}
fn groups(r: &[Line], end: Instant) -> Plan {
    let all = vec![(0..r.len()).collect::<Vec<_>>()];
    if r.len() < 4
        || !r.iter().all(Line::valid)
        || r.iter().map(|x| x.net() as i128).sum::<i128>() != 0
    {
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
        // 先让所有行尝试精确配对。整组平衡时，不用两笔相反的一分尾差替代原金额。
        g.sort_by_key(|&i| (rem[i] < 0, std::cmp::Reverse(rem[i].unsigned_abs())));
        let ambiguous = !eq.is_empty() && g.len() > 2;
        'steps: for tolerance in [0, 100] {
            if tolerance != 0 && total == 0 {
                break;
            }
            for template in [true, false] {
                for single in [true, false] {
                    for &i in g.iter() {
                        if Instant::now() >= end {
                            break 'steps;
                        }
                        if rem[i] == 0 || (single && rem[i] < 0) {
                            continue;
                        }
                        let t = rem[i].abs();
                        let mut candidates = vec![];
                        for (position, &j) in g.iter().enumerate() {
                            if position % 128 == 0 && Instant::now() >= end {
                                break 'steps;
                            }
                            if rem[j] == 0 || rem[i].signum() == rem[j].signum() {
                                continue;
                            }
                            let value = rem[j].abs();
                            if value > t.saturating_add(tolerance)
                                || (single && t.abs_diff(value) > tolerance as u64)
                                || conflict(&r[i], &r[j])
                            {
                                continue;
                            }
                            if template && !standard(&r[i], &r[j]) {
                                continue;
                            }
                            candidates.push(j);
                        }
                        if candidates.is_empty() {
                            continue;
                        }
                        candidates.sort_by_key(|&j| priority(&r[i], &r[j]));
                        let ids = if single {
                            vec![0]
                        } else {
                            let values =
                                candidates.iter().map(|&j| rem[j].abs()).collect::<Vec<_>>();
                            let matched = if tolerance == 0 {
                                subset(&values, t, end)
                            } else {
                                search::one(&values, t, tolerance, end)
                            };
                            let Some(ids) = matched else { continue };
                            ids
                        };
                        for &k in &ids {
                            let j = candidates[k];
                            let b = rem[j];
                            let a = if ids.len() == 1 { rem[i] } else { -b };
                            out.push(Edge {
                                i,
                                j,
                                a,
                                b,
                                why: if ambiguous {
                                    "汇总归属待核实"
                                } else if tolerance > 0 {
                                    "一分容差，保留原值"
                                } else if template {
                                    "标准模板"
                                } else {
                                    "精确组合"
                                },
                            });
                            rem[i] -= a;
                            rem[j] = 0;
                        }
                        if rem[i] != 0 {
                            out.push(Edge {
                                i,
                                j: i,
                                a: rem[i],
                                b: 0,
                                why: "容差尾差待核",
                            });
                            rem[i] = 0;
                        }
                    }
                }
            }
        }
        let rest = g
            .iter()
            .copied()
            .filter(|&i| rem[i] != 0)
            .collect::<Vec<_>>();
        if rest.is_empty() {
            continue;
        }
        // 同摘要下只沿合法借贷关系分摊，必须把所有剩余行的容量用尽。
        if !has_equity
            && total == 0
            && !r[rest[0]].memo.is_empty()
            && rest.iter().all(|&i| r[i].memo == r[rest[0]].memo)
        {
            if let Some(edges) = judge::flow(r, &rest, end, None) {
                out.extend(edges);
                for &i in &rest {
                    rem[i] = 0
                }
                continue;
            }
        }
        for &i in &rest {
            if Instant::now() >= end {
                break;
            }
            if rem[i] <= 0 {
                continue;
            }
            let mut credits = rest
                .iter()
                .copied()
                .filter(|&j| rem[j] < 0)
                .collect::<Vec<_>>();
            credits.sort_by_key(|&j| priority(&r[i], &r[j]));
            for j in credits {
                if rem[i] == 0 || Instant::now() >= end {
                    break;
                }
                let a = rem[i].min(-rem[j]);
                out.push(Edge {
                    i,
                    j,
                    a,
                    b: -a,
                    why: if !ambiguous && !r[i].party.is_empty() && r[i].party == r[j].party {
                        "辅助对象核对"
                    } else {
                        "余额分配待核"
                    },
                });
                rem[i] -= a;
                rem[j] += a;
            }
        }
    }
    for (i, n) in rem.into_iter().enumerate() {
        if n != 0 || !r[i].valid() {
            out.push(Edge {
                i,
                j: i,
                a: if r[i].valid() { n } else { r[i].net() },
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
