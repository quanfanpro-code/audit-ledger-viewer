// 应收账款与应收票据互转的同日承接计划 — 移植自原 Skill receivable_bills.py 的 _plan
// 与 连续计龄.py 的 planned_bills。
//
// 本文件只做“规划”：在已归集的 flow::Posting 上确定票据互转承接关系，产出
// kind=应收账款与应收票据互转 的 flow::Move 交给 flow::Ledger 统一回放，
// 不在此重复实现账龄引擎；金额一律万分之一元整数，同笔金额不重复占用。
//
// 与原 Python 一致的规则：
// * 只处理 1121（应收票据）与 1122（应收账款）分录；缺结算客户、暂估转科目
//   标记超过原分录金额均报错，不得以承兑银行名称代替客户。
// * 用户确认决定优先登记：决定金额先占用双方额度（含“按新款计龄”的不连续
//   决定，防止自动配对重复使用同一笔金额）；连续计龄的才生成 Move。
// * 同日、同凭证（凭证字+号+唯一键）、同客户的分组内自动配对：1121→1122 直接连续计龄；
//   1122→1121 须为商业承兑，银行承兑或类型不明列为待确认、不自动承接。
// * 跨日、跨凭证、跨单位一律不自动承接；摘要明示转票据/转回应收/退票/拒付
//   却未建立对应关系的报错，不能按新款重算。
// * 凭证分组用含凭证字的凭证键：无号分录不参与自动配对（原 receivable_bills.py:112
//   同款守卫），001 与 1 保持区分；同号不同凭证字不得并组。
//
// 供核心分工挂接的调用顺序（pipeline 内）：
//   postings → identify_temporary / mark_transfers → bills::plan（rows 已限
//   截止日）→ review_transfers（reserved 需并入 bills 返回的 Move 占用与待确
//   认额度）→ Ledger::run（moves 并入 bills 的 Move；flow::Ledger 需按原
//   _reliable_order 对票据互转放行顺序质疑，见基线复查报告第 5、7 点）。

use super::classify::is_settlement_party;
#[cfg(test)]
use super::classify::BLANK_DETAIL;
use super::flow::{self, Move, Pending, Posting, Record};
use super::input::Review;
use anyhow::{bail, ensure, Result};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

const AUTO_BASIS: &str = "同日同凭证同客户两边对应；发行类第5号5-2第五项：https://www.csrc.gov.cn/csrc/c101802/c7118278/content.shtml";

static NOT_COMMERCIAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"银行承兑|银承|财务公司承兑|非商业承兑|不是商业承兑|非商承|不是商承").unwrap());

