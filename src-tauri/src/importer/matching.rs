use super::{parse, Card, Sheet};
use anyhow::{ensure, Result};
use rusqlite::Connection;
use std::collections::BTreeMap;

pub type Totals = BTreeMap<String, (i128, i128)>;

pub fn add(totals: &mut Totals, code: String, dr: i64, cr: i64) {
    let v = totals.entry(code).or_default();
    v.0 += i128::from(dr);
    v.1 += i128::from(cr);
}

// 沿用试算的科目层级规则。先剔除上级，再忽略双方均无发生额的科目。
fn leaves(c: &Connection, s: &Sheet, card: &Card, cumulative: bool) -> Result<Totals> {
    let mut amounts = Totals::new();
    let mut probe = card.clone();
    probe.cumulative = cumulative;
    parse::stage(
        c,
        s,
        &probe,
        0,
        &mut String::new(),
        &mut String::new(),
        Some(&mut amounts),
    )?;
    let codes = amounts.keys().cloned().collect::<Vec<_>>();
    for parent in crate::db::balance::parents(codes.iter().map(String::as_str)) {
        amounts.remove(parent);
    }
    amounts.retain(|_, v| *v != (0, 0));
    Ok(amounts)
}

pub fn fill(c: &Connection, s: &Sheet, card: &mut Card) -> Result<()> {
    let has = |key: &str| card.fields.iter().any(|v| v == key);
    if !card.period.trim().is_empty() || has("期间") {
        return Ok(());
    }
    if let Some(j) = card.fields.iter().position(|k| k == "日期") {
        if s.rows
            .iter()
            .skip(card.header + card.depth - 1)
            .any(|r| r.get(j).is_some_and(|v| !v.trim().is_empty()))
        {
            return Ok(());
        }
    }
    let inferred = card.year.trim().is_empty();
    let years = if inferred {
        let mut stmt = c.prepare(
            "SELECT p/100 FROM stage WHERE k IN ('J','A')
            UNION SELECT p/100 FROM entries WHERE k IN ('J','A')",
        )?;
        let years = stmt
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        years
    } else {
        vec![card
            .year
            .parse::<i64>()
            .map_err(|_| anyhow::anyhow!("请核对年份"))?]
    };
    let monthly = leaves(c, s, card, false)?;
    let annual = if has("累计借") {
        leaves(c, s, card, true)?
    } else {
        monthly.clone()
    };
    let mut matches = vec![];
    for year in years {
        ensure!((1900..=2199).contains(&year), "请核对年份");
        let (hits, source) = year_hits(c, card, year, &monthly, &annual, inferred)?;
        matches.extend(hits.into_iter().map(|hit| (year, source, hit)));
    }
    ensure!(!matches.is_empty(), "{}", parse::MISSING);
    ensure!(
        matches.len() == 1,
        "有多个期间或口径与发生额相符，请手动填写截止年月并核对年度累计设置"
    );
    let (year, source, (p, cumulative, cover)) = matches.pop().unwrap();
    if !cover.is_empty() {
        card.cover = cover;
    }
    card.period = p.to_string();
    card.cumulative = cumulative;
    let from = if inferred {
        "序时账候选年度"
    } else if s.file.contains(&card.year) {
        "文件名"
    } else if s.sheet.contains(&card.year) {
        "工作表名"
    } else {
        "表头标题"
    };
    let mode = if cumulative { "年度累计" } else { "单月" };
    card.matched = format!("已结合{from} {year} 年并与{source}核对匹配为 {p}（{mode}）");
    Ok(())
}

