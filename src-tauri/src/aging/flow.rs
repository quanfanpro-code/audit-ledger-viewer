// 连续计龄：在同一原账时间线上扣减、移动并追踪往来余额批次。
// 移植自原 Skill 的 连续计龄.py、往来转移识别.py、temporary_transfers.py。
// 四类承接：暂估转正式、应收账款与应收票据互转、跨单位转移、同单位跨科目转移；
// 任何一分金额只消耗一次；依据不足的候选列为待核实，不自动影响结果。
// 承接回放支持 MV source/target 先后倒置（同日拓扑调序）与指定来源批次承接。

use super::classify::{is_settlement_party, JournalRow, OpeningRow, BLANK_DETAIL};
use super::engine::{Engine, Entry};
use super::money;
use anyhow::{ensure, Result};
use regex::Regex;
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub const CROSS_UNIT: &str = "跨单位转移";
pub const CROSS_ACCOUNT: &str = "同单位跨科目转移";
pub const TEMPORARY: &str = "暂估转正式";
pub const BILL: &str = "应收账款与应收票据互转";

// Python 原式：退货|退回|退款|银行|现金|(?<!应)(?<!预)[收付](?:货)?款|支付|汇款|付.*货款|收.*货款
// Rust regex 不支持后行断言，故把 (?<!应)(?<!预)[收付](?:货)?款 拆成显式前一字判断，其余分支保持原样。
static PAYMENT_OTHER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"退货|退回|退款|银行|现金|支付|汇款|付.*货款|收.*货款").unwrap()
});
static PAYMENT_COLLECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[收付](?:货)?款").unwrap());
static TEMPORARY_REDUCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"红冲|冲回|冲减|冲估|冲销|冲暂估|转(?:入)?正式").unwrap());
static TEMPORARY_MEMO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"暂估").unwrap());
static NOT_TEMPORARY_MEMO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"非暂估|不暂估|未暂估|无需暂估").unwrap());
static UNCERTAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"拟转|未转|暂不转|撤销|冲回|退回|退款|代付|代收|收到.*款|银行.*[收付]").unwrap()
});
static TRANSFER_STATEMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:按|根据)?三方协议)?(?:变更结算主体|结算主体变更|债权转让|债务转移|往来调户|往来转户)(?:附件第?[\w-]+号?)?$").unwrap()
});
static TRANSFER_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"债[权务](?:转让|转移|承接|划转|承担)|(?:转让|承接|划转)债[权务]|结算(?:主体|单位)(?:变更|调整)|(?:变更|调整)结算(?:主体|单位)|结算调整清单|三方(?:转让|结算|协议)|(?:往来|挂账|账款|余额)(?:调户|转户|重分类|划转|转让)|调户|转户|重分类|转挂|改挂|另转.{1,20}户|(?:转至|改由|转由).{1,30}(?:户|名下|承接|承担|偿还)|(?:余额|应收账款|应付账款|其他应收款|其他应付款|预收账款|预付账款|合同资产|合同负债).{0,8}(?:转至|转入)|(?:转给|转至|转入).{1,30}(?:名下|的(?:应收|应付|其他应|预收|预付|合同))").unwrap()
});
const SUBJECT_NAMES: &str = "应收票据|应收账款|预付账款|其他应收款|合同资产|应付账款|预收账款|其他应付款|合同负债";
static NAMED_ROUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^(?:将|把)?(?P<source>.+?)(?:户余额|的(?P<old_account>{SUBJECT_NAMES}))?(?:转至|转入|转给|转到|转)(?P<target>.+?)(?:户|的(?P<new_account>{SUBJECT_NAMES}))?$"
    )).unwrap()
});

/// 是否属于真实收付款/退货（不视为暂估内部承接）。与原 Python PAYMENT_OR_RETURN 等价。
pub fn is_payment_or_return(memo: &str) -> bool {
    if PAYMENT_OTHER.is_match(memo) {
        return true;
    }
    for m in PAYMENT_COLLECT.find_iter(memo) {
        let before = memo[..m.start()].chars().next_back();
        if !matches!(before, Some('应') | Some('预')) {
            return true;
        }
    }
    false
}
// 暂估冲回的引用解析（temporary_transfers.py 同款）。
static REF_FULL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d{4})-(\d{1,2})-(\d{1,2})\s*([^\s\d]+)-0*(\d+)号?凭证").unwrap()
});
static REF_SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:(\d{2,4})年)?(\d{1,2})(?:月)?#0*(\d+)").unwrap());
static REF_REDUCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"红冲|冲销|冲回|冲减").unwrap());
static REF_VOUCHER_NO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*?)[-—]?0*(\d+)$").unwrap());
static FORMAL_INVOICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"收到.*发票|收.*票.*入账").unwrap());
static NOT_INVOICE_YET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"未(?:收|取|转)|尚未|未到票|发票未到").unwrap());
static REVERSE_TO_TEMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"转(?:回|入)?暂估").unwrap());
/// 摘要中的凭证引用（原 Python LINK）：仅按真实导入的摘要识别跨凭证线索。
static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?P<name>关联凭证|引用凭证|原凭证)[：:号\s]*(?P<ref>[\w-]+)").unwrap());

/// 归集类别编码 → 类别名。
pub fn names(code: &str) -> &'static str {
    match code {
        "1122" => "应收账款",
        "1123" => "预付账款",
        "1221" => "其他应收款",
        "1486" => "合同资产",
        "2202" => "应付账款",
        "2203" => "预收账款",
        "2241" => "其他应付款",
        "2204" => "合同负债",
        "1121" => "应收票据",
        _ => "",
    }
}

/// 正常方向：+1 借方口径，-1 贷方口径。
pub fn normal(code: &str) -> i64 {
    match code {
        "2202" | "2203" | "2241" | "2204" => -1,
        _ => 1,
    }
}

/// 序时账 Posting（已归集）。position 为全量行序，供同日拓扑调序使用。
#[derive(Debug, Clone)]
pub struct Posting {
    pub row: JournalRow,
    pub id: i64,
    pub position: usize,
    pub day: String,
    pub code: String,
    pub unit: String,
    pub debit: i64,
    pub credit: i64,
    pub transfer_dr: i64,
    pub transfer_cr: i64,
    pub temporary: bool,
    pub bill: String,
    pub order_reliable: bool,
    pub ref_temporary_origin: String, // 引用的原暂估行
}

impl Posting {
    fn key(&self) -> (String, String) {
        // 统一 (科目编码, 单位) 键序，与期初行、待核实及聚合保持一致。
        (self.code.clone(), self.unit.clone())
    }
    fn amount(&self, side: i64) -> i64 {
        if side == 1 { self.debit } else { self.credit }
    }
    fn memo(&self) -> &str {
        &self.row.memo
    }
    /// 同日凭证优先按唯一键区分调整期，无键才用字和号，无号按行隔离。
    pub(super) fn review_group(&self) -> String {
        if self.row.no.trim().is_empty() {
            format!("{}|{}||{}", self.day, self.row.word, self.id)
        } else if !self.row.voucher.trim().is_empty() {
            format!("v|{}|{}", self.day, self.row.voucher)
        } else {
            format!("{}|{}|{}", self.day, self.row.word.trim(), self.row.no)
        }
    }
}

/// 承接事项。
#[derive(Debug, Clone)]
pub struct Move {
    pub source: Posting,
    pub target: Posting,
    pub side: i64,
    pub amount: i64,
    pub kind: &'static str,
    pub basis: String,
    pub id: String,
    pub reversal: String,
    pub origin: String,
    /// 顺序依据已确认（原 Python Transfer.ordered）：仅人工显式填写顺序依据字段才成立，
    /// 不按依据文本猜测先后。
    pub ordered: bool,
}

/// 一条承接记录（含来源批次与状态）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub kind: String,
    pub from_unit: String,
    pub from_code: String,
    pub to_unit: String,
    pub to_code: String,
    pub amount: i64,
    pub origin_date: Option<String>,
    pub basis: String,
    pub status: String,
    pub path: String,
}

/// 待核实事项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub reason: String,
    pub rows: Vec<i64>,
    /// 涉及分户（归集后科目编码, 单位）：待核本身双方与冲回关联仍持有原批次的分户。
    pub keys: Vec<(String, String)>,
    pub amount: i64,
}

/// 承接链批次。
#[derive(Debug, Clone)]
struct Lot {
    original_code: String,
    origin: String,
    entry: Entry,
    cents: i64,
    path: Vec<String>,
    bill: String,
    temporary: bool,
    pending: Vec<String>,
}

pub struct Ledger {
    pub cutoff: String,
    pub buckets: super::buckets::Buckets,
    pub opening_date: Option<String>,
    fifo: Engine,
    lots: BTreeMap<(String, String, i64), Vec<Lot>>,
    pub records: Vec<Record>,
    pub pending: Vec<Pending>,
    consumed: BTreeMap<(String, String), i64>,
    pending_by_row: BTreeMap<i64, Vec<String>>,
    pending_items: BTreeMap<String, Pending>,
    book_debits: BTreeMap<(String, String), i128>,
    book_credits: BTreeMap<(String, String), i128>,
    opening_raw: BTreeMap<(String, String), i64>,
    opening_buckets: BTreeMap<(String, String), Vec<i64>>,
    occupied: BTreeMap<(i64, i64), i64>,
    in_transit: BTreeMap<String, Vec<Lot>>,
}

impl Ledger {
    pub fn new(cutoff: &str, buckets: super::buckets::Buckets, opening_date: Option<&str>) -> Self {
        Self {
            cutoff: cutoff.to_owned(),
            buckets: buckets.clone(),
            opening_date: opening_date.map(str::to_owned),
            fifo: Engine::new(cutoff, buckets),
            lots: BTreeMap::new(),
            records: Vec::new(),
            pending: Vec::new(),
            consumed: BTreeMap::new(),
            pending_by_row: BTreeMap::new(),
            pending_items: BTreeMap::new(),
            book_debits: BTreeMap::new(),
            book_credits: BTreeMap::new(),
            opening_raw: BTreeMap::new(),
            opening_buckets: BTreeMap::new(),
            occupied: BTreeMap::new(),
            in_transit: BTreeMap::new(),
        }
    }

    /// 登记外部待核实事项（转户识别返回的候选），使相关分户的剩余批次可回挂待核实标记。
    /// mod.rs 应在 run 之前调用（原 Python 把 pending 传入 run 的 pending 参数）。
    pub fn track_external_pending(&mut self, items: &[Pending]) {
        for item in items {
            self.pending_items.insert(item.id.clone(), item.clone());
            for row in &item.rows {
                self.pending_by_row.entry(*row).or_default().push(item.id.clone());
            }
        }
    }

    fn take(
        &mut self,
        key: &(String, String, i64),
        cents: i64,
        bill: &str,
        prior: &str,
        origin: &str,
        temporary: Option<&Posting>,
        strict: bool,
    ) -> (Vec<Lot>, i64) {
        let queue = self.lots.entry(key.clone()).or_default();
        let mut candidates: Vec<usize> = queue
            .iter()
            .enumerate()
            .filter(|(_, lot)| {
                (bill.is_empty() || lot.bill == bill)
                    && (prior.is_empty() || lot.path.last().is_some_and(|p| p == prior))
                    && (origin.is_empty()
                        || lot.origin == origin
                        || lot.entry.source == origin
                        || lot.entry.source_date.as_deref() == Some(origin))
                    && temporary.is_none_or(|r| lot.temporary == r.temporary
                        && lot.original_code == r.row.original_code)
                    && lot.cents > 0
            })
            .map(|(i, _)| i)
            .collect();
        // 按账龄天数从老到新核销。
        candidates.sort_by(|&a, &b| {
            let (x, y) = (&queue[a], &queue[b]);
            y.entry.days.cmp(&x.entry.days)
        });
        let total: i64 = candidates.iter().map(|&i| queue[i].cents).sum();
        if strict && total < cents {
            return (Vec::new(), cents);
        }
        let mut pieces = Vec::new();
        let mut left = cents;
        for &i in &candidates {
            if left <= 0 {
                break;
            }
            let take = queue[i].cents.min(left);
            if take > 0 {
                let mut lot = queue[i].clone();
                lot.cents = take;
                queue[i].cents -= take;
                left -= take;
                pieces.push(lot);
            }
        }
        let queue = self.lots.entry(key.clone()).or_default();
        queue.retain(|lot| lot.cents > 0);
        (pieces, left)
    }

    fn add(&mut self, key: &(String, String), side: i64, mut lot: Lot) {
        let (taken, left) = self.take(
            &(key.0.clone(), key.1.clone(), -side),
            lot.cents,
            "",
            "",
            "",
            None,
            false,
        );
        self.record_consumption(&taken);
        if lot.cents > left {
            let mut rest = lot.clone();
            rest.cents = lot.cents - left;
            self.record_consumption(&[rest]);
        }
        if left > 0 {
            lot.cents = left;
            self.lots.entry((key.0.clone(), key.1.clone(), side)).or_default().push(lot);
        }
    }

    fn record_consumption(&mut self, pieces: &[Lot]) {
        for lot in pieces {
            let origin = lot.origin.clone();
            let cents = lot.cents;
            // 同一承接链内的事项只计一次。
            let events: BTreeSet<String> = lot.path.iter().cloned().collect();
            for event in events {
                let slot = self.consumed.entry((event, origin.clone())).or_default();
                *slot += cents;
            }
        }
    }

    fn record(&mut self, mv: &Move, amount: i64, lot: Option<&Lot>, status: &str) {
        self.records.push(Record {
            id: mv.id.clone(),
            kind: mv.kind.to_owned(),
            from_unit: mv.source.unit.clone(),
            from_code: mv.source.code.clone(),
            to_unit: mv.target.unit.clone(),
            to_code: mv.target.code.clone(),
            amount,
            origin_date: lot.and_then(|l| l.entry.source_date.clone()),
            basis: mv.basis.clone(),
            status: status.to_owned(),
            path: lot.map(|l| l.path.join(" → ")).unwrap_or_default(),
        });
    }

    fn mark_pending(&mut self, mv: &Move, reason: &str, amount: i64) {
        let mut keys = vec![mv.source.key(), mv.target.key()];
        // 冲回事项：仍持有被冲回原事项批次的下游分户也属于涉及分户（原 Python _pending）。
        if !mv.reversal.is_empty() {
            let reversal = mv.reversal.as_str();
            for ((code, unit, _), queue) in &self.lots {
                if queue
                    .iter()
                    .any(|lot| lot.path.iter().any(|p| p == reversal))
                {
                    keys.push((code.clone(), unit.clone()));
                }
            }
        }
        keys.sort();
        keys.dedup();
        let rows = vec![mv.source.id, mv.target.id];
        let item = Pending {
            id: mv.id.clone(),
            reason: reason.to_owned(),
            rows,
            keys,
            amount,
        };
        for row in &item.rows {
            self.pending_by_row.entry(*row).or_default().push(item.id.clone());
        }
        self.pending_items.insert(item.id.clone(), item.clone());
        self.pending.push(item);
    }

    fn push_pending_item(&mut self, item: Pending) {
        for row in &item.rows {
            self.pending_by_row.entry(*row).or_default().push(item.id.clone());
        }
        self.pending_items.insert(item.id.clone(), item.clone());
        self.pending.push(item);
    }