/// 票据同日承接计划。rows 须已限定在截止日内（原 Python 在 plan() 内先过滤
/// day<=cutoff 再调 _plan）。decisions 为人工核实判断：kind=“票据确认”、决定为
/// “承接原款”（连续计龄）或“按新款计龄”（不连续）的记录按票据决定处理，
/// 其余忽略（由转户识别处理）。返回（连续计龄的 Move，待确认事项，证据记录，
/// 不连续/按新款计龄占用 (转出行, 转入行, 金额) 供普通转户共同预留）。
pub fn plan(
    rows: &[Posting],
    decisions: &[Review],
) -> Result<(Vec<Move>, Vec<Pending>, Vec<Record>, Vec<(i64, i64, i64)>)> {
    // 只保留应收票据与应收账款分录（编码已由 classify 归集）。
    let rows: Vec<&Posting> = rows
        .iter()
        .filter(|r| r.code == "1121" || r.code == "1122")
        .collect();
    // 剩余额度：同一分录的借、贷两向分别登记，任何一分金额只消耗一次。
    let mut remaining: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for r in &rows {
        ensure!(
            is_settlement_party(&r.unit),
            "第 {} 行缺少结算客户，不能以承兑银行名称代替客户",
            r.id
        );
        let debit = r.debit - r.transfer_dr;
        let credit = r.credit - r.transfer_cr;
        ensure!(
            debit >= 0 && credit >= 0,
            "第 {} 行暂估承接标记超过原分录金额",
            r.id
        );
        // 与原 Python 一致：借、贷两向恒登记（含 0），后续扣减不再判空。
        remaining.insert((r.id, 1), debit);
        remaining.insert((r.id, -1), credit);
    }
    let by_id: BTreeMap<i64, &Posting> = rows.iter().map(|r| (r.id, *r)).collect();

    let mut links: Vec<Move> = Vec::new();
    let mut records: Vec<Record> = Vec::new();
    let mut pending: Vec<Pending> = Vec::new();
    // 非连续计龄（按新款计龄）占用：与连续 Move、待确认一样参与共同预留。
    let mut holds: Vec<(i64, i64, i64)> = Vec::new();
    let mut linked_ids: BTreeSet<i64> = BTreeSet::new();
    // 连续计龄 link 的编号计数：同对重复出现依次加后缀，与原 planned_bills 一致。
    let mut counter: BTreeMap<(i64, i64), usize> = BTreeMap::new();

    // 用户确认决定优先登记：决定金额先占用双方额度（不连续计龄的不生成 Move）。
    // 生产流水线传入的已是按事项编号去重后的有效判断（effective_reviews）；本层仍按传入顺序
    // 逐条登记，以支持同一对分录分笔确认（多笔决定各占额度）；“排除”占用额度不再生成候选，
    // “退回待核实”不处理（撤销原决定，由调用方重新列候选）。
    for d in decisions.iter().filter(|d| d.kind == "票据确认") {
        let s = by_id.get(&d.source_row).copied();
        let t = by_id.get(&d.target_row).copied();
        match (s, t) {
            (Some(s), Some(t)) => {
                if d.decision == "退回待核实" {
                    continue;
                }
                if d.decision == "排除" {
                    ensure!(
                        d.amount > 0 && !d.basis.trim().is_empty(),
                        "排除决定须有金额及依据"
                    );
                    ensure!(
                        d.amount <= room(&remaining, s.id, -1)
                            && d.amount <= room(&remaining, t.id, 1),
                        "票据承接金额超过可关联分录金额或重复使用原账行"
                    );
                    *remaining.get_mut(&(s.id, -1)).unwrap() -= d.amount;
                    *remaining.get_mut(&(t.id, 1)).unwrap() -= d.amount;
                    linked_ids.insert(s.id);
                    linked_ids.insert(t.id);
                    records.push(Record {
                        id: d.id.clone(),
                        kind: flow::BILL.to_owned(),
                        from_unit: s.unit.clone(),
                        from_code: s.code.clone(),
                        to_unit: t.unit.clone(),
                        to_code: t.code.clone(),
                        amount: d.amount,
                        origin_date: Some(s.day.clone()),
                        basis: d.basis.clone(),
                        status: "已排除".to_owned(),
                        path: String::new(),
                    });
                    continue;
                }
                ensure!(
                    d.decision == "承接原款" || d.decision == "按新款计龄",
                    "票据确认记录须明确是否连续计龄并填写具体依据"
                );
                ensure!(
                    !d.basis.trim().is_empty(),
                    "票据确认记录须明确是否连续计龄并填写具体依据"
                );
                register(
                    s,
                    t,
                    d.amount,
                    d.decision == "承接原款",
                    &d.basis,
                    &mut remaining,
                    &mut counter,
                    &mut links,
                    &mut records,
                    &mut linked_ids,
                    &mut holds,
                )?;
            }
            // 截止日后的票据确认决定由调用方随 rows 过滤（原 Python 对双方都在
            // 截止日后的决定直接跳过）；找不到的行号一律报错，不静默跳过。
            _ => bail!("票据确认记录的关联行不在本截止期，或行号不存在"),
        }
    }

    // 同日、同凭证（含凭证字）、同客户分组自动配对（无凭证号分录不参与，与原 Python 一致）。
    let mut grouped: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        if r.row.no.trim().is_empty() {
            continue;
        }
        grouped
            .entry((r.review_group(), r.unit.clone()))
            .or_default()
            .push(i);
    }
    for group in grouped.values() {
        for (source_code, target_code) in [("1122", "1121"), ("1121", "1122")] {
            let sources: Vec<usize> =
                group.iter().copied().filter(|&i| rows[i].code == source_code).collect();
            let targets: Vec<usize> =
                group.iter().copied().filter(|&i| rows[i].code == target_code).collect();
            for &si in &sources {
                for &ti in &targets {
                    let (s, t) = (rows[si], rows[ti]);
                    let amount = room(&remaining, s.id, -1).min(room(&remaining, t.id, 1));
                    if amount <= 0 {
                        continue;
                    }
                    let bill = if target_code == "1121" { t } else { s };
                    if source_code == "1122" && !commercial(bill) {
                        // 银行承兑或类型不明：列待确认、不自动承接；额度照原 Python
                        // 扣减，防止同轮重复配对同一笔金额。
                        *remaining.get_mut(&(s.id, -1)).unwrap() -= amount;
                        *remaining.get_mut(&(t.id, 1)).unwrap() -= amount;
                        let mut keys = vec![
                            (s.code.clone(), s.unit.clone()),
                            (t.code.clone(), t.unit.clone()),
                        ];
                        keys.sort();
                        keys.dedup();
                        let evidence = format!("{} {} {}", bill.row.bill_type, bill.row.original_name, bill.row.memo);
                        let evidence = evidence.trim();
                        let bill_type = if evidence.is_empty() { "未明确" } else { evidence };
                        pending.push(Pending {
                            id: format!("票据:{}:{}", s.id, t.id),
                            reason: format!(
                                "单位 {} 于 {} 凭证号「{}」将应收账款转作应收票据（票据类型：{bill_type}）：原债权是否终止确认、本次是否连续计龄",
                                s.unit, s.day, s.row.no
                            ),
                            rows: vec![s.id, t.id],
                            keys,
                            amount,
                        });
                    } else {
                        register(
                            s,
                            t,
                            amount,
                            true,
                            AUTO_BASIS,
                            &mut remaining,
                            &mut counter,
                            &mut links,
                            &mut records,
                            &mut linked_ids,
                            &mut holds,
                        )?;
                    }
                }
            }
        }
    }
    if !pending.is_empty() {
        // 与原 Python 的 BillConfirmationRequired 一致：存在待确认时不再检查摘要
        // 关键字；已登记的承接与待确认一并返回，列明影响金额后等用户确认。
        return Ok((links, pending, records, holds));
    }
    // 摘要明示转科目而未关联时，即使有凭证号也不能当普通收款重置账龄。
    for r in &rows {
        if linked_ids.contains(&r.id) {
            continue;
        }
        if ["转票据", "转为票据", "转回应收", "退票", "拒付"]
            .iter()
            .any(|k| r.row.memo.contains(k))
        {
            bail!(
                "第 {} 行缺少票据转科目对应关系，请核对同日对应分录；跨日关联当前不支持，不能按新款重算",
                r.id
            );
        }
    }
    Ok((links, pending, records, holds))
}

