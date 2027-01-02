// 反向余额重分类与四组对抵 — 移植自 workflow.py。
// 只作用于账龄结果：先按转入科目方向重算反向余额（保留来源），再按四组对抵，
// 对抵按实际账龄从老到新扣减；原报表净额不变，重分类不回写原账。

use super::engine::{Entry, PartyResult as AgingResult};
use super::money;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 四组重分类对抵组合。
pub const PAIRS: [(&str, &str); 4] = [
    ("应收账款", "预收账款"),
    ("预付账款", "应付账款"),
    ("其他应收款", "其他应付款"),
    ("合同资产", "合同负债"),
];

pub fn opposite(name: &str) -> Option<&'static str> {
    for (a, b) in PAIRS {
        if name == a {
            return Some(b);
        }
        if name == b {
            return Some(a);
        }
    }
    None
}

pub fn rule_of(name: &str) -> Option<(&'static str, bool)> {
    match name {
        "应收账款" => Some(("1122", true)),
        "预付账款" => Some(("1123", true)),
        "其他应收款" => Some(("1221", true)),
        "合同资产" => Some(("1486", true)),
        "应付账款" => Some(("2202", false)),
        "预收账款" => Some(("2203", false)),
        "其他应付款" => Some(("2241", false)),
        "合同负债" => Some(("2204", false)),
        _ => None,
    }
}

/// 重分类记录：展示原账、转入与金额。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReclassRecord {
    pub unit: String,
    pub from_subject: String,
    pub from_balance: i64,
    pub to_subject: String,
    pub amount: i64,
}

/// 对抵记录：展示两侧余额、对抵金额与净额。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OffsetRecord {
    pub pair: String,
    pub unit: String,
    pub asset: i64,
    pub liability: i64,
    pub offset: i64,
    pub net: i64,
}

const EPS: i64 = 50; // 0.005 元（万分之一元单位）

/// 反向余额重分类：贷方余额转挂到对应科目，按转入科目方向重算账龄并保留来源。
pub fn reclassify(
    results: Vec<AgingResult>,
    buckets: &super::buckets::Buckets,
    _cutoff: &str,
) -> Result<(Vec<AgingResult>, Vec<ReclassRecord>)> {
    let mut out = Vec::new();
    let mut records = Vec::new();
    for r in results {
        if r.name == "应收票据" && r.closing < -EPS {
            anyhow::bail!(
                "{}应收票据为贷方余额{}元，需核对票据收付及结算客户，不能自动改列预收账款",
                r.unit,
                money::fmt(-r.closing)
            );
        }
        if r.closing >= -EPS {
            out.push(r);
            continue;
        }
        let Some(target) = opposite(&r.name) else {
            out.push(r);
            continue;
        };
        let Some((code, debit)) = rule_of(target) else {
            out.push(r);
            continue;
        };
        let mut converted = r.clone();
        converted.code = code.to_owned();
        converted.name = target.to_owned();
        converted.direction = if debit { "debit" } else { "credit" }.into();
        converted.opening = -r.opening;
        converted.closing = -r.closing;
        converted.negative = 0;
        let mut entries = Vec::new();
        for e in r.entries.iter().filter(|e| e.amount < 0) {
            let mut e = e.clone();
            e.amount = -e.amount;
            e.bucket = buckets.find(e.days) as i32;
            e.reclassified_from = r.name.clone();
            e.reclassification_total = -r.closing;
            entries.push(e);
        }
        let mut totals = vec![0i128; buckets.ranges().len()];
        for e in &entries {
            if e.bucket >= 0 {
                totals[e.bucket as usize] += e.amount as i128;
            }
        }
        converted.entries = entries;
        converted.buckets = totals
            .iter()
            .map(|v| money::seal(*v))
            .collect::<Result<Vec<i64>>>()?;
        ensure!(
            money::fmt(converted.closing) == money::fmt(-r.closing),
            "重分类金额不平衡"
        );
        records.push(ReclassRecord {
            unit: r.unit.clone(),
            from_subject: r.name.clone(),
            from_balance: r.closing,
            to_subject: target.to_owned(),
            amount: converted.closing,
        });
        out.push(converted);
    }
    Ok((out, records))
}