    /// 回放后按期末仍在账批次补齐涉及分户（不改变金额，不重复计）。
    pub fn mark_pending_results(&mut self, results: &[super::engine::PartyResult]) {
        for r in results {
            let key = (r.code.clone(), r.unit.clone());
            for e in &r.entries {
                for pid in &e.continuity_pending {
                    if let Some(item) = self.pending_items.get_mut(pid) {
                        if !item.keys.contains(&key) {
                            item.keys.push(key.clone());
                        }
                    }
                }
            }
        }
        for p in &mut self.pending {
            if let Some(item) = self.pending_items.get(&p.id) {
                p.keys = item.keys.clone();
            }
        }
    }

    /// 读取回放后待核实事项的最新分户清单，供外部待核实同步。
    pub fn pending_snapshot(&self, id: &str) -> Option<Pending> {
        self.pending_items.get(id).cloned()
    }

    fn is_temporary_reduction(&self, row: &Posting, side: i64) -> bool {
        row.temporary && row.amount(-normal(&row.code)) > 0 && side == -normal(&row.code)
            && !is_payment_or_return(row.memo())
            && TEMPORARY_REDUCE.is_match(row.memo())
    }

    /// 暂估冲回的定向来源标识：分录:{引用行}:{层向}。
    fn temp_origin(row: &Posting, side: i64) -> String {
        if row.ref_temporary_origin.is_empty() {
            String::new()
        } else {
            format!("分录:{}:{}", row.ref_temporary_origin, side)
        }
    }

    /// 普通收付核销与新增层。暂估冲回先扣暂估层；未冲完部分（无引用时）才继续按余额核销。
    fn ordinary(&mut self, row: &Posting, side: i64, cents: i64) -> Result<()> {
        let mut cents = cents;
        if cents <= 0 {
            return Ok(());
        }
        let key = row.key();
        let qkey = (key.0.clone(), key.1.clone(), -side);
        if side == -normal(&row.code) && self.is_temporary_reduction(row, side) {
            let origin = Self::temp_origin(row, -side);
            let (removed, left) = self.take(&qkey, cents, "", "", &origin, Some(row), false);
            ensure!(
                left == 0 || origin.is_empty(),
                "{} 第 {} 行所引用的原暂估批次余额不足，请核实冲回额度",
                row.unit,
                row.id
            );
            self.record_consumption(&removed);
            if left == 0 {
                // 冲回额全部落在暂估层，不再按普通余额核销。
                return Ok(());
            }
            // 剩余部分只按未冲完的金额继续，不得二次扣减。
            self.push_pending_item(Pending {
                id: format!("暂估冲回:{}", row.id),
                reason: "冲回额超过可识别的暂估余额，须核对原批次".into(),
                rows: vec![row.id],
                keys: vec![key.clone()],
                amount: left,
            });
            cents = left;
        }
        let ticket = row.code == "1121";
        let (taken, left) = self.take(
            &qkey,
            cents,
            if ticket && side < 0 { &row.bill } else { "" },
            "",
            "",
            None,
            ticket && side < 0 && !row.bill.is_empty(),
        );
        self.record_consumption(&taken);
        ensure!(
            !(left > 0 && ticket && side < 0 && !row.bill.is_empty()),
            "{}/{} 指定票据余额不足，无法核销",
            row.unit,
            row.bill
        );
        let pending = self.pending_by_row.get(&row.id).cloned().unwrap_or_default();
        if !pending.is_empty() {
            let queue = self.lots.entry((key.0.clone(), key.1.clone(), -side)).or_default();
            for lot in queue.iter_mut() {
                for p in &pending {
                    if !lot.pending.contains(p) {
                        lot.pending.push(p.clone());
                    }
                }
                lot.pending.sort();
                lot.pending.dedup();
            }
        }
        if left > 0 {
            let days = (Engine::day_of(&self.cutoff)? - Engine::day_of(&row.day)?).num_days();
            let mut entry = Entry::new(row.day.clone(), Some(row.day.clone()), 0, days, self.buckets.find(days) as i32);
            if row.id != 0 {
                entry.source_id = row.id.to_string();
                entry.raw_code = row.row.original_code.clone();
                entry.raw_name = row.row.original_name.clone();
            }
            let lot = Lot {
                original_code: row.row.original_code.clone(),
                origin: format!("分录:{}:{}", row.id, side),
                entry,
                cents: left,
                path: Vec::new(),
                bill: row.bill.clone(),
                temporary: row.temporary,
                pending: {
                    let mut p = pending;
                    p.sort();
                    p.dedup();
                    p
                },
            };
            self.lots.entry((key.0.clone(), key.1.clone(), side)).or_default().push(lot);
        }
        Ok(())
    }

    /// 普通承接入账：更新承接链并按目标分户入层；票据互转补充路径注记。
    fn receive(&mut self, mv: &Move, pieces: Vec<Lot>) {
        for mut lot in pieces {
            let cents = lot.cents;
            self.record(mv, cents, Some(&lot), if mv.reversal.is_empty() { "已承接" } else { "已冲回" });
            if mv.reversal.is_empty() {
                lot.path.push(mv.id.clone());
            } else {
                lot.path.pop();
            }
            if mv.kind == BILL {
                let hop = format!("{} {}→{}", mv.target.day, names(&mv.source.code), names(&mv.target.code));
                if !lot.entry.bill_note.is_empty() {
                    lot.entry.bill_note.push('；');
                }
                lot.entry.bill_note.push_str(&hop);
            }
            // 普通承接只改挂账位置与票据归属，暂估属性沿用来源批次（与原逻辑一致）。
            lot.original_code = mv.target.row.original_code.clone();
            lot.bill = mv.target.bill.clone();
            self.add(&mv.target.key(), mv.side, lot);
        }
    }

    /// 暂估承接入账：保留原层日期与批次，不改票据归属（原 _receive_temporary）。
    fn receive_temporary(&mut self, mv: &Move, pieces: Vec<Lot>) {
        for mut lot in pieces {
            let cents = lot.cents;
            self.record(mv, cents, Some(&lot), "已承接");
            lot.path.push(mv.id.clone());
            lot.original_code = mv.target.row.original_code.clone();
            lot.temporary = mv.target.temporary;
            self.add(&mv.target.key(), mv.side, lot);
        }
    }

    /// 顺序可靠性：票据互转免核；其余事项在同日同分户出现多个凭证且无记账顺序依据时不可靠。
    fn reliable_order(
        mv: &Move,
        day_vouchers: &BTreeMap<(String, String, String), BTreeSet<String>>,
    ) -> bool {
        if mv.ordered || mv.kind == BILL {
            return true;
        }
        for r in [&mv.source, &mv.target] {
            if !r.order_reliable {
                let n = day_vouchers
                    .get(&(r.unit.clone(), r.code.clone(), r.day.clone()))
                    .map(|v| v.len())
                    .unwrap_or(0);
                if n > 1 {
                    return false;
                }
            }
        }
        true
    }

    /// 同日反序承接的拓扑调序：只调整受影响当日，保留各分户原有收付款次序；
    /// 环状冲突保留原序（剩余反序由回放检查判待核实）。
    fn replay_positions(
        rows: &[&Posting],
        moves: &[&Move],
        temporary: &[&Move],
    ) -> BTreeMap<usize, usize> {
        let mut affected: BTreeSet<String> = BTreeSet::new();
        for m in moves {
            if m.source.day == m.target.day
                && m.source.review_group() != m.target.review_group()
                && m.target.position < m.source.position
                && !m.source.order_reliable
            {
                affected.insert(m.source.day.clone());
            }
        }
        if affected.is_empty() {
            return BTreeMap::new();
        }
        let mut edges: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut slots: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut previous: BTreeMap<(String, (String, String)), usize> = BTreeMap::new();
        for row in rows {
            if !affected.contains(&row.day) {
                continue;
            }
            let key = (row.day.clone(), row.key());
            if let Some(prev) = previous.get(&key) {
                edges.entry(row.position).or_default().push(*prev);
            }
            previous.insert(key, row.position);
            slots.entry(row.day.clone()).or_default().push(row.position);
        }
        for m in moves.iter().chain(temporary.iter()) {
            let (s, t) = (&m.source, &m.target);
            if !affected.contains(&s.day) || s.day != t.day {
                continue;
            }
            // 同凭证与暂估承接先后无碍，按行序约束即可；跨凭证反序强制转出在前。
            let (first, last) = if s.review_group() == t.review_group() || m.kind == TEMPORARY {
                (s.position.min(t.position), s.position.max(t.position))
            } else {
                (s.position, t.position)
            };
            edges.entry(last).or_default().push(first);
        }
        let mut out = BTreeMap::new();
        for slot_list in slots.values() {
            let set: BTreeSet<usize> = slot_list.iter().copied().collect();
            let mut indegree: BTreeMap<usize, usize> = slot_list.iter().map(|&p| (p, 0)).collect();
            let mut dependents: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for &node in slot_list {
                if let Some(deps) = edges.get(&node) {
                    for &d in deps.iter().filter(|d| set.contains(d)) {
                        *indegree.get_mut(&node).unwrap() += 1;
                        dependents.entry(d).or_default().push(node);
                    }
                }
            }
            let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = slot_list
                .iter()
                .copied()
                .filter(|p| indegree[p] == 0)
                .map(std::cmp::Reverse)
                .collect();
            let mut ordered = Vec::with_capacity(slot_list.len());
            while let Some(std::cmp::Reverse(p)) = ready.pop() {
                ordered.push(p);
                if let Some(list) = dependents.get(&p) {
                    for &node in list.clone().iter() {
                        let deg = indegree.get_mut(&node).unwrap();
                        *deg -= 1;
                        if *deg == 0 {
                            ready.push(std::cmp::Reverse(node));
                        }
                    }
                }
            }
            let placed: BTreeSet<usize> = ordered.iter().copied().collect();
            let blocked: Vec<usize> = slot_list.iter().copied().filter(|p| !placed.contains(p)).collect();
            ordered.extend(blocked);
            for (ordered_pos, slot) in ordered.into_iter().zip(slot_list.iter().copied()) {
                out.insert(ordered_pos, slot);
            }
        }
        out
    }

    /// 主回放。opening 为已归集分户的日初（借/贷已按科目方向折算，正向在 debit、反向在 credit）；
    /// rows 为全部归集分录（按日期升序）；moves 为已确认承接（含票据与暂估）。
    #[cfg(test)]
    pub fn run(
        &mut self,
        opening: &[OpeningRow],
        rows: &[Posting],
        moves: Vec<Move>,
    ) -> Result<Vec<super::engine::PartyResult>> {
        self.run_cancellable(opening, rows, moves, &|| false)
    }

