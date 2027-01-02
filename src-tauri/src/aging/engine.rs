// 账龄结果结构与分档引擎外壳。
// 金额一律用万分之一元整数；红字归一化、内部转科目只改挂账位置、期初指定档
// 按区间推移取较老档、负余额单列，均由 flow 连续计龄回放统一实现。

use super::buckets::Buckets;
use serde::{Deserialize, Serialize};

/// FIFO 追溯过程中的一笔账龄条目（批次层）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub source: String,             // “期初余额”、“期初余额(lo-hi天)”或发生日 ISO
    pub source_date: Option<String>, // YYYY-MM-DD；None 表示无日期期初
    pub amount: i64,                // 万分之一元，负值=负余额单列
    pub days: i64,                  // 账龄天数
    pub bucket: i32,                // 分档下标；-1 表示负余额单列
    pub reclassified_from: String,  // 重分类前科目；普通款项留空
    pub reclassification_total: i64,
    pub bill_note: String,          // 应收与票据互转的连续计龄路径
    pub continuity_parts: Vec<(i64, Vec<String>)>, // 同源批次各段及承接链
    pub continuity_origin: String,
    pub continuity_pending: Vec<String>,
    /// 非伪造的原分录标识（entries.id 十进制串）；期初层留空，供来源联查。
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub raw_code: String,
    #[serde(default)]
    pub raw_name: String,
    /// 承接批次标识（期初:{行}:{段} / 分录:{行}:{向} / 待冲额度:{事项}）。
    #[serde(default)]
    pub batch: String,
}

impl Entry {
    pub fn new(source: String, source_date: Option<String>, amount: i64, days: i64, bucket: i32) -> Self {
        Self {
            source,
            source_date,
            amount,
            days,
            bucket,
            reclassified_from: String::new(),
            reclassification_total: 0,
            bill_note: String::new(),
            continuity_parts: Vec::new(),
            continuity_origin: String::new(),
            continuity_pending: Vec::new(),
            source_id: String::new(),
            raw_code: String::new(),
            raw_name: String::new(),
            batch: String::new(),
        }
    }
}

/// 单个（科目，单位）组合的账龄结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartyResult {
    pub code: String,
    pub name: String,
    pub unit: String,
    pub direction: String, // debit | credit
    pub opening: i64,
    pub debit: i64,
    pub credit: i64,
    pub closing: i64,
    pub entries: Vec<Entry>,
    pub buckets: Vec<i64>,
    pub negative: i64,
    pub opening_buckets: Vec<i64>,
    pub opening_date: Option<String>,
    pub origin_start: Option<String>, // 默认起算时的计龄起点说明
}

/// 计龄引擎外壳：连续计龄回放与期初分档在 flow 中实现。
pub struct Engine {
    pub cutoff: String,
    pub buckets: Buckets,
}