/// 四组对抵：同一确认对象的两侧余额按最老批次扣减，未填明细按原科目隔离列示。
pub fn offset(
    results: Vec<AgingResult>,
    buckets: &super::buckets::Buckets,
) -> (Vec<AgingResult>, Vec<OffsetRecord>) {
    let mut records: Vec<OffsetRecord> = Vec::new();
    let mut grouped: BTreeMap<(usize, String, String), Vec<AgingResult>> = BTreeMap::new();
    let mut final_results = Vec::new();
    for r in results {
        if r.closing.abs() < EPS {
            continue;
        }
        if r.name == "应收票据" {
            final_results.push(r);
            continue;
        }
        let Some(pair_index) = PAIRS.iter().position(|p| p.0 == r.name || p.1 == r.name) else {
            final_results.push(r);
            continue;
        };
        // 无明细时不能认定为同一单位，按原科目隔离列示（含“无辅助 · 原科目”匿名标识）。
        let isolate = if !super::classify::is_settlement_party(&r.unit) {
            r.name.to_owned()
        } else {
            String::new()
        };
        grouped
            .entry((pair_index, r.unit.clone(), isolate))
            .or_default()
            .push(r);
    }
    for ((pair_index, unit, _), items) in grouped {
        let pair = PAIRS[pair_index];
        let asset: i64 = items.iter().filter(|x| x.name == pair.0).map(|x| x.closing).sum();
        let liability: i64 = items.iter().filter(|x| x.name == pair.1).map(|x| x.closing).sum();
        let offset_amt = asset.min(liability);
        let net = asset - liability;
        records.push(OffsetRecord {
            pair: format!("{} / {}", pair.0, pair.1),
            unit,
            asset,
            liability,
            offset: offset_amt,
            net,
        });
        if net.abs() < EPS {
            continue;
        }
        let target = if net > 0 { pair.0 } else { pair.1 };
        // 目标侧幸存行合并后按实际账龄从老到新全局扣减；承接份额同步消耗，持有期可逐段核对。
        let mut entries: Vec<Entry> = items
            .iter()
            .filter(|x| x.name == target)
            .flat_map(|x| x.entries.iter().filter(|e| e.amount > 0).cloned())
            .collect();
        let mut remaining = offset_amt;
        let mut order: Vec<usize> = (0..entries.len()).collect();
        // 档位大=更老；同档按实际天数从老到新扣减。
        order.sort_by(|&a, &b| {
            (entries[b].bucket, entries[b].days).cmp(&(entries[a].bucket, entries[a].days))
        });
        for i in order {
            if remaining <= 0 {
                break;
            }
            let consumed = entries[i].amount.min(remaining);
            if consumed <= 0 {
                continue;
            }
            remaining -= consumed;
            if !entries[i].continuity_parts.is_empty() {
                // 对抵消耗一个同源批次时同步扣减其承接份额（after_consuming 端口）。
                let mut left = consumed;
                let mut parts: Vec<(i64, Vec<String>)> = Vec::new();
                for (cents, path) in &entries[i].continuity_parts {
                    let take = (*cents).min(left);
                    if take < *cents {
                        parts.push((cents - take, path.clone()));
                    }
                    left -= take;
                }
                entries[i].continuity_parts = parts;
            }
            entries[i].amount -= consumed;
        }
        entries.retain(|e| e.amount > 0);
        let Some(first) = items.iter().find(|x| x.name == target) else { continue };
        let mut m = first.clone();
        m.entries = entries;
        m.closing = net.abs();
        m.negative = 0;
        let mut totals = vec![0i128; buckets.ranges().len()];
        for e in &m.entries {
            if e.bucket >= 0 {
                totals[e.bucket as usize] += e.amount as i128;
            }
        }
        m.buckets = totals
            .iter()
            .map(|v| money::seal(*v))
            .collect::<Result<Vec<i64>>>()
            .unwrap_or_default();
        final_results.push(m);
    }
    final_results.sort_by(|a, b| a.code.cmp(&b.code).then(a.unit.cmp(&b.unit)));
    (final_results, records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aging::engine::Entry;
    use crate::aging::buckets::Buckets;

    fn entry(amount: i64, days: i64, bucket: i32) -> Entry {
        let e = Entry::new("2025-06-01".into(), Some("2025-06-01".into()), amount, days, bucket);
        e
    }

    #[test]
    fn 反向余额重分类保留来源() {
        let b = Buckets::default_six();
        let mut r = AgingResult {
            code: "2203".into(), name: "预收账款".into(), unit: "甲".into(),
            direction: "credit".into(),
            opening: -100_0000, debit: 0, credit: 0, closing: -100_0000,
            entries: vec![entry(-100_0000, 300, -1)],
            buckets: vec![0; 6], negative: -100_0000,
            opening_buckets: vec![], opening_date: None, origin_start: None,
        };
        r.entries[0].amount = -100_0000;
        let (out, recs) = reclassify(vec![r], &b, "2026-12-31").unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(out[0].name, "应收账款");
        assert_eq!(out[0].closing, 100_0000);
        assert_eq!(out[0].entries[0].reclassified_from, "预收账款");
        assert_eq!(out[0].entries[0].bucket, 0); // 300 天归第一档
        assert_eq!(out[0].negative, 0);
    }

    #[test]
    fn 票据贷方余额必须核查() {
        let b = Buckets::default_six();
        let r = AgingResult {
            code: "1121".into(), name: "应收票据".into(), unit: "甲".into(),
            direction: "debit".into(),
            opening: 0, debit: 0, credit: 30_0000, closing: -30_0000,
            entries: vec![entry(-30_0000, 10, -1)],
            buckets: vec![0; 6], negative: -30_0000,
            opening_buckets: vec![], opening_date: None, origin_start: None,
        };
        assert!(reclassify(vec![r], &b, "2026-12-31").is_err());
    }

    #[test]
    fn 对抵从最老批次扣减() {
        let b = Buckets::default_six();
        // 应收 100（其中老档 40、新档 60），预收 30 → 对抵 30，应收剩 70（老档 10、新档 60）。
        let ar = AgingResult {
            code: "1122".into(), name: "应收账款".into(), unit: "甲".into(),
            direction: "debit".into(),
            opening: 0, debit: 100_0000, credit: 0, closing: 100_0000,
            entries: vec![entry(40_0000, 800, 2), entry(60_0000, 100, 0)],
            buckets: vec![60_0000, 0, 40_0000, 0, 0, 0],
            negative: 0, opening_buckets: vec![], opening_date: None, origin_start: None,
        };
        let pr = AgingResult {
            code: "2203".into(), name: "预收账款".into(), unit: "甲".into(),
            direction: "credit".into(),
            opening: 30_0000, debit: 0, credit: 30_0000, closing: 30_0000,
            entries: vec![entry(30_0000, 50, 0)],
            buckets: vec![30_0000, 0, 0, 0, 0, 0],
            negative: 0, opening_buckets: vec![], opening_date: None, origin_start: None,
        };
        let (out, recs) = offset(vec![ar, pr], &b);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].offset, 30_0000);
        assert_eq!(recs[0].net, 70_0000);
        let r = out.iter().find(|x| x.name == "应收账款").unwrap();
        assert_eq!(r.closing, 70_0000);
        assert_eq!(r.buckets[2], 10_0000);
        assert_eq!(r.buckets[0], 60_0000);
    }
}