/// 商业承兑判断：证据含“商业承兑”（或恰为“商承”）且无相反表述。
fn commercial(row: &Posting) -> bool {
    let kind = row.row.bill_type.trim();
    let name = row.row.original_name.trim();
    let memo = row.row.memo.trim();
    // 明确类型优先，任一证据相反则交由用户确认。
    if [kind, name, memo].iter().any(|s| NOT_COMMERCIAL.is_match(s)) {
        return false;
    }
    let positive = |s: &str| s.contains("商业承兑") || s == "商承";
    if !kind.is_empty() { positive(kind) } else { positive(name) || positive(memo) }
}

/// 剩余额度查询：side=1 借方、side=-1 贷方。
fn room(remaining: &BTreeMap<(i64, i64), i64>, id: i64, side: i64) -> i64 {
    remaining.get(&(id, side)).copied().unwrap_or(0)
}

/// 登记一次承接（决定或自动配对）：校验同日同客户双向转科目与剩余额度，扣减
/// 额度并写证据记录；连续计龄的生成 Move。任何一分金额不重复占用。
#[allow(clippy::too_many_arguments)]
fn register(
    source: &Posting,
    target: &Posting,
    amount: i64,
    continuous: bool,
    basis: &str,
    remaining: &mut BTreeMap<(i64, i64), i64>,
    counter: &mut BTreeMap<(i64, i64), usize>,
    links: &mut Vec<Move>,
    records: &mut Vec<Record>,
    linked_ids: &mut BTreeSet<i64>,
    holds: &mut Vec<(i64, i64, i64)>,
) -> Result<()> {
    ensure!(
        source.unit == target.unit && source.day == target.day,
        "票据转科目须为同一结算客户、同一记账日；跨日记录需先核实原账"
    );
    let mut pair = [source.code.as_str(), target.code.as_str()];
    pair.sort_unstable();
    ensure!(pair == ["1121", "1122"], "票据关联只允许应收账款与应收票据双向转科目");
    ensure!(
        amount > 0
            && amount <= room(remaining, source.id, -1)
            && amount <= room(remaining, target.id, 1),
        "票据承接金额超过可关联分录金额或重复使用原账行"
    );
    *remaining.get_mut(&(source.id, -1)).unwrap() -= amount;
    *remaining.get_mut(&(target.id, 1)).unwrap() -= amount;
    if !continuous {
        holds.push((source.id, target.id, amount));
    }
    linked_ids.insert(source.id);
    linked_ids.insert(target.id);
    // 连续计龄 link 的编号：同对重复出现依次加后缀，与原 planned_bills 一致。
    let id = if continuous {
        let n = counter.entry((source.id, target.id)).or_default();
        *n += 1;
        if *n == 1 {
            format!("票据:{}:{}", source.id, target.id)
        } else {
            format!("票据:{}:{}:{}", source.id, target.id, *n)
        }
    } else {
        format!("票据:{}:{}", source.id, target.id)
    };
    records.push(Record {
        id: id.clone(),
        kind: flow::BILL.to_owned(),
        from_unit: source.unit.clone(),
        from_code: source.code.clone(),
        to_unit: target.unit.clone(),
        to_code: target.code.clone(),
        amount,
        origin_date: Some(source.day.clone()),
        basis: basis.to_owned(),
        status: if continuous { "连续计龄" } else { "不连续计龄" }.to_owned(),
        path: String::new(),
    });
    if continuous {
        let mut source = source.clone();
        let mut target = target.clone();
        // 原 连续计龄.py:230-237：票据互转不受“转入行在前”的顺序质疑。
        source.order_reliable = true;
        target.order_reliable = true;
        links.push(Move {
            source,
            target,
            side: 1, // 票据互转固定：转出方消耗贷方（收款冲应收），转入方占用借方
            amount,
            kind: flow::BILL,
            basis: basis.to_owned(),
            id,
            reversal: String::new(),
            origin: String::new(),
            ordered: false,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::classify::JournalRow;

    // plan 不含截止日参数：调用方传入 rows 前已按截止日过滤；测试数据全部有效。
    fn post(id: i64, day: &str, no: &str, code: &str, unit: &str, debit: i64, credit: i64, memo: &str, bill: &str) -> Posting {
        Posting {
            row: JournalRow {
                original_code: code.into(),
                original_name: String::new(),
                bill_type: String::new(),
                code: code.into(),
                category: String::new(),
                unit: unit.into(),
                date: day.into(),
                debit: debit.max(0),
                credit: credit.max(0),
                memo: memo.into(),
                voucher: if no.is_empty() { format!("v[{day}:{id}]") } else { format!("v[202506:{no}]") },
                word: "记".into(),
                no: no.into(),
                src: 1,
                line: id,
                id,
                temporary: false,
                bill: bill.into(),
                year: 2025,
            },
            id,
            day: day.into(),
            code: code.into(),
            unit: unit.into(),
            debit: debit.max(0),
            credit: credit.max(0),
            position: id as usize,
            transfer_dr: 0,
            transfer_cr: 0,
            temporary: false,
            bill: bill.into(),
            order_reliable: false,
            ref_temporary_origin: String::new(),
        }
    }

    fn review(s: i64, t: i64, amount: i64, decision: &str, basis: &str) -> Review {
        Review {
            id: format!("票据:{}:{}", s, t),
            kind: "票据确认".into(),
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

    // 原 test_商业承兑按原应收两批账龄承接且分别列示科目（规划层）：
    // 同日同凭证同客户、商业承兑，自动连续承接；两笔老应收只有借方，不参与转出。
    #[test]
    fn 商业承兑同日同凭证自动连续承接() {
        let rows = vec![
            post(2, "2023-01-01", "销售1", "1122", "单位甲", 20000, 0, "", ""),
            post(3, "2025-01-01", "销售2", "1122", "单位甲", 10000, 0, "", ""),
            post(4, "2025-06-01", "收票1", "1121", "单位甲", 25000, 0, "商业承兑", "票1"),
            post(5, "2025-06-01", "收票1", "1122", "单位甲", 0, 25000, "", ""),
        ];
        let (moves, pending, records, _) = plan(&rows, &[]).unwrap();
        assert!(pending.is_empty());
        assert_eq!(moves.len(), 1);
        let mv = &moves[0];
        assert_eq!((mv.source.id, mv.target.id, mv.amount, mv.side), (5, 4, 25000, 1));
        assert_eq!(mv.kind, flow::BILL);
        assert_eq!(mv.id, "票据:5:4");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, "连续计龄");
        assert!(records[0].basis.contains("发行类第5号"));
    }

    // 原 test_工作流同一收票分录分笔确认保留各自依据和不连续部分（规划层）：
    // 三条决定两条连续一条不连续；连续编号依次 票据:3:4、票据:3:4:2；不连续只留
    // 证据不生成 Move；决定占满额度后不再自动配对（银行承兑也不会转待确认）。
    #[test]
    fn 同一收票分录分三笔确认() {
        let rows = vec![
            post(2, "2023-01-01", "销售1", "1122", "单位甲", 20000, 0, "", ""),
            post(3, "2025-06-01", "收票", "1122", "单位甲", 0, 10000, "", ""),
            post(4, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "", "票一"),
        ];
        let decisions = vec![
            review(3, 4, 4000, "承接原款", "结算清单甲"),
            review(3, 4, 5000, "承接原款", "结算清单乙"),
            review(3, 4, 1000, "按新款计龄", "终止确认附件"),
        ];
        let (moves, pending, records, _) = plan(&rows, &decisions).unwrap();
        assert!(pending.is_empty());
        assert_eq!(
            moves.iter().map(|m| (m.id.as_str(), m.amount)).collect::<Vec<_>>(),
            vec![("票据:3:4", 4000), ("票据:3:4:2", 5000)]
        );
        assert_eq!(records.len(), 3);
        assert_eq!(
            [records[0].status.as_str(), records[1].status.as_str(), records[2].status.as_str()],
            ["连续计龄", "连续计龄", "不连续计龄"]
        );
        assert_eq!(
            [records[0].basis.as_str(), records[1].basis.as_str(), records[2].basis.as_str()],
            ["结算清单甲", "结算清单乙", "终止确认附件"]
        );
    }

    // 原 test_银行或不明票据类型不能自动套商业承兑规则（规划层）：银行承兑与类型
    // 不明进入待确认；确认“承接原款”后连续计龄；确认“按新款计龄”则不生成 Move。
    #[test]
    fn 银行承兑进入待确认_确认后按决定处理() {
        let mk = |memo: &str| {
            vec![
                post(2, "2023-01-01", "销售1", "1122", "单位甲", 20000, 0, "", ""),
                post(4, "2025-06-01", "收票", "1121", "单位甲", 20000, 0, memo, "票1"),
                post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 20000, "", ""),
            ]
        };
        for memo in ["银行承兑", ""] {
            let rows = mk(memo);
            let (moves, pending, _, _) = plan(&rows, &[]).unwrap();
            assert!(moves.is_empty(), "memo={memo}");
            assert_eq!(pending.len(), 1, "memo={memo}");
            assert_eq!(pending[0].amount, 20000);
            assert_eq!(pending[0].rows, vec![5, 4]);
            assert!(pending[0].reason.contains("原债权是否终止确认"), "memo={memo}");
        }
        let rows = mk("银行承兑");
        let (moves, pending, _, _) =
            plan(&rows, &[review(5, 4, 20000, "承接原款", "已核实该银行承兑结算使原应收债权终止确认")]).unwrap();
        assert!(pending.is_empty());
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].amount, 20000);
        let (moves, pending, records, _) =
            plan(&rows, &[review(5, 4, 20000, "按新款计龄", "已核实原债权终止确认")]).unwrap();
        assert!(moves.is_empty() && pending.is_empty());
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, "不连续计龄");
    }

    // 原 test_收票部分兑付转回应收再收款仍沿用原债权日期（规划层）：票据转回应收
    // （1121→1122）不检查商业承兑；摘要含“退票”但已建立对应关系，不报错。
    #[test]
    fn 票据转回应收不检查商业承兑() {
        let rows = vec![
            post(2, "2023-01-01", "销售1", "1122", "单位甲", 20000, 0, "", ""),
            post(5, "2025-02-01", "退票", "1121", "单位甲", 0, 16000, "退票", "票1"),
            post(6, "2025-02-01", "退票", "1122", "单位甲", 16000, 0, "退票", ""),
        ];
        let (moves, pending, _, _) = plan(&rows, &[]).unwrap();
        assert!(pending.is_empty());
        assert_eq!(moves.len(), 1);
        assert_eq!((moves[0].source.id, moves[0].target.id, moves[0].amount), (5, 6, 16000));
    }

    // 原 test_票据科目识别.py:21-28（规划层）：跨日明示转票据必须报错，不能默默按新款重算。
    #[test]
    fn 跨日明示转票据报错() {
        let rows = vec![
            post(2, "2023-01-01", "销售", "1122", "客户甲", 10000, 0, "", ""),
            post(3, "2025-06-01", "记-001", "1122", "客户甲", 0, 10000, "应收转票据", ""),
            post(4, "2025-06-02", "记-002", "1121", "客户甲", 10000, 0, "商业承兑汇票", ""),
        ];
        let err = plan(&rows, &[]).unwrap_err();
        assert!(err.to_string().contains("跨日关联当前不支持"));
    }

    // 跨日、跨凭证、跨单位同额、无凭证号均不自动承接。
    #[test]
    fn 跨日跨凭证跨单位不自动承接() {
        let cross_day = vec![
            post(2, "2025-06-01", "记-001", "1122", "单位甲", 0, 10000, "", ""),
            post(3, "2025-06-02", "记-002", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
        ];
        let cross_voucher = vec![
            post(2, "2025-06-01", "记-001", "1122", "单位甲", 0, 10000, "", ""),
            post(3, "2025-06-01", "记-002", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
        ];
        let cross_unit = vec![
            post(2, "2025-06-01", "业务", "1122", "单位甲", 0, 20000, "", ""),
            post(3, "2025-06-01", "业务", "1121", "单位乙", 20000, 0, "商业承兑", "票1"),
        ];
        let no_voucher = vec![
            post(2, "2025-06-01", "", "1122", "单位甲", 0, 10000, "", ""),
            post(3, "2025-06-01", "", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
        ];
        for rows in [&cross_day, &cross_voucher, &cross_unit, &no_voucher] {
            let (moves, pending, _, _) = plan(rows, &[]).unwrap();
            assert!(
                moves.is_empty() && pending.is_empty(),
                "{}",
                rows.iter().map(|r| r.id.to_string()).collect::<Vec<_>>().join(",")
            );
        }
    }

    // 部分转移与同笔金额不重复占用：一笔应收贷方只被第一张票占满，第二张不再配对。
    #[test]
    fn 同笔金额不重复占用() {
        let rows = vec![
            post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 10000, "", ""),
            post(4, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
            post(6, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "商业承兑", "票2"),
        ];
        let (moves, pending, _, _) = plan(&rows, &[]).unwrap();
        assert!(pending.is_empty());
        assert_eq!(moves.len(), 1);
        assert_eq!((moves[0].source.id, moves[0].target.id), (5, 4));
    }

    // 决定优先占用额度，自动配对只补足剩余；决定超额或零额报错。
    #[test]
    fn 决定优先_自动配对补足剩余() {
        let rows = vec![
            post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 10000, "", ""),
            post(4, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
        ];
        let (moves, pending, records, _) = plan(&rows, &[review(5, 4, 4000, "按新款计龄", "终止确认附件")]).unwrap();
        assert!(pending.is_empty());
        // 证据记录两条：不连续决定一条 + 自动配对补足剩余一条。
        assert_eq!(records.len(), 2);
        assert_eq!([records[0].status.as_str(), records[1].status.as_str()], ["不连续计龄", "连续计龄"]);
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].amount, 6000);
        assert!(plan(&rows, &[review(5, 4, 30000, "承接原款", "依据")]).is_err());
        assert!(plan(&rows, &[review(5, 4, 0, "承接原款", "依据")]).is_err());
    }

    // 决定校验：跨日、引用不存在行号、缺依据均报错；非“票据确认”类决定不归本职责。
    #[test]
    fn 决定校验报错() {
        let rows = vec![
            post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 10000, "", ""),
            post(4, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
            post(6, "2025-06-02", "收票", "1121", "单位甲", 10000, 0, "商业承兑", "票2"),
        ];
        let err = plan(&rows, &[review(5, 6, 5000, "承接原款", "依据")]).unwrap_err();
        assert!(err.to_string().contains("同一记账日"));
        let err = plan(&rows, &[review(5, 999, 5000, "承接原款", "依据")]).unwrap_err();
        assert!(err.to_string().contains("行号不存在"));
        let err = plan(&rows, &[review(5, 4, 5000, "承接原款", "")]).unwrap_err();
        assert!(err.to_string().contains("依据"));
        let mut other = review(5, 5, 5000, "承接原款", "依据");
        other.kind = "转户确认".into();
        assert!(plan(&rows, &[other]).is_ok());
    }

    // 待确认与已承接并存：同凭证内商承部分自动承接，类型不明部分列待确认。
    #[test]
    fn 待确认与已承接并存() {
        let rows = vec![
            post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 20000, "", ""),
            post(4, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "商业承兑", "票1"),
            post(6, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, "", "票2"),
        ];
        let (moves, pending, _, _) = plan(&rows, &[]).unwrap();
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].target.id, 4);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].amount, 10000);
        assert_eq!(
            pending[0].keys,
            vec![
                ("1121".to_owned(), "单位甲".to_owned()),
                ("1122".to_owned(), "单位甲".to_owned())
            ]
        );
    }

    // 客户与标记校验：缺结算客户或占位名报错；暂估转科目标记超过原分录金额报错。
    #[test]
    fn 客户与标记校验() {
        let rows = vec![post(2, "2025-06-01", "收票", "1122", BLANK_DETAIL, 0, 10000, "", "")];
        assert!(plan(&rows, &[]).is_err());
        let mut r = post(2, "2025-06-01", "收票", "1122", "单位甲", 0, 10000, "", "");
        r.transfer_cr = 20000;
        assert!(plan(&[r], &[]).is_err());
    }

    // 商承证据正反判定：含“商业承兑”或恰为“商承”自动承接；银行承兑、
    // 非商业承兑等相反表述一律待确认。
    #[test]
    fn 商承证据正反判定() {
        let mk = |memo: &str| {
            vec![
                post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 10000, "", ""),
                post(4, "2025-06-01", "收票", "1121", "单位甲", 10000, 0, memo, "票1"),
            ]
        };
        for (memo, auto) in [("商业承兑", true), ("商承", true), ("银行承兑汇票", false), ("非商业承兑", false)] {
            let (moves, pending, _, _) = plan(&mk(memo), &[]).unwrap();
            assert_eq!(moves.is_empty(), !auto, "memo={memo}");
            assert_eq!(pending.is_empty(), auto, "memo={memo}");
        }
    }

    // 万分之一元整数精度：12.3456 元（123456）按原额承接，不取整。
    #[test]
    fn 万分之一元精度() {
        let rows = vec![
            post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 123456, "", ""),
            post(4, "2025-06-01", "收票", "1121", "单位甲", 123456, 0, "商业承兑", "票1"),
        ];
        let (moves, _, _, _) = plan(&rows, &[]).unwrap();
        assert_eq!(moves[0].amount, 123456);
    }

    // 票据候选改判为“退回待核实/排除”不得再报错：退回不占额度仍列候选；排除占额度且不再配对。
    #[test]
    fn 票据决定退回与排除不再报错() {
        let rows = || {
            vec![
                post(2, "2023-01-01", "销售1", "1122", "单位甲", 20000, 0, "", ""),
                post(4, "2025-06-01", "收票", "1121", "单位甲", 20000, 0, "银行承兑", "票1"),
                post(5, "2025-06-01", "收票", "1122", "单位甲", 0, 20000, "", ""),
            ]
        };
        let (moves, pending, _, _) =
            plan(&rows(), &[review(5, 4, 20000, "退回待核实", "")]).unwrap();
        assert!(moves.is_empty());
        assert_eq!(pending.len(), 1, "退回待核实后仍作为待确认候选");
        let (moves, pending, records, _) =
            plan(&rows(), &[review(5, 4, 20000, "排除", "不是同一笔款，分别按普通业务")]).unwrap();
        assert!(moves.is_empty() && pending.is_empty());
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, "已排除");
    }
}