impl Engine {
    pub fn new(cutoff: &str, buckets: Buckets) -> Self {
        Self { cutoff: cutoff.to_string(), buckets }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use super::super::classify::{JournalRow, OpeningRow};
    use super::super::flow::{postings, Ledger};
    use super::super::restore_entry_order;

    fn d(y: i32, m: u32, dd: u32) -> String {
        chrono::NaiveDate::from_ymd_opt(y, m, dd).unwrap().format("%Y-%m-%d").to_string()
    }

    fn jrow(id: i64, day: &str, code: &str, unit: &str, debit: i64, credit: i64) -> JournalRow {
        JournalRow {
            original_code: code.into(),
            original_name: String::new(),
            bill_type: String::new(),
            code: code.into(),
            category: super::super::flow::names(code).to_owned(),
            unit: unit.into(),
            date: day.into(),
            debit,
            credit,
            memo: String::new(),
            voucher: format!("v[{day}:{id}]"),
            word: "记".into(),
            no: String::new(),
            src: 1,
            line: id,
            id,
            temporary: false,
            bill: String::new(),
            year: 2026,
        }
    }

    fn open_row(code: &str, unit: &str, debit: i64, credit: i64, buckets: Vec<i64>) -> OpeningRow {
        OpeningRow {
            original_name: String::new(),
            original_code: code.into(),
            code: code.into(),
            category: super::super::flow::names(code).to_owned(),
            unit: unit.into(),
            debit,
            credit,
            buckets,
            temporary: false,
            bill: String::new(),
            year: 2026,
        }
    }

    /// 走真实生产入口：JournalRow → postings（红字归一化）→ Ledger 回放 → 生产条目排序。
    fn run_ledger(
        cutoff: &str,
        start: Option<&str>,
        buckets: Buckets,
        opening: Vec<OpeningRow>,
        journal: Vec<JournalRow>,
    ) -> Result<Vec<super::super::engine::PartyResult>> {
        let rows = postings(&journal);
        let mut led = Ledger::new(cutoff, buckets, start);
        let mut out = led.run(&opening, &rows, vec![])?;
        restore_entry_order(&mut out);
        Ok(out)
    }

    #[test]
    fn 期初与新增先进先出() {
        // 2026-01-01 期初 100，2026-06-01 新增 50，2026-09-01 收回 60 → 剩 90。
        let out = run_ledger(
            "2026-12-31",
            Some("2026-01-01"),
            Buckets::default_six(),
            vec![open_row("1122", "甲", 100_0000, 0, vec![])],
            vec![
                jrow(1, &d(2026, 6, 1), "1122", "甲", 50_0000, 0),
                jrow(2, &d(2026, 9, 1), "1122", "甲", 0, 60_0000),
            ],
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        let r = &out[0];
        assert_eq!(r.closing, 90_0000);
        assert_eq!(r.entries.len(), 2);
        assert_eq!(r.entries[0].amount, 40_0000); // 期初剩 40
        assert_eq!(r.entries[0].days, 364);
        assert_eq!(r.entries[0].bucket, 0);
        assert_eq!(r.entries[1].amount, 50_0000);
        assert_eq!(r.buckets[0], 90_0000);
        assert_eq!(r.negative, 0);
    }

    #[test]
    fn 红字归一化与负余额() {
        // 借方口径：贷方 -30 视作借方 30；随后贷方 200 形成负余额。
        let out = run_ledger(
            "2026-12-31",
            Some("2026-01-01"),
            Buckets::default_six(),
            vec![open_row("1122", "甲", 50_0000, 0, vec![])],
            vec![
                jrow(1, &d(2026, 3, 1), "1122", "甲", 0, -30_0000),
                jrow(2, &d(2026, 5, 1), "1122", "甲", 0, 200_0000),
            ],
        )
        .unwrap();
        let r = &out[0];
        assert_eq!(r.closing, -120_0000);
        assert_eq!(r.negative, -120_0000);
        assert!(r.entries.iter().all(|x| x.bucket == -1));
    }

    #[test]
    fn 期初指定档推移取老档() {
        // 起算日 2026-06-01 有指定档：一年以内 60、1–2 年 40，无发生。
        let out = run_ledger(
            "2027-06-01",
            Some("2026-06-01"),
            Buckets::default_six(),
            vec![open_row(
                "1122",
                "甲",
                100_0000,
                0,
                vec![60_0000, 40_0000, 0, 0, 0, 0],
            )],
            vec![],
        )
        .unwrap();
        let r = &out[0];
        assert_eq!(r.closing, 100_0000);
        // 层按档上限从老到新排队：1–2 年层(40)在前，一年以内层(60)在后。
        // 经过 365 天：1–2 年档顺延为 731–1095 落第 2 档；一年以内档顺延为 365–730，
        // 与 366–730 相交取更老的第 1 档。
        assert_eq!(r.entries[0].amount, 40_0000);
        assert_eq!(r.entries[0].bucket, 2);
        assert_eq!(r.entries[0].days, 1095);
        assert_eq!(r.entries[1].amount, 60_0000);
        assert_eq!(r.entries[1].bucket, 1);
        assert_eq!(r.buckets[1], 60_0000);
        assert_eq!(r.buckets[2], 40_0000);
    }

    #[test]
    fn 贷方口径与默认期初日() {
        // 贷方口径（应付）：期初 80（贷方余额），期间付款 30 → 剩 50。
        let out = run_ledger(
            "2026-06-30",
            None,
            Buckets::default_six(),
            vec![open_row("2202", "乙", 80_0000, 0, vec![])],
            vec![jrow(1, &d(2026, 2, 1), "2202", "乙", 30_0000, 0)],
        )
        .unwrap();
        let r = &out[0];
        assert_eq!(r.closing, 50_0000);
        assert_eq!(r.entries.len(), 1);
        assert_eq!(r.entries[0].amount, 50_0000);
        assert_eq!(r.entries[0].days, 150); // 2026-01-31（默认期初）→ 2026-06-30
    }

    #[test]
    fn 转科目占用不参与核销() {
        // 转科目的两条腿在同一分户内：借 30 贷 30 全部标记占用，余额层不变。
        let mut rows = postings(&[
            jrow(1, &d(2026, 6, 1), "1122", "甲", 0, 30_0000),
            jrow(2, &d(2026, 6, 1), "1122", "甲", 30_0000, 0),
        ]);
        rows[0].transfer_cr = 30_0000;
        rows[1].transfer_dr = 30_0000;
        let opening = vec![open_row("1122", "甲", 100_0000, 0, vec![])];
        let mut led = Ledger::new("2026-12-31", Buckets::default_six(), Some("2026-01-01"));
        let mut out = led.run(&opening, &rows, vec![]).unwrap();
        restore_entry_order(&mut out);
        let r = &out[0];
        assert_eq!(r.closing, 100_0000);
        assert_eq!(r.entries.len(), 1);
        assert_eq!(r.entries[0].amount, 100_0000);
    }

    #[test]
    fn 反向期初多档逐层保留() {
        // 期初 -100（反向），指定档：一年以内 40、4–5 年 60；期间无发生。
        let out = run_ledger(
            "2026-12-31",
            Some("2026-01-01"),
            Buckets::default_six(),
            vec![open_row(
                "1122",
                "甲",
                0,
                100_0000,
                vec![40_0000, 0, 0, 0, 60_0000, 0],
            )],
            vec![],
        )
        .unwrap();
        let r = &out[0];
        assert_eq!(r.closing, -100_0000);
        assert_eq!(r.negative, -100_0000);
        assert_eq!(r.entries.len(), 2);
        // 队列老档在前：4–5 年层 days=1825+364=2189（负层单列）。
        assert_eq!(r.entries[0].days, 2189);
        assert_eq!(r.entries[0].amount, -60_0000);
        assert_eq!(r.entries[0].bucket, -1);
        // 一年以内层 days=365+364=729。
        assert_eq!(r.entries[1].days, 729);
        assert_eq!(r.entries[1].amount, -40_0000);
        assert_eq!(r.entries[1].bucket, -1);
    }

    #[test]
    fn 指定档列数不符报错() {
        // 传 5 列（少末档）必须报错，不得静默截尾。
        let err = run_ledger(
            "2026-12-31",
            Some("2026-01-01"),
            Buckets::default_six(),
            vec![open_row(
                "1122",
                "甲",
                100_0000,
                0,
                vec![60_0000, 40_0000, 0, 0, 0],
            )],
            vec![],
        )
        .unwrap_err();
        assert!(err.to_string().contains("不一致"), "{err}");
    }

    #[test]
    fn 非法日期报错不panic() {
        let err = run_ledger(
            "2026-12-31",
            Some("2026-01-01"),
            Buckets::default_six(),
            vec![open_row("1122", "甲", 100_0000, 0, vec![])],
            vec![jrow(1, "2026-02-30", "1122", "甲", 10_0000, 0)],
        )
        .unwrap_err();
        assert!(err.to_string().contains("格式错误"), "{err}");
        let err2 = run_ledger(
            "2026-99-31",
            None,
            Buckets::default_six(),
            vec![],
            vec![jrow(1, &d(2026, 6, 1), "1122", "甲", 10_0000, 0)],
        )
        .unwrap_err();
        assert!(err2.to_string().contains("格式错误"), "{err2}");
    }

    #[test]
    fn 分录id进来源标识() {
        let out = run_ledger(
            "2026-12-31",
            None,
            Buckets::default_six(),
            vec![],
            vec![jrow(42, &d(2026, 6, 1), "1122", "甲", 50_0000, 0)],
        )
        .unwrap();
        let r = &out[0];
        assert_eq!(r.entries[0].source_id, "42");
    }
}
