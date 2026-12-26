use super::{parse, Card, Sheet};
use anyhow::{bail, ensure, Result};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

pub type Totals = BTreeMap<String, (i128, i128)>;

pub fn add(totals: &mut Totals, code: String, dr: i64, cr: i64) {
    let v = totals.entry(code).or_default();
    v.0 += i128::from(dr);
    v.1 += i128::from(cr);
}

// 沿用试算的科目编码前缀规则。先剔除上级，再忽略双方均无发生额的科目。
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
    for pair in codes.windows(2) {
        if pair[1].starts_with(&pair[0]) {
            amounts.remove(&pair[0]);
        }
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
    let Ok(year) = card.year.parse::<i64>() else {
        bail!("{}", parse::MISSING)
    };
    ensure!((1900..=2199).contains(&year), "请核对年份");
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
    let mut adjustments = BTreeSet::new();
    let mut extra = Totals::new();
    let mut source = "序时账";
    for k in [kind, other] {
        let mut rows = stmt.query((k, base + 1, base + 99))?;
        while let Some(row) = rows.next()? {
            let p: i64 = row.get(0)?;
            if p > base + 12 {
                let raw: String = row.get(1)?;
                adjustments.insert(
                    raw.get(4..)
                        .unwrap_or("")
                        .trim_start_matches('-')
                        .to_owned(),
                );
                add(&mut extra, row.get(2)?, row.get(3)?, row.get(4)?);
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
        !months.is_empty(),
        "未找到 {year} 年配套序时账，请手动填写 6 位截止年月"
    );
    let monthly = leaves(c, s, card, false)?;
    let annual = if has("累计借") {
        leaves(c, s, card, true)?
    } else {
        monthly.clone()
    };
    let mut combined = Totals::new();
    let mut hits = Vec::new();
    for (i, (p, mut month)) in months.into_iter().enumerate() {
        month.retain(|_, v| *v != (0, 0));
        let december = p == base + 12;
        for (code, (dr, cr)) in month.iter().chain(extra.iter().filter(|_| december)) {
            let v = combined.entry(code.clone()).or_default();
            v.0 += dr;
            v.1 += cr;
        }
        combined.retain(|_, v| *v != (0, 0));
        let single = !monthly.is_empty() && monthly == month;
        if single {
            hits.push((p, false))
        }
        // 只有一个月的资料时，两种区间相同，按单月认定。
        if (i > 0 || !single || december && !extra.is_empty())
            && !annual.is_empty()
            && annual == combined
        {
            hits.push((p, true))
        }
    }
    ensure!(
        !hits.is_empty(),
        "{year} 年余额表发生额与{source}核对不一致，请核对表内容或手动填写截止年月"
    );
    ensure!(
        hits.len() == 1,
        "{year} 年有多个期间或口径与发生额相符，请手动填写截止年月并核对年度累计设置"
    );
    let (p, cumulative) = hits[0];
    if p == base + 12 && !adjustments.is_empty() {
        let cover = if cumulative {
            adjustments.into_iter().collect::<Vec<_>>().join("、")
        } else {
            "12".to_owned()
        };
        ensure!(
            card.cover.is_empty() || card.cover == cover,
            "调整期覆盖与发生额不一致，请核对已含调整期和截止年月"
        );
        card.cover = cover;
    }
    card.period = p.to_string();
    card.cumulative = cumulative;
    let from = if s.file.contains(&card.year) {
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