fn year_hits(
    c: &Connection,
    card: &Card,
    year: i64,
    monthly: &Totals,
    annual: &Totals,
    inferred: bool,
) -> Result<(Vec<(i64, bool, String)>, &'static str)> {
    let has = |key: &str| card.fields.iter().any(|v| v == key);
    let base = year * 100;
    let (kind, other) = if card.kind == "H" {
        ("A", "J")
    } else {
        ("J", "A")
    };
    // 同类同期间只取本批，避免重复计算。主账和辅助账不能叠加。
    let mut stmt = c.prepare(
        "WITH data AS (
        SELECT p,rawp,code,dr,cr FROM stage WHERE k=?1 AND p BETWEEN ?2 AND ?3
        UNION ALL
        SELECT p,rawp,code,dr,cr FROM entries e WHERE k=?1 AND p BETWEEN ?2 AND ?3
        AND NOT EXISTS(SELECT 1 FROM scope s WHERE s.k=e.k AND s.rawp=e.rawp))
        SELECT p,rawp,code,coalesce(sum(dr),0),coalesce(sum(cr),0) FROM data GROUP BY p,rawp,code",
    )?;
    let mut months = BTreeMap::<i64, Totals>::new();
    let mut extra = BTreeMap::<String, Totals>::new();
    let mut source = "序时账";
    for k in [kind, other] {
        let mut rows = stmt.query((k, base + 1, base + 99))?;
        while let Some(row) = rows.next()? {
            let p: i64 = row.get(0)?;
            if p > base + 12 {
                let raw: String = row.get(1)?;
                let tag = raw[4..].trim_start_matches('-').to_string();
                add(
                    extra.entry(tag).or_default(),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                );
            } else {
                add(
                    months.entry(p).or_default(),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                );
            }
        }
        if !months.is_empty() || !extra.is_empty() {
            source = if k == "A" {
                "辅助明细账"
            } else {
                "序时账"
            };
            break;
        }
    }
    ensure!(
        inferred || !months.is_empty(),
        "未找到 {year} 年配套序时账，请手动填写 6 位截止年月"
    );
    let mut combined = Totals::new();
    let mut hits = Vec::new();
    for (i, (p, mut month)) in months.into_iter().enumerate() {
        month.retain(|_, v| *v != (0, 0));
        let december = p == base + 12;
        for (code, (dr, cr)) in &month {
            let v = combined.entry(code.clone()).or_default();
            v.0 += dr;
            v.1 += cr;
        }
        combined.retain(|_, v| *v != (0, 0));
        for (cumulative, target, base) in [(false, monthly, &month), (true, annual, &combined)] {
            if target.is_empty() || !cumulative && has("累计借") && !has("借") && p % 100 != 1 {
                continue;
            }
            if cumulative && i == 0 && *target == month && !monthly.is_empty() {
                continue;
            }
            if !december || extra.is_empty() {
                if target == base {
                    hits.push((p, cumulative, String::new()))
                }
                continue;
            }
            // 只用独立金额证据确定每个调整期。不能唯一识别时交由用户指定。
            let mut rest = target.clone();
            let subtract = |dst: &mut Totals, src: &Totals| {
                for (k, (d, t)) in src {
                    let x = dst.entry(k.clone()).or_default();
                    x.0 -= d;
                    x.1 -= t;
                }
                dst.retain(|_, v| *v != (0, 0));
            };
            subtract(&mut rest, base);
            let mut included = vec![];
            let mut unresolved = extra.clone();
            while !unresolved.is_empty() {
                let known = unresolved.iter().find_map(|(tag, amounts)| {
                    for (k, (d, t)) in amounts {
                        for side in [0, 1] {
                            let value = |x: &(i128, i128)| if side == 0 { x.0 } else { x.1 };
                            let n = value(&(*d, *t));
                            if n == 0 {
                                continue;
                            }
                            let left = rest.get(k).map(value).unwrap_or(0);
                            let (mut lo, mut hi) = (0, 0);
                            for (other, lines) in &unresolved {
                                if other != tag {
                                    let x = lines.get(k).map(value).unwrap_or(0);
                                    lo += x.min(0);
                                    hi += x.max(0)
                                }
                            }
                            if !(lo..=hi).contains(&left) {
                                return Some((tag.clone(), true));
                            }
                            if !(lo..=hi).contains(&(left - n)) {
                                return Some((tag.clone(), false));
                            }
                        }
                    }
                    None
                });
                let Some((tag, yes)) = known else { break };
                let amounts = unresolved.remove(&tag).unwrap();
                if yes {
                    subtract(&mut rest, &amounts);
                    included.push(tag)
                }
            }
            if rest.is_empty() && unresolved.is_empty() {
                included.sort();
                let cover = if included.is_empty() {
                    "12".into()
                } else {
                    included.join("、")
                };
                if card.cover.is_empty() || card.cover == cover {
                    hits.push((p, cumulative, cover))
                }
            }
        }
    }
    ensure!(
        inferred || !hits.is_empty(),
        "{year} 年余额表发生额与{source}核对不一致，请核对调整期覆盖及表内容或手动填写截止年月"
    );
    // 同一张表的两组发生额均核平，只有一个截止月。
    if has("借")
        && has("累计借")
        && hits.len() == 2
        && hits[0].0 == hits[1].0
        && hits[0].2 == hits[1].2
    {
        hits.retain(|(_, annual, _)| *annual);
    }
    Ok((hits, source))
}