    pub fn run_cancellable(
        &mut self,
        opening: &[OpeningRow],
        rows: &[Posting],
        moves: Vec<Move>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<super::engine::PartyResult>> {
        ensure!(!cancelled(), "已取消计算");
        // 原账行号与事项编号唯一。
        let mut row_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        row_ids.sort_unstable();
        ensure!(
            row_ids.windows(2).all(|w| w[0] != w[1]),
            "往来承接须使用唯一的原账行号"
        );
        let mut ids: Vec<&str> = moves.iter().map(|m| m.id.as_str()).collect();
        ids.sort_unstable();
        ensure!(
            ids.windows(2).all(|w| w[0] != w[1]),
            "四类承接的事项编号须唯一，请核对重复的事项编号"
        );
        // 活跃分户：有期初或有发生的分户及承接双方与待核实涉及户。
        let mut active: Vec<(String, String)> = Vec::new();
        let push_active = |k: (String, String), v: &mut Vec<(String, String)>| {
            if !v.contains(&k) {
                v.push(k);
            }
        };
        for r in opening {
            push_active((r.code.clone(), r.unit.clone()), &mut active);
        }
        for r in rows {
            push_active(r.key(), &mut active);
        }
        for m in &moves {
            push_active(m.source.key(), &mut active);
            push_active(m.target.key(), &mut active);
        }
        for p in &self.pending {
            for k in &p.keys {
                push_active(k.clone(), &mut active);
            }
        }
        active.sort();

        let active_rows: Vec<&Posting> = rows
            .iter()
            .filter(|r| active.contains(&r.key()) && r.day <= self.cutoff)
            .collect();
        // 同日同分户出现的凭证评审组（多于一个时同日先后无依据）。
        let mut day_vouchers: BTreeMap<(String, String, String), BTreeSet<String>> = BTreeMap::new();
        for r in &active_rows {
            day_vouchers
                .entry((r.unit.clone(), r.code.clone(), r.day.clone()))
                .or_default()
                .insert(r.review_group());
        }

        // 各分户最早发生日：无起算日时按原逻辑取最早发生日前一天作为默认期初日。
        let mut earliest: BTreeMap<(String, String), String> = BTreeMap::new();
        for r in &active_rows {
            earliest.entry(r.key()).or_insert_with(|| r.day.clone());
        }
        // 期初建层：按真实借-贷方向入队，指定档按截止日顺延后取较老相交档。
        let ranges = self.buckets.ranges();
        let mut alloc_by_key: BTreeMap<(String, String), Vec<i64>> = BTreeMap::new();
        for (i, r) in opening.iter().enumerate() {
            ensure!(!cancelled(), "已取消计算");
            let key = (r.code.clone(), r.unit.clone());
            let sign = normal(&r.code);
            // data.rs 已把日初折成“正向为正、反向为负”，换算回真实借-贷净额。
            let raw = r
                .debit
                .checked_sub(r.credit)
                .and_then(|v| v.checked_mul(sign))
                .ok_or_else(|| anyhow::anyhow!("期初余额超出金额上限"))?;
            // 与原逻辑一致：即使期初净额为 0 也登记该分户（结果中保留 0 余额行）。
            let total = self.opening_raw.entry(key.clone()).or_default();
            *total = total.checked_add(raw).ok_or_else(|| anyhow::anyhow!("期初余额合计超出上限"))?;
            let dir = if raw > 0 { 1i64 } else if raw < 0 { -1 } else { continue };
            let effective: Option<String> = match &self.opening_date {
                Some(d) => Some(d.clone()),
                None => match earliest.get(&key) {
                    Some(d) => Some(
                        (Engine::day_of(d)? - chrono::Duration::days(1))
                            .format("%Y-%m-%d")
                            .to_string(),
                    ),
                    None => None,
                },
            };
            if !r.buckets.is_empty() {
                ensure!(
                    self.opening_date.is_some(),
                    "{}/{} 有期初账龄分档时须提供期初日期",
                    r.unit,
                    names(&r.code)
                );
                ensure!(
                    r.buckets.len() == ranges.len(),
                    "{}/{} 的期初指定档列数({})与分档数({})不一致",
                    r.unit,
                    names(&r.code),
                    r.buckets.len(),
                    ranges.len()
                );
                let sum: i64 = r.buckets.iter().sum();
                ensure!(
                    sum == raw.abs(),
                    "{}/{} 的期初分档与期初余额不一致",
                    r.unit,
                    names(&r.code)
                );
                let e = alloc_by_key.entry(key.clone()).or_default();
                if e.is_empty() {
                    *e = vec![0; ranges.len()];
                }
                for (slot, v) in e.iter_mut().zip(r.buckets.iter()) {
                    *slot += v;
                }
            }
            let layers = self.fifo.opening_layers(
                raw.abs(),
                if !r.buckets.is_empty() { Some(&r.buckets) } else { None },
                &ranges,
                effective.as_deref(),
            )?;
            for (part, layer) in layers.into_iter().enumerate() {
                let mut entry =
                    Entry::new(layer.source, layer.source_date, layer.amount, layer.days, layer.bucket);
                entry.raw_code = r.original_code.clone();
                entry.raw_name = r.original_name.clone();
                let lot = Lot {
                    original_code: r.original_code.clone(),
                    origin: format!("期初:{}:{}", i, part),
                    entry,
                    cents: layer.amount,
                    path: Vec::new(),
                    bill: r.bill.clone(),
                    temporary: r.temporary,
                    pending: Vec::new(),
                };
                // 队列 side 取真实余额方向：正余额入 +1，负余额入 -1（与原 Skill 一致）。
                self.add(&key, dir, lot);
            }
        }
        for (k, v) in alloc_by_key {
            self.opening_buckets.insert(k, v);
        }

        // 拆分暂估承接与普通承接：暂估走“先取余额、待冲额度扣回”的两段回放。
        let (temp_moves, regular_moves): (Vec<Move>, Vec<Move>) =
            moves.into_iter().partition(|m| m.kind == TEMPORARY);
        let mut accepted: Vec<Move> = Vec::new();
        for mv in regular_moves {
            if Self::reliable_order(&mv, &day_vouchers) {
                accepted.push(mv);
            } else {
                self.mark_pending(&mv, "同日涉及多个凭证，先后顺序须核实", mv.amount);
            }
        }
        let move_refs: Vec<&Move> = accepted.iter().collect();
        let temp_refs: Vec<&Move> = temp_moves.iter().collect();
        let replay = Self::replay_positions(&active_rows, &move_refs, &temp_refs);
        let pos = |p: usize| replay.get(&p).copied().unwrap_or(p);
        let mut rows_ordered = active_rows;
        if !replay.is_empty() {
            rows_ordered.sort_by_key(|r| pos(r.position));
        }

        // 转出预留与转入承接：同凭证可先入后出（转出与转入都在较早行发生）。
        let mut departures: BTreeMap<i64, Vec<Move>> = BTreeMap::new();
        let mut arrivals: BTreeMap<i64, Vec<Move>> = BTreeMap::new();
        let mut by_source: BTreeMap<i64, Vec<Move>> = BTreeMap::new();
        let mut first_departure: BTreeMap<i64, (i64, usize)> = BTreeMap::new();
        for mv in accepted {
            let same_voucher = mv.source.review_group() == mv.target.review_group();
            let mut first = (mv.source.id, pos(mv.source.position));
            if same_voucher && pos(mv.target.position) < first.1 {
                first = (mv.target.id, pos(mv.target.position));
            } else if mv.source.day == mv.target.day && pos(mv.target.position) < first.1 {
                self.mark_pending(&mv, "转入行记录在转出行之前，须核实记账顺序", mv.amount);
                continue;
            }
            by_source.entry(mv.source.id).or_default().push(mv.clone());
            let better = first_departure.get(&mv.source.id).is_none_or(|&(_, p)| first.1 < p);
            if better {
                first_departure.insert(mv.source.id, first);
            }
            let arrival_id = if same_voucher { first.0 } else { mv.target.id };
            arrivals.entry(arrival_id).or_default().push(mv);
        }
        for (sid, outgoing) in by_source {
            let Some((fid, _)) = first_departure.get(&sid) else { continue };
            let mut list = outgoing;
            // 同一转出行的指定批次与冲回先预留，各转入行仍在实际入账时承接。
            list.sort_by_key(|m| m.origin.is_empty() && m.reversal.is_empty());
            departures.entry(*fid).or_default().extend(list);
        }
        // 暂估承接两段队列：较早行取余额，较晚行入账或扣回待冲额度。
        let mut temp_first: BTreeMap<i64, Vec<Move>> = BTreeMap::new();
        let mut temp_last: BTreeMap<i64, Vec<Move>> = BTreeMap::new();
        for mv in temp_moves {
            let (first, last) = if (mv.source.day.clone(), mv.source.position)
                <= (mv.target.day.clone(), mv.target.position)
            {
                (&mv.source, &mv.target)
            } else {
                (&mv.target, &mv.source)
            };
            temp_first.entry(first.id).or_default().push(mv.clone());
            temp_last.entry(last.id).or_default().push(mv);
        }

        for row in rows_ordered {
            ensure!(!cancelled(), "已取消计算");
            // 账面借贷按原始发生额累计（红字为负值），与原账勾稽一致。
            *self.book_debits.entry(row.key()).or_default() += row.row.debit as i128;
            *self.book_credits.entry(row.key()).or_default() += row.row.credit as i128;
            // 转出：从转出侧队列按最老批次预留（承接的是现有余额批次）。
            if let Some(list) = departures.get(&row.id) {
                for mv in list {
                    let (pieces, shortage) = self.take(
                        &(mv.source.code.clone(), mv.source.unit.clone(), mv.side),
                        mv.amount,
                        if mv.source.code == "1121" { &mv.source.bill } else { "" },
                        &mv.reversal,
                        &mv.origin,
                        None,
                        true,
                    );
                    if shortage > 0 {
                        if mv.kind == BILL {
                            anyhow::bail!("{} 转出科目或指定票据余额不足，无法承接", mv.source.unit);
                        }
                        self.mark_pending(mv, "原款批次或未冲回余额不足，须核对原账及下游事项", mv.amount);
                        continue;
                    }
                    let slot = self.occupied.entry((mv.source.id, -mv.side)).or_default();
                    *slot += mv.amount;
                    let slot = self.occupied.entry((mv.target.id, mv.side)).or_default();
                    *slot += mv.amount;
                    if mv.target.day > self.cutoff {
                        for lot in &pieces {
                            self.record(mv, lot.cents, Some(lot), "转入记账日未到");
                        }
                    }
                    self.in_transit.insert(mv.id.clone(), pieces);
                }
            }
            // 转入：实际入账时承接。
            if let Some(list) = arrivals.get(&row.id) {
                for mv in list {
                    if let Some(pieces) = self.in_transit.remove(&mv.id) {
                        self.receive(mv, pieces);
                    }
                }
            }
            // 暂估两段回放：较早行预留暂估余额；正式先行时同步建立待冲额度层。
            if let Some(list) = temp_first.get(&row.id) {
                for mv in list {
                    let (pieces, missing) = self.take(
                        &(mv.source.code.clone(), mv.source.unit.clone(), mv.side),
                        mv.amount,
                        "",
                        "",
                        &Self::temp_origin(&mv.source, mv.side),
                        Some(&mv.source),
                        false,
                    );
                    self.in_transit.insert(mv.id.clone(), pieces.clone());
                    if missing > 0 {
                        self.record(mv, missing, None, "原款批次待核实");
                        self.mark_pending(
                            mv,
                            "暂估转科目涉及的原款余额不足，须核实付款或冲回去向",
                            missing,
                        );
                    }
                    if row.id == mv.target.id && !pieces.is_empty() {
                        // 正式先入账：原日期转给正式款；暂时重复的账面额度留到实际冲估日扣回。
                        self.receive_temporary(mv, pieces);
                        let days = (Engine::day_of(&self.cutoff)? - Engine::day_of(&row.day)?).num_days();
                        let entry = Entry::new(
                            row.day.clone(),
                            Some(row.day.clone()),
                            0,
                            days,
                            self.buckets.find(days) as i32,
                        );
                        let lot = Lot {
                            original_code: mv.source.row.original_code.clone(),
                            origin: format!("待冲额度:{}", mv.id),
                            entry,
                            cents: mv.amount - missing,
                            path: Vec::new(),
                            bill: String::new(),
                            temporary: mv.source.temporary,
                            pending: Vec::new(),
                        };
                        self.add(&row.key(), mv.side, lot);
                    }
                }
            }
            // 暂估较晚行：冲估实际发生时扣回待冲额度；剩余缺口按普通冲减核销余额。
            if let Some(list) = temp_last.get(&row.id) {
                for mv in list {
                    let pieces = self.in_transit.remove(&mv.id).unwrap_or_default();
                    if row.id == mv.target.id {
                        self.receive_temporary(mv, pieces);
                    } else if !pieces.is_empty() {
                        let need: i64 = pieces.iter().map(|l| l.cents).sum();
                        let (_, unmet) = self.take(
                            &(row.code.clone(), row.unit.clone(), mv.side),
                            need,
                            "",
                            "",
                            &format!("待冲额度:{}", mv.id),
                            None,
                            false,
                        );
                        self.ordinary(row, -mv.side, unmet)?;
                    }
                }
            }
            // 剩余普通发生：扣除转科目已占用与承接占用后按正常收付核销。
            let sign = normal(&row.code);
            for side in [sign, -sign] {
                let marked = if side == 1 { row.transfer_dr } else { row.transfer_cr };
                let occ = *self.occupied.get(&(row.id, side)).unwrap_or(&0);
                let residual = row.amount(side) - marked - occ;
                ensure!(residual >= 0, "原账第 {} 行承接额度超限", row.id);
                self.ordinary(row, side, residual)?;
            }
        }

        // 产出结果：按活跃分户聚合批次层（同源同链同待核的层合并为一笔）。
        let mut results = Vec::new();
        for key in &active {
            ensure!(!cancelled(), "已取消计算");
            let (unit, code) = (&key.1, &key.0);
            if !self.opening_raw.contains_key(key) && !self.book_debits.contains_key(key) {
                continue;
            }
            let sign = normal(code);
            let mut entries: Vec<Entry> = Vec::new();
            for side in [sign, -sign] {
                let mut groups: BTreeMap<(String, String, Vec<String>), Vec<&Lot>> = BTreeMap::new();
                if let Some(queue) = self.lots.get(&(code.clone(), unit.clone(), side)) {
                    for lot in queue {
                        groups
                            .entry((lot.origin.clone(), lot.entry.bill_note.clone(), lot.pending.clone()))
                            .or_default()
                            .push(lot);
                    }
                }
                for ((origin, _, pending), group) in groups {
                    let cents: i64 = group.iter().map(|l| l.cents).sum();
                    if cents == 0 {
                        continue;
                    }
                    let mut e = group[0].entry.clone();
                    e.amount = cents * side * sign;
                    e.bucket = if side == sign { e.bucket } else { -1 };
                    // 任一批次有承接链时整组逐批列示，来源与持有期可逐段核对。
                    if group.iter().any(|l| !l.path.is_empty()) {
                        e.continuity_parts = group.iter().map(|l| (l.cents, l.path.clone())).collect();
                    }
                    e.continuity_origin = origin.clone();
                    e.batch = origin;
                    e.continuity_pending = pending;
                    entries.push(e);
                }
            }
            let debit = money::seal(*self.book_debits.get(key).unwrap_or(&0))?;
            let credit = money::seal(*self.book_credits.get(key).unwrap_or(&0))?;
            let raw = *self.opening_raw.get(key).unwrap_or(&0);
            let balance = money::seal(raw as i128 + debit as i128 - credit as i128)? * sign;
            let sum: i128 = entries.iter().map(|e| e.amount as i128).sum();
            ensure!(
                sum == balance as i128,
                "{}/{} 批次与原账分户余额不平衡",
                unit,
                names(code)
            );
            let mut buckets = vec![0i64; self.buckets.ranges().len()];
            for e in &entries {
                if e.bucket >= 0 {
                    buckets[e.bucket as usize] += e.amount;
                }
            }
            let negative: i64 = entries.iter().filter(|e| e.amount < 0).map(|e| e.amount).sum();
            results.push(super::engine::PartyResult {
                code: code.clone(),
                name: names(code).to_owned(),
                unit: unit.clone(),
                direction: if sign == 1 { "debit" } else { "credit" }.into(),
                opening: raw * sign,
                debit,
                credit,
                closing: balance,
                entries,
                buckets,
                negative,
                opening_buckets: self.opening_buckets.get(key).cloned().unwrap_or_default(),
                opening_date: self.opening_date.clone(),
                origin_start: self.opening_date.clone(),
            });
        }
        Ok(results)
    }
}

/// 期末涉及分户：最终结果中仍带该待核实标识的批次所在分户（不重复计）。
pub fn closing_keys(
    results: &[super::engine::PartyResult],
    id: &str,
) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = Vec::new();
    for r in results {
        for e in &r.entries {
            if e.continuity_pending.iter().any(|p| p == id) {
                let key = (r.code.clone(), r.unit.clone());
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
    }
    keys.sort();
    keys
}

/// 暂估识别：摘要补足暂估身份与冲回引用（identify_temporary 端口）。
/// 冲回摘要引用原暂估凭证时，按同单位同科目、月号（或年月日/凭证字）唯一匹配回填。
#[cfg(test)]
pub fn identify_temporary(rows: &mut [Posting], cutoff: &str) -> Vec<Record> {
    identify_temporary_cancellable(rows, cutoff, &|| false).unwrap_or_default()
}

pub fn identify_temporary_cancellable(
    rows: &mut [Posting],
    cutoff: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Record>> {
    ensure!(!cancelled(), "已取消计算");
    struct Event {
        index: usize,
        basis: &'static str,
        inc: i64,
        dec: i64,
        day: chrono::NaiveDate,
        reference: i64,
    }
    let mut events: Vec<Event> = Vec::new();
    let mut records = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        ensure!(!cancelled(), "已取消计算");
        if row.day.as_str() > cutoff {
            continue;
        }
        let Ok(day) = chrono::NaiveDate::parse_from_str(&row.day, "%Y-%m-%d") else { continue };
        let memo = row.memo().to_owned();
        let sign = normal(&row.code);
        let (inc, dec) = if sign == 1 { (row.debit, row.credit) } else { (row.credit, row.debit) };
        let mut basis = "";
        if row.temporary {
            basis = "原科目名称明确为暂估";
        } else if TEMPORARY_MEMO.is_match(&memo)
            && !NOT_TEMPORARY_MEMO.is_match(&memo)
        {
            // 收到发票转正式的新增即使提到旧暂估，也不能再次标成暂估。
            let formal = inc > 0
                && (memo.contains("正式") || FORMAL_INVOICE.is_match(&memo))
                && !NOT_INVOICE_YET.is_match(&memo);
            if !formal {
                basis = "摘要明确为暂估或暂估冲回";
            }
        }
        // 红冲分录可只写原凭证号，不重复写“暂估”；仅唯一命中后才补标。
        if !basis.is_empty() || (dec > 0 && REF_REDUCE.is_match(&memo)) {
            events.push(Event { index, basis, inc, dec, day, reference: 0 });
        }
    }
    let originals: Vec<(usize, i64, chrono::NaiveDate)> = events
        .iter()
        .filter(|e| e.inc > 0 && !is_payment_or_return(&rows[e.index].memo()))
        .map(|e| (e.index, e.inc, e.day))
        .collect();
    for event in events.iter_mut() {
        ensure!(!cancelled(), "已取消计算");
        let row = &rows[event.index];
        let memo = row.memo();
        if event.dec <= 0 || is_payment_or_return(memo) || !REF_REDUCE.is_match(memo) {
            continue;
        }
        // 摘要中的引用：完整日期+凭证字+号，或“月#号”简式。
        let reference = (|| -> Option<(i32, u32, u32, Option<String>, i64)> {
            if let Some(cap) = REF_FULL.captures(memo) {
                let year: i32 = cap.get(1)?.as_str().parse().ok()?;
                let month: u32 = cap.get(2)?.as_str().parse().ok()?;
                let day: u32 = cap.get(3)?.as_str().parse().ok()?;
                let word = Some(cap.get(4)?.as_str().to_owned());
                let number: i64 = cap.get(5)?.as_str().parse().ok()?;
                return Some((year, month, day, word, number));
            }
            let cap = REF_SHORT.captures(memo)?;
            let year = cap
                .get(1)
                .and_then(|m| m.as_str().parse::<i32>().ok())
                .map(|y| if y < 100 { y + 2000 } else { y });
            let month: u32 = cap.get(2)?.as_str().parse().ok()?;
            let number: i64 = cap.get(3)?.as_str().parse().ok()?;
            Some((year.unwrap_or(0), month, 0, None, number))
        })();
        let Some((year, month, ref_day, word, number)) = reference else { continue };
        let mut candidates: Vec<i64> = Vec::new();
        for (oindex, oinc, oday) in &originals {
            let orow = &rows[*oindex];
            if orow.unit != row.unit || orow.code != row.code
                || orow.row.original_code != row.row.original_code || !is_settlement_party(&orow.unit) {
                continue;
            }
            if oday > &event.day || *oindex == event.index {
                continue;
            }
            if oday.month() != month {
                continue;
            }
            let ono = REF_VOUCHER_NO
                .captures(&orow.row.no)
                .and_then(|c| c.get(2).map(|m| m.as_str().to_owned()));
            let Some(ono) = ono else { continue };
            let Ok(orig_no) = ono.parse::<i64>() else { continue };
            if orig_no != number {
                continue;
            }
            if year != 0 && oday.year() != year {
                continue;
            }
            if ref_day != 0 && oday.day() != ref_day {
                continue;
            }
            if let Some(word) = &word {
                // 原 Python 的凭证号为“字-号”合并串，凭证字取 group(1)；本工程拆为
                // row.word（凭证字）与 row.no（纯号），故凭证字直接与 row.word 比对。
                let ow = orow.row.word.trim().trim_end_matches(['-', '—']).to_owned();
                if &ow != word {
                    continue;
                }
            }
            if *oinc < event.dec {
                continue;
            }
            candidates.push(orow.id);
        }
        if candidates.len() == 1 {
            event.reference = candidates[0];
        }
    }
    for event in &events {
        ensure!(!cancelled(), "已取消计算");
        if event.basis.is_empty() && event.reference == 0 {
            continue;
        }
        let row = &mut rows[event.index];
        row.temporary = true;
        if event.reference != 0 {
            row.ref_temporary_origin = event.reference.to_string();
        }
        let basis = if event.reference != 0 {
            "冲回摘要引用原暂估凭证，同单位、同科目、发生日和金额范围核对一致"
        } else {
            event.basis
        };
        records.push(Record {
            id: format!("暂估:{}", row.id),
            kind: "暂估识别".into(),
            from_unit: row.unit.clone(),
            from_code: row.code.clone(),
            to_unit: String::new(),
            to_code: String::new(),
            amount: row.debit.max(row.credit),
            origin_date: Some(row.day.clone()),
            basis: basis.into(),
            status: "已识别".into(),
            path: String::new(),
        });
    }
    Ok(records)
}

/// 暂估与正式往来的内部转科目承接标记（mark_transfers 端口）。
/// 同一（单位，归集类别）内暂估减少与正式增加按发生顺序等额承接（原地递减剩余可用额，
/// 同一笔正式额度不被多次匹配），占用部分记入 transfer_dr/transfer_cr，不再作为普通收付；
/// 正常科目明示“转暂估”时反向承接（减少向=正常行、增加向=暂估行）。
#[cfg(test)]
pub fn mark_transfers(rows: &mut [Posting], cutoff: &str) -> Vec<Move> {
    mark_transfers_cancellable(rows, cutoff, &|| false).unwrap_or_default()
}

pub fn mark_transfers_cancellable(
    rows: &mut [Posting],
    cutoff: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Move>> {
    ensure!(!cancelled(), "已取消计算");
    fn carry(
        rows: &mut [Posting],
        outgoing: &[(usize, i64)],        // (行, 剩余减少额)
        incoming: &mut [(usize, i64)],    // (行, 剩余增加额，原地递减)
        sign: i64,
        moves: &mut Vec<Move>,
    ) {
        for &(oi, mut out_left) in outgoing {
            for slot in 0..incoming.len() {
                if out_left <= 0 {
                    break;
                }
                let (ii, in_left) = incoming[slot];
                if in_left <= 0 {
                    continue;
                }
                // 跨原科目须有同凭证或转正式依据，不拿同大类的其他采购补足冲估。
                let (from, to) = (&rows[oi], &rows[ii]);
                if from.row.original_code != to.row.original_code && from.temporary
                    && from.review_group() != to.review_group()
                    && !((to.memo().contains("正式") || FORMAL_INVOICE.is_match(to.memo()))
                        && !NOT_INVOICE_YET.is_match(to.memo()))
                {
                    continue;
                }
                let (od, iday) = (rows[oi].day.clone(), rows[ii].day.clone());
                // 同月先正式入账后冲估可承接；更早月份的普通业务不用于本次转入。
                if iday < od && iday.as_str()[..7] != od.as_str()[..7] {
                    continue;
                }
                let amount = out_left.min(in_left);
                if amount <= 0 {
                    continue;
                }
                out_left -= amount;
                incoming[slot].1 -= amount;
                rows[oi].transfer_side(-sign, amount);
                rows[ii].transfer_side(sign, amount);
                let index = moves.len();
                moves.push(Move {
                    source: rows[oi].clone(),
                    target: rows[ii].clone(),
                    side: sign,
                    amount,
                    kind: TEMPORARY,
                    basis: "FIFO，保留原余额层及其发生日期".into(),
                    id: format!("暂估:{}:{}:{}", rows[oi].id, rows[ii].id, index),
                    reversal: String::new(),
                    origin: String::new(),
                    ordered: false,
                });
            }
        }
    }
    let mut moves: Vec<Move> = Vec::new();
    let mut groups: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    let mut group_order: Vec<(String, String)> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        ensure!(!cancelled(), "已取消计算");
        if r.day.as_str() > cutoff || !is_settlement_party(&r.unit) {
            continue;
        }
        if is_payment_or_return(r.memo()) {
            continue;
        }
        let key = (r.unit.clone(), r.code.clone());
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
        }
        groups.entry(key).or_default().push(i);
    }
    for key in group_order {
        ensure!(!cancelled(), "已取消计算");
        let Some(mut idx) = groups.remove(&key) else { continue };
        idx.sort_by(|&a, &b| rows[a].day.cmp(&rows[b].day));
        let code = key.1.clone();
        let sign = normal(&code);
        let mut temp_dec: Vec<(usize, i64)> = Vec::new();
        let mut normal_inc: Vec<(usize, i64)> = Vec::new();
        for &i in &idx {
            let r = &rows[i];
            let (inc, dec) = if sign == 1 { (r.debit, r.credit) } else { (r.credit, r.debit) };
            if r.temporary {
                temp_dec.push((i, dec));
            } else {
                normal_inc.push((i, inc));
            }
        }
        if temp_dec.is_empty() || normal_inc.is_empty() {
            continue;
        }
        // 暂估冲减按发生顺序消耗正式新增（rows 已按日期升序）。
        carry(rows, &temp_dec, &mut normal_inc, sign, &mut moves);
        // 正常科目转回暂估须明示转暂估；普通核销与暂估新增不能自动互相抵消。
        let temp_inc: Vec<(usize, i64)> = temp_dec
            .iter()
            .map(|&(i, _)| {
                let r = &rows[i];
                (i, if sign == 1 { r.debit } else { r.credit })
            })
            .filter(|&(_, v)| v > 0)
            .collect();
        let reverse_dec: Vec<(usize, i64)> = normal_inc
            .iter()
            .map(|&(i, _)| {
                let r = &rows[i];
                (i, if sign == 1 { r.credit } else { r.debit })
            })
            .filter(|&(i, _)| REVERSE_TO_TEMP.is_match(rows[i].memo()))
            .collect();
        if !reverse_dec.is_empty() && !temp_inc.is_empty() {
            let mut temp_inc_rem = temp_inc.clone();
            carry(rows, &reverse_dec, &mut temp_inc_rem, sign, &mut moves);
        }
    }
    Ok(moves)
}

impl Posting {
    /// 登记某一方向的转科目占用：side=1 记借方标记，side=-1 记贷方标记。
    fn transfer_side(&mut self, side: i64, amount: i64) {
        if side == 1 {
            self.transfer_dr += amount;
        } else {
            self.transfer_cr += amount;
        }
    }
}

/// 减旧余额份额：同分户按日期滚动净额，统计每行每向真正减少旧余额的部分（_role_amounts 端口）。
/// 返回 (行, 方向) → (减少旧余额份额, 新增余额份额)。
fn role_amounts(
    rows: &[Posting],
    opening_net: &BTreeMap<(String, String), i64>,
) -> BTreeMap<(i64, i64), (i64, i64)> {
    let mut net: BTreeMap<(String, String), i128> =
        opening_net.iter().map(|(k, v)| (k.clone(), *v as i128)).collect();
    let mut roles = BTreeMap::new();
    for r in rows {
        let key = r.key();
        let mut before = *net.entry(key.clone()).or_default();
        let sign = normal(&r.code);
        for side in [sign, -sign] {
            let amount = r.amount(side) as i128;
            let reduced = if before * (side as i128) < 0 {
                before.abs().min(amount)
            } else {
                0
            };
            roles.insert((r.id, side), (reduced as i64, (amount - reduced) as i64));
            before += amount * (side as i128);
        }
        net.insert(key, before);
    }
    roles
}

fn room(r: &Posting, side: i64, used: &BTreeMap<(i64, i64), i64>) -> i64 {
    let marked = if side == 1 { r.transfer_dr } else { r.transfer_cr };
    r.amount(side) - marked - *used.get(&(r.id, side)).unwrap_or(&0)
}

/// 双方额度唯一的承接方向：两侧可用额都覆盖金额且方向唯一。
/// 人工决定指定原款方向时限定承接方向（借方→side=1，贷方→side=-1），其余沿用唯一方向校验。
fn unique_side_dir(
    s: &Posting,
    t: &Posting,
    amount: i64,
    used: &BTreeMap<(i64, i64), i64>,
    direction: &str,
) -> Result<i64> {
    let want = match direction.trim() {
        "借方" => Some(1i64),
        "贷方" => Some(-1i64),
        _ => None,
    };
    let Some(want) = want else {
        return unique_side(s, t, amount, used);
    };
    let sides: Vec<i64> = [-1i64, 1]
        .into_iter()
        .filter(|&cand| {
            cand == want && room(s, -cand, used) >= amount && room(t, cand, used) >= amount
        })
        .collect();
    ensure!(
        sides.len() == 1,
        "原账行 {} → {} 使用额度不足、重复占用或借贷方向不明确",
        s.id,
        t.id
    );
    Ok(sides[0])
}

fn unique_side(s: &Posting, t: &Posting, amount: i64, used: &BTreeMap<(i64, i64), i64>) -> Result<i64> {
    let mut side = 0i64;
    for cand in [-1i64, 1] {
        if room(s, -cand, used) >= amount && room(t, cand, used) >= amount {
            ensure!(side == 0, "原账行 {} → {} 借贷方向不明确", s.id, t.id);
            side = cand;
        }
    }
    ensure!(side != 0, "原账行 {} → {} 使用额度不足或重复占用", s.id, t.id);
    Ok(side)
}

/// 从输入构建 Posting 列表（已按方向归集、红字归一化、日期升序并赋予全局行序）。
pub fn postings(rows: &[JournalRow]) -> Vec<Posting> {
    let mut out: Vec<Posting> = rows
        .iter()
        .map(|r| {
            // 红字归一化：负借方计入贷方，负贷方计入借方，保留真实业务方向。
            let debit = r.debit.max(0) + (-r.credit).max(0);
            let credit = r.credit.max(0) + (-r.debit).max(0);
            Posting {
                row: r.clone(),
                id: r.id,
                position: 0,
                day: r.date.clone(),
                code: r.code.clone(),
                unit: if r.unit.trim().is_empty() { BLANK_DETAIL.to_owned() } else { r.unit.clone() },
                debit,
                credit,
                transfer_dr: 0,
                transfer_cr: 0,
                temporary: r.temporary,
                bill: r.bill.clone(),
                order_reliable: false,
                ref_temporary_origin: String::new(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.day.cmp(&b.day).then(a.id.cmp(&b.id)));
    for (i, p) in out.iter_mut().enumerate() {
        p.position = i;
    }
    out
}

/// 人工决定的顺序依据：原 Python `bool(text(decision.get('顺序依据')))`，
/// 只认人工显式填写的顺序依据字段，不从依据文本中的“先/后/顺序”字样推断。
fn decision_ordered(d: &super::input::Review) -> bool {
    !d.order_basis.trim().is_empty()
}

/// 转移识别（review_transfers 的核心端口，移植自 往来转移识别.py）：
/// 人工决定按事项编号只取最新一条（改判覆盖旧判断）；仅“承接原款”生成连续承接，
/// “按新款计龄”“排除”按唯一方向登记占用防止自动识别重复使用，“退回待核实”留待核实；
/// 同日同凭证、跨日/跨凭证具名路线（如“将甲户余额转至乙户”）、无凭证号同日组
/// 按原算法识别候选；仅证据明确且两边唯一对应时自动承接，其余列待核实（成对候选）。
#[cfg(test)]
pub fn review_transfers(
    rows: &[Posting],
    opening_net: &BTreeMap<(String, String), i64>,
    cutoff: &str,
    decisions: &[super::input::Review],
    reserved: &BTreeMap<(i64, i64), i64>,
) -> Result<(Vec<Move>, Vec<Pending>, Vec<Record>)> {
    review_transfers_cancellable(rows, opening_net, cutoff, decisions, reserved, &|| false)
}

pub fn review_transfers_cancellable(
    rows: &[Posting],
    opening_net: &BTreeMap<(String, String), i64>,
    cutoff: &str,
    decisions: &[super::input::Review],
    reserved: &BTreeMap<(i64, i64), i64>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<Move>, Vec<Pending>, Vec<Record>)> {
    ensure!(!cancelled(), "已取消计算");
    let mut accepted = Vec::new();
    let mut pending = Vec::new();
    let mut local = Vec::new();
    let mut used: BTreeMap<(i64, i64), i64> = reserved.clone();
    let by_id: BTreeMap<i64, &Posting> = rows.iter().map(|r| (r.id, r)).collect();
    let roles = role_amounts(rows, opening_net);
    // 每个事项编号只取最新有效决定（save_review 追加留痕，最新一条为准），保留原相对顺序。
    let mut last_pos: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, d) in decisions.iter().enumerate() {
        last_pos.insert(d.id.as_str(), i);
    }
    let latest: Vec<&super::input::Review> = decisions
        .iter()
        .enumerate()
        .filter(|(i, d)| last_pos.get(d.id.as_str()) == Some(i))
        .map(|(_, d)| d)
        .collect();
    let mut reviewed: BTreeSet<i64> = BTreeSet::new();
    for d in &latest {
        ensure!(!cancelled(), "已取消计算");
        // 多行候选退回待核实：按保存时保留的整组原账行恢复待核实，不默认取前两行。
        if d.decision == "退回待核实" && d.pending_rows.len() > 2 {
            let mut rows: Vec<i64> = Vec::new();
            for id in d.pending_rows.iter().copied().chain([d.source_row, d.target_row]) {
                if id > 0 && by_id.contains_key(&id) && !rows.contains(&id) {
                    rows.push(id);
                }
            }
            if rows.is_empty() {
                local.push(Record {
                    id: d.id.clone(),
                    kind: "转户确认".into(),
                    from_unit: String::new(),
                    from_code: String::new(),
                    to_unit: String::new(),
                    to_code: String::new(),
                    amount: d.amount,
                    origin_date: None,
                    basis: d.basis.clone(),
                    status: "需复核".into(),
                    path: "原行号不在本次原账，须按新账重新确认".into(),
                });
                continue;
            }
            for id in &rows {
                reviewed.insert(*id);
            }
            let mut keys: Vec<(String, String)> = rows
                .iter()
                .filter_map(|id| by_id.get(id).map(|r| r.key()))
                .collect();
            keys.sort();
            keys.dedup();
            let reason = if d.basis.trim().is_empty() {
                "退回待核实".into()
            } else {
                d.basis.trim().to_owned()
            };
            pending.push(Pending {
                id: d.id.clone(),
                reason,
                rows,
                keys,
                amount: d.amount,
            });
            continue;
        }
        let Some((s, t)) = by_id.get(&d.source_row).zip(by_id.get(&d.target_row)) else {
            // 导账或清结果后原行号不在本次原账：按规格“按新凭证与分录重新匹配，需复核”，
            // 不自动影响新账，也不中断计算。
            local.push(Record {
                id: d.id.clone(),
                kind: "转户确认".into(),
                from_unit: String::new(),
                from_code: String::new(),
                to_unit: String::new(),
                to_code: String::new(),
                amount: d.amount,
                origin_date: None,
                basis: d.basis.clone(),
                status: "需复核".into(),
                path: "原行号不在本次原账，须按新账重新确认".into(),
            });
            continue;
        };
        if s.day.as_str() > cutoff {
            continue;
        }
        reviewed.insert(s.id);
        reviewed.insert(t.id);
        let amount = d.amount;
        let basis = d.basis.trim();
        if d.decision == "退回待核实" {
            local.push(Record {
                id: d.id.clone(),
                kind: "转户确认".into(),
                from_unit: s.unit.clone(),
                from_code: s.code.clone(),
                to_unit: t.unit.clone(),
                to_code: t.code.clone(),
                amount,
                origin_date: Some(s.day.clone()),
                basis: d.basis.clone(),
                status: "退回待核实".into(),
                path: String::new(),
            });
            let mut rows = vec![s.id];
            if t.id != s.id {
                rows.push(t.id);
            }
            let mut keys = vec![s.key(), t.key()];
            keys.sort();
            keys.dedup();
            pending.push(Pending {
                id: d.id.clone(),
                reason: if basis.is_empty() {
                    "退回待核实".into()
                } else {
                    basis.to_owned()
                },
                rows,
                keys,
                amount,
            });
            continue;
        }
        if d.decision == "排除" {
            ensure!(amount > 0 && !basis.is_empty(), "排除决定须有金额及依据");
            let side = unique_side(s, t, amount, &used)?;
            let slot = used.entry((s.id, -side)).or_default();
            *slot += amount;
            let slot = used.entry((t.id, side)).or_default();
            *slot += amount;
            local.push(Record {
                id: format!("排除:{}:{}", s.id, t.id),
                kind: "转户排除".into(),
                from_unit: s.unit.clone(),
                from_code: s.code.clone(),
                to_unit: t.unit.clone(),
                to_code: t.code.clone(),
                amount,
                origin_date: Some(s.day.clone()),
                basis: d.basis.clone(),
                status: "已排除".into(),
                path: String::new(),
            });
            continue;
        }
        if d.decision != "承接原款" && d.decision != "按新款计龄" {
            anyhow::bail!("未知核实决定 {}", d.decision);
        }
        ensure!(
            s.key() != t.key()
                && s.code != "1121"
                && t.code != "1121"
                && is_settlement_party(&s.unit)
                && is_settlement_party(&t.unit),
            "普通往来转移须有明确分户，且单位或八类科目至少变化一项"
        );
        ensure!(s.day <= t.day, "往来转移的记账顺序有误：{} → {}", s.id, t.id);
        ensure!(amount > 0 && !basis.is_empty(), "转户确认须有金额及依据");
        let side = unique_side_dir(s, t, amount, &used, &d.origin_direction)?;
        let slot = used.entry((s.id, -side)).or_default();
        *slot += amount;
        let slot = used.entry((t.id, side)).or_default();
        *slot += amount;
        let kind = if s.unit != t.unit { CROSS_UNIT } else { CROSS_ACCOUNT };
        if d.decision == "承接原款" {
            let mv = Move {
                source: (*s).clone(),
                target: (*t).clone(),
                side,
                amount,
                kind,
                basis: d.basis.clone(),
                id: d.id.clone(),
                reversal: d.reversal.trim().to_owned(),
                origin: d.batch.clone(),
                ordered: decision_ordered(d),
            };
            accepted.push(mv.clone());
            local.push(Record {
                id: mv.id.clone(),
                kind: mv.kind.to_owned(),
                from_unit: mv.source.unit.clone(),
                from_code: mv.source.code.clone(),
                to_unit: mv.target.unit.clone(),
                to_code: mv.target.code.clone(),
                amount: mv.amount,
                origin_date: Some(mv.source.day.clone()),
                basis: mv.basis.clone(),
                status: "已承接".into(),
                path: String::new(),
            });
        } else {
            // 按新款计龄：不连续计龄，仅登记占用并留证据，防止自动识别再捡回同一笔金额。
            local.push(Record {
                id: d.id.clone(),
                kind: kind.to_owned(),
                from_unit: s.unit.clone(),
                from_code: s.code.clone(),
                to_unit: t.unit.clone(),
                to_code: t.code.clone(),
                amount,
                origin_date: Some(s.day.clone()),
                basis: d.basis.clone(),
                status: "按新款计龄".into(),
                path: String::new(),
            });
        }
    }

    // 自动识别与候选生成：移植自 Python 往来转移识别（凭证组 / 具名路线 / 无凭证号同日组）。
    let all_names: BTreeSet<String> = rows
        .iter()
        .filter(|r| is_settlement_party(&r.unit))
        .map(|r| r.unit.clone())
        .collect();
    let mut hints: BTreeSet<i64> = BTreeSet::new();
    for r in rows {
        ensure!(!cancelled(), "已取消计算");
        if TRANSFER_WORDS.is_match(r.memo()) {
            hints.insert(r.id);
        }
        if let Some((src, tgt, _, _)) = named_route_captures(&clean_memo(r.memo())) {
            if all_names.contains(&src) && src != tgt {
                // 具名路线源/目标即为实际户名：按原算法进入 hints（并进入具名分组）。
                hints.insert(r.id);
            } else if r.code != "1121"
                && is_settlement_party(&r.unit)
                && all_names.iter().any(|n| !n.is_empty() && src.contains(n.as_str()))
                && all_names.iter().any(|n| !n.is_empty() && tgt.contains(n.as_str()))
            {
                // 如“甲公司应收账款转给乙公司”：摘要指向户名但写法不完整，只生成待核实候选，
                // 不自动承接（须人工确认“承接原款”）。
                hints.insert(r.id);
            }
        }
    }
    let mut voucher_groups: BTreeMap<(String, String, String), Vec<&Posting>> = BTreeMap::new();
    let mut unnumbered: BTreeMap<String, Vec<&Posting>> = BTreeMap::new();
    let mut named: BTreeMap<(String, String), Vec<&Posting>> = BTreeMap::new();
    let mut vouchers: BTreeMap<String, Vec<&Posting>> = BTreeMap::new();
    let mut explicit_refs: BTreeMap<String, Vec<&Posting>> = BTreeMap::new();
    for r in rows {
        ensure!(!cancelled(), "已取消计算");
        if r.code == "1121" || !is_settlement_party(&r.unit) {
            continue;
        }
        if !r.row.no.is_empty() {
            voucher_groups
                .entry((r.day.clone(), r.row.word.clone(), r.row.no.clone()))
                .or_default()
                .push(r);
        } else if r.day.as_str() <= cutoff {
            unnumbered.entry(r.day.clone()).or_default().push(r);
        }
        if !r.row.no.is_empty() {
            let label = if r.row.word.is_empty() {
                r.row.no.clone()
            } else {
                format!("{}-{}", r.row.word, r.row.no)
            };
            vouchers.entry(label).or_default().push(r);
            vouchers.entry(r.row.no.clone()).or_default().push(r);
        }
        if !r.row.voucher.is_empty() {
            vouchers.entry(r.row.voucher.clone()).or_default().push(r);
        }
        // 仅按真实导入的摘要字段识别凭证引用（本账套无独立业务单号列）。
        for cap in LINK.captures_iter(r.memo()) {
            if let Some(m) = cap.name("ref") {
                explicit_refs
                    .entry(m.as_str().to_owned())
                    .or_default()
                    .push(r);
            }
        }
        if let Some((src, tgt, _, _)) = named_route_captures(&clean_memo(r.memo())) {
            if all_names.contains(&src) && src != tgt {
                named.entry((src.clone(), tgt.clone())).or_default().push(r);
                if r.unit != src && r.unit != tgt {
                    named.entry((src, r.unit.clone())).or_default().push(r);
                }
            }
        }
    }
    let mut state = DetectState {
        used,
        accepted,
        pending,
        local,
        generated: BTreeMap::new(),
    };
    let rf = DetectRefs {
        cutoff,
        roles: &roles,
        hints: &hints,
        decided: &reviewed,
    };
    let mut covered: BTreeSet<i64> = BTreeSet::new();
    let mut seen_linked: Vec<Vec<i64>> = Vec::new();
    for ((day, _word, no), group) in &voucher_groups {
        ensure!(!cancelled(), "已取消计算");
        if group.is_empty() {
            continue;
        }
        let ident = format!("凭证:{}:{}:{}", day, no, group[0].id);
        let _ = inspect_group(&mut state, &rf, group, &ident, true, false, false);
    }
    for (reference, group) in &explicit_refs {
        ensure!(!cancelled(), "已取消计算");
        let mut related_map: BTreeMap<i64, &Posting> = BTreeMap::new();
        for r in group {
            related_map.insert(r.id, *r);
        }
        let linked_group: Vec<&Posting> =
            vouchers.get(reference).cloned().unwrap_or_default();
        for r in &linked_group {
            related_map.insert(r.id, *r);
        }
        let related: Vec<&Posting> = related_map.values().copied().collect();
        if related.len() < 2 {
            continue;
        }
        let referenced = !linked_group.is_empty()
            && group.iter().any(|r| {
                LINK.captures_iter(r.memo()).any(|c| {
                    c.name("ref").map(|m| m.as_str() == reference).unwrap_or(false)
                })
            });
        let distinct_groups: BTreeSet<String> =
            related.iter().map(|r| r.review_group()).collect();
        let any_voucher = related.iter().any(|r| !r.row.no.is_empty());
        if !(distinct_groups.len() > 1 || !any_voucher) {
            continue;
        }
        let key_ids: Vec<i64> = related_map.keys().copied().collect();
        if seen_linked.contains(&key_ids) {
            continue;
        }
        let ident = format!("引用:{}:{}", reference, key_ids[0]);
        if let Some(touched) =
            inspect_group(&mut state, &rf, &related, &ident, false, true, referenced)
        {
            seen_linked.push(key_ids);
            covered.extend(touched);
        }
    }
    for ((old, new), grp) in &named {
        ensure!(!cancelled(), "已取消计算");
        let group: Vec<&Posting> = grp
            .iter()
            .copied()
            .filter(|r| {
                !covered.contains(&r.id)
                    && detect_room(r, 1, &state.used).max(detect_room(r, -1, &state.used)) > 0
            })
            .collect();
        if group.is_empty() {
            continue;
        }
        let distinct: BTreeSet<String> = group.iter().map(|r| r.review_group()).collect();
        if distinct.len() < 2 || !group.iter().any(|r| r.day.as_str() <= cutoff) {
            continue;
        }
        // 同一摘要反复出现时，仅拆开前一笔已转入、下一笔才转出的独立往来。
        let mut sequential = group.len() % 2 == 0;
        if sequential {
            for pair in group.chunks(2) {
                let (s, t) = (pair[0], pair[1]);
                if s.unit != *old
                    || t.unit != *new
                    || (s.debit, s.credit) != (t.credit, t.debit)
                {
                    sequential = false;
                    break;
                }
            }
        }
        if sequential {
            let mut k = 1usize;
            while k + 1 < group.len() {
                if !(group[k].day < group[k + 1].day) {
                    sequential = false;
                    break;
                }
                k += 2;
            }
        }
        if sequential {
            for pair in group.chunks(2) {
                let ident = format!("转户:{}:{}:{}", old, new, pair[0].id);
                if let Some(touched) =
                    inspect_group(&mut state, &rf, pair, &ident, false, true, false)
                {
                    covered.extend(touched);
                }
            }
        } else {
            let ident = format!("转户:{}:{}:{}", old, new, group[0].id);
            if let Some(touched) =
                inspect_group(&mut state, &rf, &group, &ident, false, true, false)
            {
                covered.extend(touched);
            }
        }
    }
    for (day, grp) in &unnumbered {
        ensure!(!cancelled(), "已取消计算");
        let group: Vec<&Posting> = grp.iter().copied().filter(|r| !covered.contains(&r.id)).collect();
        if group.len() >= 2 {
            let ident = format!("无凭证号:{}:{}", day, group[0].id);
            let _ = inspect_group(&mut state, &rf, &group, &ident, false, false, false);
        }
    }
    // 跨日转户线索：本账套无独立业务单号/记账顺序列，不新增列也不造凭据。
    // 仅有真实摘要中的转户提示而未能由同凭证/具名路线/凭证引用唯一核实的，
    // 按真实线索列为待核实，不自动承接；无任何线索的普通同额分录不生成候选。
    {
        let leftovers: Vec<&Posting> = rows
            .iter()
            .filter(|r| {
                r.code != "1121"
                    && is_settlement_party(&r.unit)
                    && r.day.as_str() <= cutoff
                    && !rf.decided.contains(&r.id)
                    && !covered.contains(&r.id)
                    && rf.hints.contains(&r.id)
                    && detect_room(r, 1, &state.used).max(detect_room(r, -1, &state.used)) > 0
                    && !state.pending.iter().any(|p| p.rows.contains(&r.id))
                    && !state
                        .accepted
                        .iter()
                        .any(|m| m.source.id == r.id || m.target.id == r.id)
            })
            .collect();
        let mut used_left: BTreeSet<i64> = BTreeSet::new();
        let clue_reason = "跨日转户线索仅有摘要提示、缺少可唯一核实的凭证对应（本账套无独立业务单号/记账顺序字段），须核实对应关系";
        for s in &leftovers {
            if used_left.contains(&s.id) {
                continue;
            }
            let mut matches: Vec<(&Posting, i64, i64)> = Vec::new();
            for side in [1i64, -1] {
                let s_room = detect_room(s, -side, &state.used);
                if s_room <= 0 {
                    continue;
                }
                let reduced = rf.roles.get(&(s.id, -side)).map(|x| x.0).unwrap_or(0);
                if reduced <= 0 {
                    continue;
                }
                for t in &leftovers {
                    if t.id == s.id || used_left.contains(&t.id) {
                        continue;
                    }
                    if t.key() == s.key() || t.day.as_str() < s.day.as_str() {
                        continue;
                    }
                    let t_room = detect_room(t, side, &state.used);
                    let added = rf.roles.get(&(t.id, side)).map(|x| x.1).unwrap_or(0);
                    if t_room > 0 && t_room == s_room && added > 0 {
                        matches.push((*t, side, s_room));
                    }
                }
            }
            matches.sort_by_key(|(t, _, _)| t.id);
            matches.dedup_by_key(|(t, _, _)| t.id);
            if matches.len() == 1 {
                let (t, _, amount) = matches[0];
                let mut keys = vec![s.key(), t.key()];
                keys.sort();
                keys.dedup();
                state.pending.push(Pending {
                    id: format!("跨日线索:{}:{}", s.day, s.id),
                    reason: clue_reason.to_owned(),
                    rows: vec![s.id, t.id],
                    keys,
                    amount,
                });
                used_left.insert(s.id);
                used_left.insert(t.id);
            } else {
                let amount = detect_room(s, 1, &state.used)
                    .max(detect_room(s, -1, &state.used))
                    .max(0);
                state.pending.push(Pending {
                    id: format!("跨日线索:{}:{}", s.day, s.id),
                    reason: clue_reason.to_owned(),
                    rows: vec![s.id],
                    keys: vec![s.key()],
                    amount,
                });
                used_left.insert(s.id);
            }
        }
    }
    // 冲回校验（原 Python 对全部 accepted 在自动识别后统一核对）：
    // 冲回事项须能找到原事项，方向一致、金额不超过原事项、双方分户互为反向、
    // 且原事项转入不晚于本次冲回转出。
    for link in &state.accepted {
        if link.reversal.is_empty() {
            continue;
        }
        let prior = state.accepted.iter().find(|m| m.id == link.reversal);
        let valid = match prior {
            None => false,
            Some(p) => {
                !std::ptr::eq(p, link)
                    && p.side == link.side
                    && link.amount <= p.amount
                    && p.target.key() == link.source.key()
                    && p.source.key() == link.target.key()
                    && (p.target.day.as_str(), p.target.position)
                        <= (link.source.day.as_str(), link.source.position)
            }
        };
        ensure!(
            valid,
            "{} 冲回分录须返还原事项对应的原款，且入账时间、分户、额度须一致",
            link.id
        );
    }
    Ok((state.accepted, state.pending, state.local))
}

/// 摘要清洗：去空格与句末句号。
fn clean_memo(memo: &str) -> String {
    memo.replace(' ', "").trim_end_matches('。').to_owned()
}

/// 具名路线解析（NAMED_ROUTE 全匹配）：返回 (源户名, 目标户名, 源科目名, 目标科目名)。
fn named_route_captures(memo: &str) -> Option<(String, String, Option<String>, Option<String>)> {
    let cap = NAMED_ROUTE.captures(memo)?;
    let src = cap.name("source")?.as_str().to_owned();
    let tgt = cap.name("target")?.as_str().to_owned();
    let old = cap.name("old_account").map(|x| x.as_str().to_owned());
    let new = cap.name("new_account").map(|x| x.as_str().to_owned());
    Some((src, tgt, old, new))
}

/// 简单证据（_simple_evidence 端口）：双方摘要均为明确转户表达且无不确定词；
/// 具名路线的源/目标户名与科目须与两行身份一致，不能靠金额相等或改写摘要冒充。
fn simple_evidence(s: &Posting, t: &Posting) -> Option<String> {
    let memos: Vec<String> = [s, t]
        .iter()
        .filter_map(|r| {
            let m = clean_memo(r.memo());
            if m.is_empty() {
                None
            } else {
                Some(m)
            }
        })
        .collect();
    if memos.is_empty() || memos.iter().any(|m| UNCERTAIN.is_match(m)) {
        return None;
    }
    let old_names: BTreeSet<&str> = [s.unit.as_str()].into_iter().collect();
    let new_names: BTreeSet<&str> = [t.unit.as_str()].into_iter().collect();
    let old_account = names(&s.code);
    let new_account = names(&t.code);
    let matches_route = |m: &str| -> bool {
        match named_route_captures(m) {
            Some((src, tgt, olda, newa)) => {
                old_names.contains(src.as_str())
                    && new_names.contains(tgt.as_str())
                    && olda.as_deref().is_none_or(|x| x == old_account)
                    && newa.as_deref().is_none_or(|x| x == new_account)
            }
            None => false,
        }
    };
    let mut same_unit: BTreeSet<String> = BTreeSet::new();
    if s.unit == t.unit {
        for prefix in ["", "将", "把"] {
            same_unit.insert(format!("{prefix}{}的{}转入{}", s.unit, old_account, new_account));
        }
    }
    if memos.iter().all(|m| {
        same_unit.contains(m) || TRANSFER_STATEMENT.is_match(m) || matches_route(m)
    }) {
        Some("原账摘要明确指出转出与转入，凭证两边唯一对应".into())
    } else {
        None
    }
}

struct DetectRefs<'a> {
    cutoff: &'a str,
    roles: &'a BTreeMap<(i64, i64), (i64, i64)>,
    hints: &'a BTreeSet<i64>,
    /// 已有有效人工决定的行（含“退回待核实”）：不再参与自动识别或重复建候选。
    decided: &'a BTreeSet<i64>,
}

struct DetectState {
    used: BTreeMap<(i64, i64), i64>,
    accepted: Vec<Move>,
    pending: Vec<Pending>,
    local: Vec<Record>,
    generated: BTreeMap<String, usize>,
}

fn detect_room(r: &Posting, side: i64, used: &BTreeMap<(i64, i64), i64>) -> i64 {
    room(r, side, used)
}

impl DetectState {
    fn reserve(&mut self, s: &Posting, t: &Posting, side: i64, amount: i64) {
        *self.used.entry((s.id, -side)).or_default() += amount;
        *self.used.entry((t.id, side)).or_default() += amount;
    }

    /// 自动承接登记（原 register）：事项编号 `往来:{s}:{t}:{side}`，同对重复依次加后缀。
    fn register_auto(&mut self, s: &Posting, t: &Posting, side: i64, amount: i64, basis: String) {
        self.reserve(s, t, side, amount);
        let kind = if s.unit != t.unit { CROSS_UNIT } else { CROSS_ACCOUNT };
        let base = format!("往来:{}:{}:{}", s.id, t.id, side);
        let n = self.generated.entry(base.clone()).or_default();
        *n += 1;
        let id = if *n == 1 { base } else { format!("{base}:{}", *n) };
        let mv = Move {
            source: s.clone(),
            target: t.clone(),
            side,
            amount,
            kind,
            basis: basis.clone(),
            id: id.clone(),
            reversal: String::new(),
            origin: String::new(),
            ordered: false,
        };
        self.accepted.push(mv.clone());
        self.local.push(Record {
            id,
            kind: kind.to_owned(),
            from_unit: s.unit.clone(),
            from_code: s.code.clone(),
            to_unit: t.unit.clone(),
            to_code: t.code.clone(),
            amount,
            origin_date: Some(s.day.clone()),
            basis,
            status: "已承接".into(),
            path: String::new(),
        });
    }
}

/// 单个凭证组/具名组/无号组候选识别（原 inspect 端口）：
/// 必须存在明确转移线索或引用；只有证据明确、两边唯一对应、额度精确相等且不超减旧份额时自动承接；
/// 否则按成对原账行登记待核实，避免再产生单行坏候选。
fn inspect_group(
    state: &mut DetectState,
    rf: &DetectRefs,
    group: &[&Posting],
    identifier: &str,
    same_voucher: bool,
    linked: bool,
    referenced: bool,
) -> Option<Vec<i64>> {
    let relevant: Vec<&Posting> = group
        .iter()
        .copied()
        .filter(|r| {
            !rf.decided.contains(&r.id)
                && (r.day.as_str() <= rf.cutoff || !same_voucher)
                && detect_room(r, 1, &state.used).max(detect_room(r, -1, &state.used)) > 0
        })
        .collect();
    if relevant.len() < 2 {
        return None;
    }
    if !(relevant.iter().any(|r| rf.hints.contains(&r.id)) || referenced) {
        return None;
    }
    // candidates[side] = (sources, targets)；side 为承接方向（目标增加侧/源余额侧）。
    let mut candidates: BTreeMap<i64, (Vec<&Posting>, Vec<&Posting>)> = BTreeMap::new();
    for row in &relevant {
        let claimed = rf.hints.contains(&row.id) || referenced;
        for sdir in [1i64, -1] {
            if detect_room(row, sdir, &state.used) <= 0 {
                continue;
            }
            let (reduced, added) = rf.roles.get(&(row.id, sdir)).copied().unwrap_or((0, 0));
            if row.day.as_str() <= rf.cutoff && (reduced > 0 || sdir == -normal(&row.code)) {
                candidates.entry(-sdir).or_default().0.push(row);
            }
            if added > 0 || claimed {
                candidates.entry(sdir).or_default().1.push(row);
            }
        }
    }
    let mut pairs: Vec<(i64, Vec<&Posting>, Vec<&Posting>)> = Vec::new();
    for side in [1i64, -1] {
        let Some((sources, targets)) = candidates.get(&side) else { continue };
        if sources.is_empty() || targets.is_empty() {
            continue;
        }
        let first_source = sources.iter().map(|r| r.day.as_str()).min().unwrap().to_owned();
        let targets: Vec<&Posting> = targets
            .iter()
            .copied()
            .filter(|r| r.day.as_str() >= first_source.as_str())
            .collect();
        if targets.is_empty() {
            continue;
        }
        let target_keys: BTreeSet<(String, String)> = targets.iter().map(|r| r.key()).collect();
        if target_keys.len() == 1 && sources.iter().all(|r| target_keys.contains(&r.key())) {
            continue;
        }
        pairs.push((side, sources.clone(), targets));
    }
    if pairs.is_empty() {
        return None;
    }
    let remaining: Vec<(i64, Vec<&Posting>, Vec<&Posting>)> = pairs
        .into_iter()
        .filter(|(_, sources, targets)| {
            let keys: BTreeSet<(String, String)> =
                sources.iter().chain(targets.iter()).map(|r| r.key()).collect();
            keys.len() > 1
        })
        .collect();
    if remaining.is_empty() {
        return None;
    }
    let mut touch_ids: Vec<i64> = Vec::new();
    for (_, sources, targets) in &remaining {
        for r in sources.iter().chain(targets.iter()) {
            if !touch_ids.contains(&r.id) {
                touch_ids.push(r.id);
            }
        }
    }
    let narrative = touch_ids.iter().any(|id| rf.hints.contains(id));
    if !(narrative || referenced) {
        return None;
    }
    if (same_voucher || linked) && remaining.len() == 1 {
        let (side, sources, targets) = &remaining[0];
        if sources.len() == 1 && targets.len() == 1 {
            let s = sources[0];
            let t = targets[0];
            let side = *side;
            let s_room = detect_room(s, -side, &state.used);
            let t_room = detect_room(t, side, &state.used);
            let reduced = rf.roles.get(&(s.id, -side)).map(|x| x.0).unwrap_or(0);
            if s.key() != t.key()
                && s.code != "1121"
                && t.code != "1121"
                && is_settlement_party(&s.unit)
                && is_settlement_party(&t.unit)
                && s.day <= t.day
                && s_room > 0
                && s_room == t_room
                && s_room <= reduced
            {
                if let Some(basis) = simple_evidence(s, t) {
                    state.register_auto(s, t, side, s_room, basis);
                    return Some(touch_ids);
                }
            }
        }
    }
    // 不能自动确认：把相关原账行成对（单一来源/目标时按 转出→转入 排列）列为待核实。
    let single_pair = remaining.len() == 1
        && remaining[0].1.len() == 1
        && remaining[0].2.len() == 1;
    let (rows_order, amount): (Vec<i64>, i64) = if single_pair {
        let (side, sources, targets) = &remaining[0];
        let (side, s, t) = (*side, sources[0], targets[0]);
        let amt = detect_room(s, -side, &state.used)
            .min(detect_room(t, side, &state.used))
            .max(0);
        let mut v = vec![s.id];
        if t.id != s.id {
            v.push(t.id);
        }
        (v, amt)
    } else {
        let mut rows: Vec<&Posting> = Vec::new();
        for (_, sources, targets) in &remaining {
            for r in sources.iter().chain(targets.iter()) {
                if !rows.iter().any(|x| x.id == r.id) {
                    rows.push(r);
                }
            }
        }
        rows.sort_by(|a, b| {
            a.day
                .cmp(&b.day)
                .then(a.position.cmp(&b.position))
                .then(a.id.cmp(&b.id))
        });
        let amt = rows
            .iter()
            .map(|r| detect_room(r, -1, &state.used).max(detect_room(r, 1, &state.used)))
            .max()
            .unwrap_or(0);
        (rows.iter().map(|r| r.id).collect(), amt)
    };
    let mut keys: Vec<(String, String)> = touch_ids
        .iter()
        .filter_map(|id| {
            relevant
                .iter()
                .find(|r| r.id == *id)
                .map(|r| r.key())
        })
        .collect();
    keys.sort();
    keys.dedup();
    let last_day = rows_order
        .iter()
        .filter_map(|id| relevant.iter().find(|r| r.id == *id).map(|r| r.day.as_str()))
        .max()
        .unwrap_or(rf.cutoff);
    let mut reason = if narrative {
        "摘要、附件或凭证引用提示款项可能转移，须核实对应关系".to_owned()
    } else {
        "对方科目指向往来分户，需核实是否为同一笔款".to_owned()
    };
    if last_day > rf.cutoff {
        reason.push_str("，关联转入记账日未到");
    }
    state.pending.push(Pending {
        id: identifier.to_owned(),
        reason,
        rows: rows_order,
        keys,
        amount,
    });
    Some(touch_ids)
}

/// 期初层构建入口（供 Ledger 使用的简化视图）：指定档按截止日顺延取较老相交档。
pub struct OpeningLayer {
    pub source: String,
    pub source_date: Option<String>,
    pub amount: i64,
    pub days: i64,
    pub bucket: i32,
}

impl Engine {
    pub fn day_of(s: &str) -> Result<chrono::NaiveDate> {
        chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .map_err(|e| anyhow::anyhow!("内部日期 {s} 格式错误: {e}"))
    }
    /// 构建期初正余额层（含指定档）。buckets 列数须与分档数一致，由调用方校验。
    pub fn opening_layers(
        &self,
        opening_abs: i64,
        buckets: Option<&[i64]>,
        ranges: &[(i64, i64)],
        opening_date: Option<&str>,
    ) -> Result<Vec<OpeningLayer>> {
        let mut out = Vec::new();
        if opening_abs <= 0 {
            return Ok(out);
        }
        let shift = match opening_date {
            Some(d) => (Self::day_of(&self.cutoff)? - Self::day_of(d)?).num_days(),
            None => 0,
        };
        if let (Some(buckets), Some(date)) = (buckets, opening_date) {
            ensure!(
                buckets.len() == ranges.len(),
                "期初指定档列数({})与分档数({})不一致",
                buckets.len(),
                ranges.len()
            );
            let mut paired: Vec<((i64, i64), i64)> =
                ranges[..buckets.len().min(ranges.len())]
                    .iter()
                    .copied()
                    .zip(buckets.iter().copied())
                    .collect();
            paired.sort_by_key(|((_, hi), _)| -*hi);
            for ((lo, hi), amount) in paired {
                if amount <= 0 {
                    continue;
                }
                let open_ended = hi == i64::MAX;
                let slo = lo.saturating_add(shift);
                let shi = if open_ended { i64::MAX } else { hi.saturating_add(shift) };
                out.push(OpeningLayer {
                    // 末档开口不写哨兵值，按“X天以上”表示；days 记顺延后的区间下限。
                    source: if open_ended {
                        format!("期初余额({lo}天以上)")
                    } else {
                        format!("期初余额({lo}-{hi}天)")
                    },
                    source_date: Some(date.to_owned()),
                    amount,
                    days: if open_ended { slo } else { shi },
                    bucket: self.buckets.find_oldest_overlap(slo, shi) as i32,
                });
            }
            return Ok(out);
        }
        out.push(OpeningLayer {
            source: "期初余额".into(),
            source_date: opening_date.map(str::to_owned),
            amount: opening_abs,
            days: if opening_date.is_some() { shift } else { 0 },
            bucket: self.buckets.find(if opening_date.is_some() { shift } else { 0 }) as i32,
        });
        Ok(out)
    }
}

/// 金额格式化（供记录输出）。
#[cfg(test)]
pub fn fmt_amount(v: i64) -> String {
    money::fmt(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::classify::JournalRow;

    fn row(id: i64, day: &str, code: &str, unit: &str, debit: i64, credit: i64, memo: &str) -> JournalRow {
        JournalRow {
            original_code: code.into(),
            original_name: String::new(),
            bill_type: String::new(),
            code: code.into(),
            category: String::new(),
            unit: unit.into(),
            date: day.into(),
            debit,
            credit,
            memo: memo.into(),
            voucher: format!("v[{day}:{id}]"),
            word: "记".into(),
            no: String::new(),
            src: 1,
            line: id,
            id,
            temporary: false,
            bill: String::new(),
            year: 2025,
        }
    }

    fn opening(code: &str, unit: &str, debit: i64, credit: i64) -> OpeningRow {
        OpeningRow {
            original_name: String::new(),
            original_code: code.into(),
            code: code.into(),
            category: String::new(),
            unit: unit.into(),
            debit,
            credit,
            buckets: vec![],
            temporary: false,
            bill: String::new(),
            year: 2025,
        }
    }

    #[test]
    fn 应付期初与付款按正常方向核销() {
        // 应付 2202 贷余 100：期初层进贷向队列；付款 30 按最老批次核销，剩 70 保留原层。
        let rows = vec![Posting {
            row: row(10, "2026-02-01", "2202", "乙", 30_0000, 0, "付款"),
            id: 10,
            position: 0,
            day: "2026-02-01".into(),
            code: "2202".into(),
            unit: "乙".into(),
            debit: 30_0000,
            credit: 0,
            transfer_dr: 0,
            transfer_cr: 0,
            temporary: false,
            bill: String::new(),
            order_reliable: false,
            ref_temporary_origin: String::new(),
        }];
        let open = vec![opening("2202", "乙", 100_0000, 0)];
        let mut led = Ledger::new("2026-12-31", super::super::buckets::Buckets::default_six(), Some("2026-01-01"));
        let out = led.run(&open, &rows, vec![]).unwrap();
        assert_eq!(out.len(), 1);
        let r = &out[0];
        assert_eq!(r.closing, 70_0000);
        assert_eq!(r.opening, 100_0000);
        assert_eq!(r.entries.len(), 1);
        assert_eq!(r.entries[0].amount, 70_0000);
        // 期初层被付款消耗 30：批次合计 70，且层的天数来自期初日。
        assert_eq!(r.entries[0].days, 364);
        assert_eq!(r.entries[0].batch, "期初:0:0");
    }

    #[test]
    fn 同日跨凭证反序由拓扑调序承接() {
        // 同日两凭证、转入行在转出行之前：回放前对该日拓扑调序（转出先行），
        // 有效承接保留原批次日期；环状冲突才会列待核实。
        let open = vec![opening("1122", "甲", 100_0000, 0)];
        let rows = vec![
            Posting {
                row: row(5, "2026-03-01", "1221", "乙", 60_0000, 0, "变更结算主体"),
                id: 5, position: 0, day: "2026-03-01".into(), code: "1221".into(), unit: "乙".into(),
                debit: 60_0000, credit: 0, transfer_dr: 0, transfer_cr: 0, temporary: false,
                bill: String::new(), order_reliable: false, ref_temporary_origin: String::new(),
            },
            Posting {
                row: row(6, "2026-03-01", "1122", "甲", 0, 60_0000, "变更结算主体"),
                id: 6, position: 1, day: "2026-03-01".into(), code: "1122".into(), unit: "甲".into(),
                debit: 0, credit: 60_0000, transfer_dr: 0, transfer_cr: 0, temporary: false,
                bill: String::new(), order_reliable: false, ref_temporary_origin: String::new(),
            },
        ];
        let mv = Move {
            source: rows[1].clone(),
            target: rows[0].clone(),
            side: 1,
            amount: 60_0000,
            kind: CROSS_UNIT,
            basis: "测试".into(),
            id: "往来:6:5:1".into(),
            reversal: String::new(),
            origin: String::new(),
            ordered: false,
        };
        let mut led = Ledger::new("2026-12-31", super::super::buckets::Buckets::default_six(), Some("2026-01-01"));
        let out = led.run(&open, &rows, vec![mv]).unwrap();
        // 调序后转出（甲 60 贷）先行：甲剩 40；乙承接的层沿用期初原日期与批次。
        let jia = out.iter().find(|r| r.unit == "甲").unwrap();
        assert_eq!(jia.closing, 40_0000);
        let yi = out.iter().find(|r| r.unit == "乙").unwrap();
        assert_eq!(yi.closing, 60_0000);
        let ye = &yi.entries[0];
        assert_eq!(ye.days, 364, "承接层保留原日期 2026-01-01 起算");
        assert_eq!(ye.continuity_origin, "期初:0:0");
        assert_eq!(ye.continuity_parts, vec![(60_0000, vec!["往来:6:5:1".to_owned()])]);
        assert!(led.pending.is_empty(), "调序修复后不再列待核实");
        assert!(led.records.iter().any(|r| r.id == "往来:6:5:1" && r.status == "已承接"));
    }

    #[test]
    fn 红字发生先转向再占用() {
        // 贷方 -50 归一化为借方 50：期初借余 30 被冲销后形成反向层。
        let rows = vec![Posting {
            row: row(8, "2026-04-01", "1122", "丙", -50_0000, 0, "红字冲销"),
            id: 8, position: 0, day: "2026-04-01".into(), code: "1122".into(), unit: "丙".into(),
            debit: 0, credit: 50_0000, transfer_dr: 0, transfer_cr: 0, temporary: false,
            bill: String::new(), order_reliable: false, ref_temporary_origin: String::new(),
        }];
        let open = vec![opening("1122", "丙", 30_0000, 0)];
        let mut led = Ledger::new("2026-12-31", super::super::buckets::Buckets::default_six(), Some("2026-01-01"));
        let out = led.run(&open, &rows, vec![]).unwrap();
        let r = &out[0];
        assert_eq!(r.closing, -20_0000);
        assert_eq!(r.negative, -20_0000);
    }

    #[test]
    fn 暂估先正式后冲估保留原日期层() {
        // 原测试“同月先正式入账后冲暂估保持FIFO日期”：暂估余层 + 承接层合并列示，账龄保持原日期。
        // 期初暂估 100（2023-03-01 摘要业务）；2025-08-01 正式入账 100；2025-08-31 冲暂估 100。
        let mk = |id: i64, day: &str, debit: i64, credit: i64, memo: &str, temp: bool| Posting {
            row: row(id, day, "2202", "甲", debit, credit, memo),
            id,
            position: id as usize,
            day: day.into(),
            code: "2202".into(),
            unit: "甲".into(),
            debit,
            credit,
            transfer_dr: 0,
            transfer_cr: 0,
            temporary: temp,
            bill: String::new(),
            order_reliable: false,
            ref_temporary_origin: String::new(),
        };
        let mut ps = vec![
            mk(2, "2023-03-01", 0, 200_0000, "业务", true),
            mk(3, "2025-08-01", 0, 100_0000, "正式入账", false),
            mk(4, "2025-08-31", 100_0000, 0, "冲暂估", true),
        ];
        // mark_transfers 产出暂估承接：冲减暂估 100 ↔ 正式增加 100（先正式后冲估可承接）。
        let mut moves = mark_transfers(&mut ps, "2025-12-31");
        assert_eq!(moves.len(), 1, "应识别一次暂估转正式");
        identify_temporary(&mut ps, "2025-12-31");
        let open = vec![];
        let limits = super::super::buckets::Buckets::from_limits(&[365, 9999]).unwrap();
        let mut led = Ledger::new("2025-12-31", limits, Some("2023-01-01"));
        let out = led.run(&open, &ps, moves.drain(..).collect()).unwrap();
        let r = &out[0];
        assert_eq!(r.closing, 200_0000);
        // 同源层合并：暂估剩层 100 + 承接层 100，账龄保持原日期 2023-03-01。
        assert_eq!(r.entries.len(), 1, "同源层合并");
        assert_eq!(r.entries[0].amount, 200_0000);
        assert_eq!(r.entries[0].days, 1036); // 2023-03-01 → 2025-12-31
    }

    fn jrow(id: i64, day: &str, code: &str, unit: &str, debit: i64, credit: i64, memo: &str, no: &str) -> JournalRow {
        JournalRow {
            original_code: code.into(),
            original_name: String::new(),
            bill_type: String::new(),
            code: code.into(),
            category: names(code).to_owned(),
            unit: unit.into(),
            date: day.into(),
            debit,
            credit,
            memo: memo.into(),
            voucher: format!("v[{day}:{word}:{no}]", word = if no.is_empty() { id.to_string() } else { no.to_owned() }),
            word: "记".into(),
            no: no.into(),
            src: 1,
            line: id,
            id,
            temporary: false,
            bill: String::new(),
            year: 2025,
        }
    }

    fn review_confirm(id: &str, s: i64, t: i64, amount: i64, decision: &str, basis: &str) -> super::super::input::Review {
        super::super::input::Review {
            id: id.into(),
            kind: "转户确认".into(),
            source_row: s,
            target_row: t,
            amount,
            basis: basis.into(),
            decision: decision.into(),
            batch: String::new(),
            reversal: String::new(),
            order_basis: String::new(),
            origin_direction: String::new(),
            time: String::new(),
            prior: String::new(),
            pending_rows: Vec::new(),
        }
    }

    #[test]
    fn 跨日具名转户自动承接保留原日期() {
        // 复核报告2：2025-05-31 甲 1122 贷100、2025-06-01 乙 1221 借100，摘要“将甲户余额转至乙户”。
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销", "1"),
            jrow(3, "2025-05-31", "1122", "甲", 0, 100_0000, "将甲户余额转至乙户", "2"),
            jrow(4, "2025-06-01", "1221", "乙", 100_0000, 0, "将甲户余额转至乙户", "3"),
        ];
        let ps = postings(&rows);
        let (moves, pending, records) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[], &BTreeMap::new()).unwrap();
        assert_eq!(moves.len(), 1, "跨日明确转户应自动承接");
        assert_eq!(moves[0].kind, CROSS_UNIT);
        assert_eq!(moves[0].id, "往来:3:4:1");
        assert_eq!(moves[0].amount, 100_0000);
        assert!(pending.is_empty(), "自动承接后不再列待核实");
        assert!(records.iter().any(|r| r.id == "往来:3:4:1" && r.status == "已承接"));
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        let yi = out.iter().find(|r| r.unit == "乙").unwrap();
        assert_eq!(yi.closing, 100_0000);
        assert_eq!(yi.entries.len(), 1);
        assert_eq!(yi.entries[0].source_date.as_deref(), Some("2022-01-01"));
        assert_eq!(yi.entries[0].days, 1460);
        assert_eq!(yi.entries[0].bucket, 3);
    }

    #[test]
    fn 单边不自动当双边且成对列候选不翻倍() {
        // 复核报告2：原账没有甲的老余额时，不能凭金额相等自动承接；只出一条成对候选。
        let rows = vec![
            jrow(3, "2025-05-31", "1122", "甲", 0, 100_0000, "将甲户余额转至乙户", "2"),
            jrow(4, "2025-06-01", "1221", "乙", 100_0000, 0, "将甲户余额转至乙户", "3"),
        ];
        let ps = postings(&rows);
        let (moves, pending, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[], &BTreeMap::new()).unwrap();
        assert!(moves.is_empty(), "无旧余额可转移，不得自动承接");
        assert_eq!(pending.len(), 1, "应只出一条成对候选");
        assert_eq!(pending[0].rows, vec![3, 4], "候选须按 转出→转入 成对");
        assert_eq!(pending[0].amount, 100_0000, "候选金额不得按单行翻倍");
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2025-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        let jia = out.iter().find(|r| r.unit == "甲").unwrap();
        let yi = out.iter().find(|r| r.unit == "乙").unwrap();
        assert_eq!(jia.closing, -100_0000);
        assert_eq!(yi.closing, 100_0000);
        assert_eq!(yi.entries[0].days, 213);
    }

    #[test]
    fn 例一甲转乙不按改写摘要自动承接_人工确认后可承接() {
        // 例一：摘要“甲公司应收账款转给乙公司”与单位“甲/乙”不构成原算法认可的具名路线，
        // 不允许靠金额相等或改写摘要判同意；先生成成对候选，人工确认“承接原款”后按原日期计龄。
        let rows = vec![
            jrow(2, "2023-06-01", "1122", "甲", 100_0000, 0, "赊销", "1"),
            jrow(3, "2025-06-01", "1122", "甲", 0, 60_0000, "甲公司应收账款转给乙公司", "2"),
            jrow(4, "2025-06-01", "1221", "乙", 60_0000, 0, "甲公司应收账款转给乙公司", "2"),
            jrow(5, "2025-09-01", "1221", "乙", 0, 20_0000, "还款", "3"),
        ];
        let ps = postings(&rows);
        let (moves, pending, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[], &BTreeMap::new()).unwrap();
        assert!(moves.is_empty(), "不允许自动承接");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].rows, vec![3, 4]);
        assert_eq!(pending[0].amount, 60_0000);
        let d = review_confirm(&pending[0].id, 3, 4, 60_0000, "承接原款", "已核实原凭证及对应转移附件为同一笔款");
        let (moves, pending2, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d], &BTreeMap::new()).unwrap();
        assert!(pending2.is_empty());
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].amount, 60_0000);
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2023-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        let jia = out.iter().find(|r| r.code == "1122").unwrap();
        let yi = out.iter().find(|r| r.code == "1221").unwrap();
        assert_eq!(jia.closing, 40_0000);
        assert_eq!(yi.closing, 40_0000);
        assert_eq!(yi.entries.len(), 1);
        assert_eq!(yi.entries[0].days, 944);
        assert_eq!(yi.entries[0].bucket, 2);
        assert!(led.pending.is_empty());
    }

    #[test]
    fn 同日多凭证人工确认顺序依据才放行() {
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销", "1"),
            jrow(3, "2025-06-01", "1122", "乙", 100_0000, 0, "收到转移款", "转入"),
            jrow(4, "2025-06-01", "1122", "甲", 0, 100_0000, "银行收款", "收款"),
            jrow(5, "2025-06-01", "1122", "甲", 100_0000, 0, "销售", "新销"),
            jrow(6, "2025-06-01", "1122", "甲", 0, 100_0000, "转给乙", "转出"),
        ];
        let ps = postings(&rows);
        // 无顺序依据：同日甲三张凭证先后无从证明，承接不执行并列待核实。
        let d_plain = review_confirm("d1", 6, 3, 100_0000, "承接原款", "已核实原凭证及对应转移附件为同一笔款");
        let (moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d_plain], &BTreeMap::new()).unwrap();
        assert_eq!(moves.len(), 1);
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        led.run(&[], &ps, moves).unwrap();
        assert!(led.pending.iter().any(|p| p.reason.contains("顺序")), "无顺序依据须列待核实");
        // 带顺序依据：按“先收旧款，后转新销售款”执行，乙拿到的是新销售层而非 2022 老层。
        let mut d_ordered = review_confirm("d2", 6, 3, 100_0000, "承接原款", "先收旧款，后将新销售款转给乙");
        // 原 Python 只认人工显式填写的“顺序依据”字段，不从依据文本推断。
        d_ordered.order_basis = "先收旧款，后转新销售款".into();
        let (moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d_ordered], &BTreeMap::new()).unwrap();
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        assert!(led.pending.is_empty(), "顺序依据已确认，不再列待核实");
        let yi = out.iter().find(|r| r.unit == "乙").unwrap();
        assert_eq!(yi.closing, 100_0000);
        assert_eq!(yi.entries[0].source_date.as_deref(), Some("2025-06-01"));
        assert_eq!(yi.entries[0].days, 213);
        assert_eq!(yi.entries[0].bucket, 0);
    }

    #[test]
    fn 依据文本含先后字样但字段为空仍按未确认顺序处理() {
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销", "1"),
            jrow(3, "2025-06-01", "1122", "乙", 100_0000, 0, "收到转移款", "转入"),
            jrow(4, "2025-06-01", "1122", "甲", 0, 100_0000, "银行收款", "收款"),
            jrow(5, "2025-06-01", "1122", "甲", 100_0000, 0, "销售", "新销"),
            jrow(6, "2025-06-01", "1122", "甲", 0, 100_0000, "转给乙", "转出"),
        ];
        let ps = postings(&rows);
        // 依据文本故意写“先收旧款、后转出、顺序依据”等字样，但未填顺序依据字段：
        // 不得按先后字词硬认，同日多凭证仍列待核实。
        let d = review_confirm(
            "d3",
            6,
            3,
            100_0000,
            "承接原款",
            "顺序依据：先收旧款，后转出；已核实原凭证及对应转移附件为同一笔款",
        );
        let (moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d], &BTreeMap::new()).unwrap();
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        led.run(&[], &ps, moves).unwrap();
        assert!(
            led.pending.iter().any(|p| p.reason.contains("顺序")),
            "依据文本含先后字样不代表人工确认顺序"
        );
    }

    #[test]
    fn 冲回只撤回原事项且可冲回自动确认事项() {
        // 甲 2022 老款 100 转给乙（自动承接），2025-06-10 乙原额转回甲；
        // 冲回决定必须返还原事项对应的原款（原事项 target=乙 → 冲回 source=乙，
        // 原事项 source=甲 → 冲回 target=甲），只撤回原转移链。
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销", "1"),
            jrow(3, "2025-05-31", "1122", "甲", 0, 100_0000, "将甲户余额转至乙户", "2"),
            jrow(4, "2025-06-01", "1221", "乙", 100_0000, 0, "将甲户余额转至乙户", "3"),
            jrow(5, "2025-06-01", "1221", "乙", 0, 100_0000, "将乙户余额转回甲户", "4"),
            jrow(6, "2025-06-01", "1122", "甲", 100_0000, 0, "将乙户余额转回甲户", "5"),
        ];
        let ps = postings(&rows);
        // 先读自动承接事项编号，再以人工承接+冲回原事项编号撤回。
        let (auto_moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[], &BTreeMap::new()).unwrap();
        assert!(auto_moves.iter().any(|m| m.id == "往来:3:4:1"));
        let mut d = review_confirm("冲01", 5, 6, 100_0000, "承接原款", "由乙户原额转回甲户");
        d.reversal = "往来:3:4:1".into();
        let (moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d], &BTreeMap::new()).unwrap();
        let back = moves.iter().find(|m| m.id == "冲01").expect("冲回应建立");
        assert_eq!(back.reversal, "往来:3:4:1");
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        let jia = out.iter().find(|r| r.unit == "甲" && r.code == "1122").unwrap();
        assert_eq!(jia.closing, 100_0000);
        let yi = out.iter().find(|r| r.unit == "乙" && r.code == "1221").unwrap();
        assert_eq!(yi.closing, 0);
        // 冲回错误：改挂第三方不成立。
        let mut bad = review_confirm("冲02", 5, 6, 100_0000, "承接原款", "由乙户原额转回甲户");
        bad.reversal = "往来:99:88:1".into();
        let err = review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[bad], &BTreeMap::new()).unwrap_err();
        assert!(err.to_string().contains("冲回分录须返还原事项对应的原款"), "{err}");
    }

    #[test]
    fn 冲回不得改挂第三方且不动目标自有旧款() {
        // 三户：甲→乙原转 60；丙→丁另有转移。甲→乙的冲回不能挂到丙→丁事项。
        // 同时验证冲回只撤回原事项对应批次，不动乙自身原有旧款。
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销甲", "1"),
            jrow(3, "2022-01-02", "1122", "乙", 40_0000, 0, "赊销乙", "2"),
            jrow(4, "2025-05-31", "1122", "甲", 0, 60_0000, "将甲户余额转至乙户", "3"),
            jrow(5, "2025-06-01", "1221", "乙", 60_0000, 0, "将甲户余额转至乙户", "4"),
            jrow(6, "2025-06-01", "1221", "乙", 0, 60_0000, "将乙户余额转回甲户", "5"),
            jrow(7, "2025-06-01", "1122", "甲", 60_0000, 0, "将乙户余额转回甲户", "6"),
        ];
        let ps = postings(&rows);
        // 自动承接原事项为 甲1122→乙1221；冲回方向须为 乙1221→甲1122。
        let mut d = review_confirm("冲01", 6, 7, 60_0000, "承接原款", "由乙户原额转回甲户");
        d.reversal = "往来:4:5:1".into();
        let (moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d], &BTreeMap::new()).unwrap();
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        let yi = out.iter().find(|r| r.unit == "乙" && r.code == "1122").unwrap();
        assert_eq!(yi.closing, 40_0000, "冲回不得动乙自有旧款 40");
        let yi22 = out.iter().find(|r| r.unit == "乙" && r.code == "1221").unwrap();
        assert_eq!(yi22.closing, 0);
        let jia = out.iter().find(|r| r.unit == "甲" && r.code == "1122").unwrap();
        assert_eq!(jia.closing, 100_0000);
        // 方向反了（甲→乙去冲回乙→甲事项）必须拒绝。
        let mut wrong = review_confirm("冲02", 4, 5, 60_0000, "承接原款", "方向错误");
        wrong.reversal = "往来:4:5:1".into();
        let err = review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[wrong], &BTreeMap::new()).unwrap_err();
        assert!(err.to_string().contains("冲回分录须返还原事项对应的原款"), "{err}");
    }

    #[test]
    fn 人工可指定原款方向解决双方均有额度() {
        // 转出、转入两行同时有借贷额度，方向不唯一必须报错；人工指定原款方向后放行。
        let rows = vec![
            jrow(6, "2025-06-01", "1122", "甲", 100_0000, 100_0000, "将甲户余额转至乙户", "5"),
            jrow(7, "2025-06-01", "1122", "乙", 100_0000, 100_0000, "将甲户余额转至乙户", "6"),
        ];
        let ps = postings(&rows);
        let d = review_confirm("方向1", 6, 7, 100_0000, "承接原款", "核实为跨单位转移");
        let err = review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d], &BTreeMap::new()).unwrap_err();
        assert!(err.to_string().contains("借贷方向不明确"), "{err}");
        let mut d2 = review_confirm("方向2", 6, 7, 100_0000, "承接原款", "核实为跨单位转移");
        d2.origin_direction = "借方".into();
        let (moves, _, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d2], &BTreeMap::new()).unwrap();
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].side, 1);
        // 指定方向额度不足须报错（单边分录上指定反向）。
        let rows2 = vec![
            jrow(6, "2025-06-01", "1122", "甲", 0, 100_0000, "将甲户余额转至乙户", "5"),
            jrow(7, "2025-06-01", "1122", "乙", 100_0000, 0, "将甲户余额转至乙户", "6"),
        ];
        let ps2 = postings(&rows2);
        let mut d3 = review_confirm("方向3", 6, 7, 100_0000, "按新款计龄", "核实为跨单位转移");
        d3.origin_direction = "贷方".into();
        let err = review_transfers(&ps2, &BTreeMap::new(), "2025-12-31", &[d3], &BTreeMap::new()).unwrap_err();
        assert!(err.to_string().contains("使用额度不足"), "{err}");
    }

    #[test]
    fn 暂估付款不当作暂估转正式承接() {
        // 复核报告6：2202 甲期初暂估贷余100，2025-06-01 借100“付暂估货款”，2025-06-05 贷100“正式发票入账”。
        let rows = vec![
            jrow(2, "2025-06-01", "2202", "甲", 100_0000, 0, "付暂估货款", "1"),
            jrow(3, "2025-06-05", "2202", "甲", 0, 100_0000, "正式发票入账", "2"),
        ];
        let mut ps = postings(&rows);
        identify_temporary(&mut ps, "2025-12-31");
        let moves = mark_transfers(&mut ps, "2025-12-31");
        assert!(moves.is_empty(), "付暂估货款属真实付款，不生成暂估转正式承接");
        let open = vec![OpeningRow {
            original_name: String::new(),
            original_code: "2202".into(),
            code: "2202".into(),
            category: "应付账款".into(),
            unit: "甲".into(),
            debit: 100_0000,
            credit: 0,
            buckets: vec![],
            temporary: true,
            bill: String::new(),
            year: 2024,
        }];
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2024-01-01"));
        let out = led.run(&open, &ps, moves).unwrap();
        let r = out.iter().find(|r| r.unit == "甲").unwrap();
        assert_eq!(r.closing, 100_0000);
        assert_eq!(r.entries.len(), 1);
        assert_eq!(r.entries[0].source_date.as_deref(), Some("2025-06-05"));
        assert_eq!(r.entries[0].days, 209);
        assert_eq!(r.entries[0].bucket, 0);
    }

    #[test]
    fn 指定老批次先预留不受决定顺序影响() {
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销一", "1"),
            jrow(3, "2025-01-01", "1122", "甲", 100_0000, 0, "赊销二", "2"),
            jrow(4, "2025-06-01", "1122", "甲", 0, 200_0000, "转", "转"),
            jrow(5, "2025-06-01", "1122", "乙", 100_0000, 0, "转", "转"),
            jrow(6, "2025-06-01", "1122", "丙", 100_0000, 0, "转", "转"),
        ];
        let ps = postings(&rows);
        let d1 = review_confirm("d1", 4, 5, 100_0000, "承接原款", "已核实原凭证及对应转移附件为同一笔款");
        let mut d2 = review_confirm("d2", 4, 6, 100_0000, "承接原款", "已核实原凭证及对应转移附件为同一笔款");
        d2.batch = "2022-01-01".into();
        let (moves, pending, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d1, d2], &BTreeMap::new()).unwrap();
        assert!(pending.is_empty());
        let mut led = Ledger::new("2025-12-31", super::super::buckets::Buckets::default_six(), Some("2022-01-01"));
        let out = led.run(&[], &ps, moves).unwrap();
        let yi = out.iter().find(|r| r.unit == "乙").unwrap();
        let bing = out.iter().find(|r| r.unit == "丙").unwrap();
        assert_eq!(yi.entries[0].source_date.as_deref(), Some("2025-01-01"));
        assert_eq!(yi.entries[0].days, 364);
        assert_eq!(yi.entries[0].bucket, 0);
        assert_eq!(bing.entries[0].source_date.as_deref(), Some("2022-01-01"));
        assert_eq!(bing.entries[0].days, 1460);
        assert_eq!(bing.entries[0].bucket, 3);
    }

    #[test]
    fn 改判只取最新决定且退回待核实仍列候选() {
        let rows = vec![
            jrow(2, "2022-01-01", "1122", "甲", 100_0000, 0, "赊销", "1"),
            jrow(3, "2025-05-31", "1122", "甲", 0, 100_0000, "将甲户余额转至乙户", "2"),
            jrow(4, "2025-06-01", "1221", "乙", 100_0000, 0, "将甲户余额转至乙户", "3"),
        ];
        let ps = postings(&rows);
        let old = review_confirm("往来:3:4:1", 3, 4, 100_0000, "承接原款", "已核实");
        let back = review_confirm("往来:3:4:1", 3, 4, 100_0000, "退回待核实", "依据不足");
        let (moves, pending, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[old, back], &BTreeMap::new()).unwrap();
        assert!(moves.is_empty(), "改判退回待核实后旧承接不得继续执行");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, "往来:3:4:1");
        assert_eq!(pending[0].rows, vec![3, 4]);
        let new = review_confirm("往来:3:4:1", 3, 4, 100_0000, "按新款计龄", "终止确认附件");
        let old2 = review_confirm("往来:3:4:1", 3, 4, 100_0000, "承接原款", "已核实");
        let (moves, pending2, _) =
            review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[old2, new], &BTreeMap::new()).unwrap();
        assert!(moves.is_empty(), "改判按新款计龄不得生成承接 Move");
        assert!(pending2.is_empty(), "已按下新款计龄留存证据，不再重复列候选");
    }

    #[test]
    fn 跨日分笔部分转户和部分退回按原事项承接() {
        let rows = postings(&[
            jrow(1,"2023-06-01","1122","甲",100_0000,0,"挂账","1"),
            jrow(2,"2025-06-01","1122","甲",0,60_0000,"调户","2"),
            jrow(3,"2025-06-02","1221","乙",40_0000,0,"转入","3"),
            jrow(4,"2025-06-03","1221","乙",20_0000,0,"转入","4"),
            jrow(5,"2025-09-01","1221","乙",0,10_0000,"退回","5"),
            jrow(6,"2025-09-02","1122","甲",10_0000,0,"退回","6"),
        ]);
        let mut back = review_confirm("退",5,6,10_0000,"承接原款","原转入部分退回");
        back.reversal = "首笔".into();
        let decisions = [
            review_confirm("首笔",2,3,40_0000,"承接原款","对方分笔收款"),
            review_confirm("余款",2,4,20_0000,"承接原款","对方分笔收款"), back,
        ];
        let (moves, pending, _) = review_transfers(&rows,&BTreeMap::new(),"2025-12-31",&decisions,&BTreeMap::new()).unwrap();
        assert_eq!(moves.len(),3);
        assert!(pending.is_empty());
        let mut led = Ledger::new("2025-12-31",super::super::buckets::Buckets::default_six(),Some("2023-01-01"));
        let out = led.run(&[],&rows,moves).unwrap();
        assert_eq!(out.len(),2);
        for r in out {
            assert_eq!(r.closing,50_0000);
            assert!(r.entries.iter().all(|e| e.days==944 && e.source_date.as_deref()==Some("2023-06-01")));
        }
    }

    #[test]
    fn 付款排除正则与原式等价() {
        assert!(is_payment_or_return("付暂估货款"));
        assert!(is_payment_or_return("暂估款付款"));
        assert!(is_payment_or_return("暂估采购退货"));
        assert!(is_payment_or_return("收到货款"));
        assert!(!is_payment_or_return("暂估入库"));
        assert!(!is_payment_or_return("冲暂估"));
    }

    #[test]
    fn 五丙_m3_评审组区分调整期() {
        let a = jrow(1, "2025-12-31", "1122", "甲", 0, 100, "转户", "1");
        let mut b = jrow(2, "2025-12-31", "1122", "乙", 100, 0, "转户", "1");
        b.voucher = "调整期".into();
        let rows = postings(&[a, b]);
        assert_ne!(rows[0].review_group(), rows[1].review_group());
    }

    #[test]
    fn 五丙_m1_人工承接不接受纯项目() {
        let ps = postings(&[
            jrow(1, "2025-01-10", "1221", "项目:一标", 0, 100, "转户", "1"),
            jrow(2, "2025-01-10", "1221", "乙", 100, 0, "转户", "1"),
        ]);
        let d = review_confirm("d1", 1, 2, 100, "承接原款", "核对凭证");
        let err = review_transfers(&ps, &BTreeMap::new(), "2025-12-31", &[d], &BTreeMap::new()).unwrap_err();
        assert!(err.to_string().contains("明确分户"));
    }
}
