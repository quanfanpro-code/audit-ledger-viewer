// 账龄模块行为测试：以真实账套导入数据驱动完整流水线，验证规格中的关键场景。
// 覆盖：例三默认起算分档、例一转户承接、例二对抵、四位小数、票据开关、期初指定档；
// 本分工（mod/store）：试算 header 与 resultId、试算不落库与 trial 查询、saved 旧编号拒绝、
// 多截止日逐个排除未来证据、publish_calculated 并发复核、设置部分字段与期初换算、
// 核实判断候选还原与改判回看、状态各阶段（未计算/零行/已保存/关账重开）、未建表清空、多户发布。

use super::*;
use crate::importer::{Batch, read::Sheet};
use rusqlite::Connection;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn path(ext: &str) -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join("账龄测试");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "账龄-{}-{}-{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        ext
    ))
}

fn fresh() -> Connection {
    crate::db::open(&path("auditbook")).unwrap()
}

fn sheet(name: &str, s: &str) -> Sheet {
    Sheet {
        file: name.into(),
        sheet: "表一".into(),
        format: "CSV".into(),
        merges: vec![],
        rows: s.lines().map(|l| l.split(',').map(str::to_owned).collect()).collect(),
        ..Default::default()
    }
}

fn save(c: &mut Connection, sheets: Vec<Sheet>) {
    let mut b = Batch::new(c, sheets).unwrap();
    b.preview(c).unwrap();
    b.commit(c, "更新").unwrap();
}

/// 序时账：期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户
fn journal(rows: &str) -> Sheet {
    sheet("序时账", &format!("期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n{rows}"))
}

/// 辅助余额：期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额
fn aux(rows: &str) -> Sheet {
    sheet("辅助余额", &format!("期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n{rows}"))
}

/// 科目余额表：期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
fn balance(rows: &str) -> Sheet {
    sheet("科目余额表", &format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n{rows}"))
}

/// 例三：默认最早年初起算，老款逐年进入正常分档。
#[test]
fn 例三_默认起算逐年进档() {
    let mut c = fresh();
    save(&mut c, vec![
        aux(concat!(
            "202301,1122,应收账款,甲,100,,,100\n",
            "202412,1122,应收账款,甲,100,,,100\n",
            "202512,1122,应收账款,甲,100,,,100"
        )),
        journal("202301,2023-01-05,记,1,1001,银行存款,收款,100,\n202301,2023-01-05,记,1,6001,主营业务收入,销售,,100,"),
    ]);
    // 先把期初行金额修正为 100（上面把空格压缩后借方发生为空）。
    let cases: &[(i64, &str, i64, i64)] = &[
        (364, "2023-12-31", 100_0000, 0),
        (730, "2024-12-31", 100_0000, 1),
        (1095, "2025-12-31", 100_0000, 2),
    ];
    for &(days, cutoff, amount, bucket) in cases {
        let a = json!({"startDate": "2023-01-01", "cutoffDate": cutoff});
        let x = calculate(&c, &a).unwrap();
        let r = x["results"].as_array().unwrap();
        let target = r.iter().find(|r| r["code"] == "1122" && r["unit"] == "甲").expect("应有甲分户");
        assert_eq!(target["closing"].as_i64().unwrap(), amount, "{cutoff}");
        let e = target["entries"].as_array().unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0]["days"].as_i64().unwrap(), days, "{cutoff}");
        assert_eq!(e[0]["bucket"].as_i64().unwrap(), bucket, "{cutoff}");
        // 其中期初带入：余额的其中数。
        let opening_in: i64 = e.iter().filter(|x| x["amount"].as_i64().unwrap() > 0).map(|x| x["amount"].as_i64().unwrap()).sum();
        assert_eq!(opening_in, amount, "{cutoff} 期初带入");
        // 起算日显式指定为 2023-01-01：期初层来源即该日。
        assert_eq!(target["origin_start"].as_str().unwrap(), "2023-01-01");
    }
}

/// 例一：转给乙公司后账龄从原形成日连续计算；仅凭同额不自动转户，人工确认后承接链可查。
#[test]
fn 例一_转户承接保留原日期() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202306,2023-06-01,记,1,1001,银行存款,,  ,100,\n",
        "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,60,甲\n",
        "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,60,,乙\n",
        "202509,2025-09-01,记,3,1001,银行存款,还款,20,,\n",
        "202509,2025-09-01,记,3,1221,其他应收款,还款,,20,乙"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});
    // 第一次计算没有人工转移依据：金额相同不能自动判转户，列成对候选待核实。
    // 真实页面 agingCalculate 先发布保存结果，核实候选只随已保存结果提供，
    // 因此先用真实发布入口落一份预览结果，再计算同载荷核对账龄明细。
    publish(&mut c, &a).unwrap();
    let pre = calculate(&c, &a).unwrap();
    let pr = pre["results"].as_array().unwrap();
    let pj = pr.iter().find(|r| r["code"] == "1122").expect("甲应收");
    let py = pr.iter().find(|r| r["code"] == "1221" && r["unit"] == "乙").expect("乙其他应收");
    assert_eq!(pj["closing"].as_i64().unwrap(), 40_0000);
    assert_eq!(py["closing"].as_i64().unwrap(), 40_0000);
    // 未确认时乙的 40 来自普通核销余层，不能套用甲的原形成日。
    let pe = py["entries"].as_array().unwrap();
    assert_eq!(pe.len(), 1);
    assert_eq!(pe[0]["days"].as_i64().unwrap(), 213);
    assert_eq!(pe[0]["bucket"].as_i64().unwrap(), 0);
    assert!(
        pre["records"].as_array().unwrap().iter().all(|x| x["kind"] != flow::CROSS_UNIT
            || x["status"] != "已承接"),
        "无明确依据不得自动转户：{}",
        pre["records"]
    );
    let pending = pre["pending"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "应生成一条成对候选：{pending:?}");
    let cand = &pending[0];
    assert_eq!(cand["amount"].as_i64().unwrap(), 60_0000);
    assert_eq!(cand["rows"].as_array().unwrap().len(), 2, "候选须成对给出双方原账行");
    let cid = cand["id"].as_str().unwrap().to_owned();
    // 通过真实 save_review 以成对候选核实承接，保存后清结果并提示重算。
    save_review(
        &c,
        &json!({"id": cid, "decision": "承接原款", "basis": "经核实：甲公司应收账款转给乙公司，双方确认"}),
    )
    .unwrap();
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    let x = publish(&mut c, &a).unwrap();
    assert_eq!(x["saved"], json!(true));
    let saved = store::read(&c).unwrap();
    let pr = saved.results.iter();
    let jia = pr.clone().find(|r| r.code == "1122").expect("甲应收");
    let yi = pr.clone().find(|r| r.code == "1221" && r.unit == "乙").expect("乙其他应收");
    assert_eq!(jia.closing, 40_0000);
    assert_eq!(yi.closing, 40_0000);
    // 原形成日 2023-06-01 → 944 天，两户相同。
    for one in [jia, yi] {
        assert_eq!(one.entries.len(), 1, "{}", one.unit);
        assert_eq!(one.entries[0].days, 944);
        assert_eq!(one.entries[0].bucket, 2); // 731–1095 天
    }
    // 历史转移额与期末留存分列。
    let mv = saved
        .records
        .iter()
        .find(|x| x.kind == flow::CROSS_UNIT)
        .expect("应有跨单位转移记录");
    assert_eq!(mv.amount, 60_0000);
    assert_eq!(mv.status, "已承接");
    assert!(saved.pending.is_empty(), "摘要明确对应应自动承接");
}

/// 例二：账龄内部对抵与原报表分开；合同资产100、合同负债30 → 最终列示70。
#[test]
fn 例二_对抵只作用于账龄结果() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1486,合同资产,确认,100,,丙\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,确认,,100,\n",
        "202601,2026-01-20,记,2,2204,合同负债,预收,,30,丙\n",
        "202601,2026-01-20,记,2,1001,银行存款,收款,30,,"
    ))]);
    let x = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let r = x["results"].as_array().unwrap();
    let asset = r.iter().find(|x| x["code"] == "1486").unwrap();
    assert_eq!(asset["closing"].as_i64().unwrap(), 70_0000, "最终列示 70");
    let offsets = x["offsets"].as_array().unwrap();
    assert_eq!(offsets.len(), 1);
    assert_eq!(offsets[0]["asset"].as_i64().unwrap(), 100_0000, "原账两笔分列");
    assert_eq!(offsets[0]["liability"].as_i64().unwrap(), 30_0000);
    assert_eq!(offsets[0]["offset"].as_i64().unwrap(), 30_0000);
    // 原账勾稽取对抵前原账：合同资产原账 100 自洽；截止日无余额依据的科目不虚报缺口。
    let rec = x["reconcile"].as_object().unwrap();
    let accounts = rec["accounts"].as_array().unwrap();
    let asset_before = accounts.iter().find(|a| a["code"] == "1486").unwrap();
    assert_eq!(asset_before["closing"].as_str().unwrap(), "100.0000", "勾稽为对抵前原账");
    assert_eq!(asset_before["ok"], json!(true));
    assert!(rec["partyCutoff"].as_array().unwrap().is_empty(), "无余额依据不得虚报缺口");
    assert!(rec["subjectCutoff"].as_array().unwrap().is_empty());
}

/// 四位小数：12.3456 元减 0.0001 元剩 12.3455 元，全程不丢精度。
#[test]
fn 四位小数精度() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-05,记,1,1122,应收账款,赊销,12.3456,,丁\n",
        "202601,2026-01-05,记,1,6001,主营业务收入,销售,,12.3456,\n",
        "202602,2026-02-05,记,2,1001,银行存款,回款,0.0001,,\n",
        "202602,2026-02-05,记,2,1122,应收账款,回款,,0.0001,丁"
    ))]);
    let x = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["code"] == "1122").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 123455); // 12.3455 元
}

/// 票据开关：默认不纳入应收票据；开启后单列且不与八类混淆。
#[test]
fn 票据开关() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1121,应收票据,收票,50,,戊\n",
        "202601,2026-01-10,记,1,1122,应收账款,转票据,,50,戊\n",
        "202601,2026-01-10,记,2,1122,应收账款,赊销,80,,戊\n",
        "202601,2026-01-10,记,2,6001,主营业务收入,销售,,80,"
    ))]);
    let off = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    assert!(off["results"].as_array().unwrap().iter().all(|r| r["code"] != "1121"));
    let on = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true})).unwrap();
    let bill = on["results"].as_array().unwrap().iter().find(|r| r["code"] == "1121").expect("开启后应单列票据");
    assert_eq!(bill["closing"].as_i64().unwrap(), 50_0000);
    let ar = on["results"].as_array().unwrap().iter().find(|r| r["code"] == "1122").unwrap();
    assert_eq!(ar["closing"].as_i64().unwrap(), 30_0000); // 80 新增 - 50 转出票据占用
}

/// 期初指定档：手动分档参与先进先出，先消耗老档（规格 4.2.1 例子）。
#[test]
fn 期初指定档先消耗老档() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202601,1122,应收账款,壬,100,,,100"),
        journal(concat!(
            "202601,2026-01-15,记,2,1001,银行存款,当天收回,30,,\n",
            "202601,2026-01-15,记,2,1122,应收账款,当天收回,,30,壬"
        )),
    ]);
    // 同日截止（起算=截止=2026-01-15）：指定一年以内 60、1–2 年 40；
    // 当天收回 30 先销较老的 40 档层。若起算提前到 01-01，原算法会把期初指定档
    // 按经过天数整体顺延（60 进第二档、40 进第三档），见「期初指定档经天数顺延」。
    save_settings(&c, &json!({
        "save": true, "startDate": "2026-01-15", "cutoffDate": "2026-01-15"
    })).unwrap();
    save_allocations(&c, &json!([{
        "code": "1122", "unit": "壬", "direction": "debit",
        "buckets": [600000, 400000, 0, 0, 0, 0], "source": "手工", "file": "", "sheet": "", "row": 0
    }])).unwrap();
    // 同日截止：2026-01-15。指定一年以内 60、1–2 年 40；当天收回 30 先销较老的 40 档层。
    let x = calculate(&c, &json!({"startDate": "2026-01-15", "cutoffDate": "2026-01-15"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "壬").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 70_0000);
    let buckets: Vec<i64> = r["buckets"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
    assert_eq!(buckets[0], 60_0000);
    assert_eq!(buckets[1], 10_0000);
    // 默认（无指定档）时同样收回 30 后剩余 70 全在第一档。
    save_allocations(&c, &json!([])).unwrap();
    let y = calculate(&c, &json!({"startDate": "2026-01-15", "cutoffDate": "2026-01-15"})).unwrap();
    let r2 = y["results"].as_array().unwrap().iter().find(|r| r["unit"] == "壬").unwrap();
    let b2: Vec<i64> = r2["buckets"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
    assert_eq!(b2[0], 70_0000);
}

/// 试算：带 header、resultId 与 trial 标识，不落库；同一载荷可按 source=trial 查询。
#[test]
fn 试算标识与trial查询() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,庚\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let out = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    assert_eq!(out["trial"], json!(true));
    let rid = out["resultId"].as_str().unwrap().to_owned();
    assert!(!rid.is_empty());
    assert_eq!(out["header"]["id"], json!(rid));
    assert_eq!(out["header"]["cutoffDate"], json!("2026-12-31"));
    assert_eq!(out["header"]["finishedAt"], json!(""));
    assert_eq!(out["preview"], json!(false));
    // 试算不落库。
    let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='analysis_results')", [], |r| r.get(0)).unwrap();
    assert!(!exists, "试算不得建表");
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "not_calculated");
    // 同一请求内按试算来源查询：状态、明细与来源。
    let ts = query(&c, &json!({"view": "status", "source": "trial", "trial": out})).unwrap();
    assert_eq!(ts["state"], "ready");
    assert_eq!(ts["trial"], json!(true));
    assert_eq!(ts["resultId"], json!(rid));
    let out2 = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let t = query(&c, &json!({"view": "parties", "source": "trial", "trial": out2, "resultId": out2["resultId"]})).unwrap();
    assert_eq!(t["total"], 1);
    assert_eq!(t["rows"][0]["closing"], "100.0000");
    let key = t["rows"][0]["key"].as_str().unwrap().to_owned();
    let src = query(&c, &json!({"view": "sources", "source": "trial", "trial": out2, "key": key})).unwrap();
    assert!(src["rows"].as_array().unwrap().len() >= 1);
    // 编号不符与缺失载荷必须拒绝。
    let err = query(&c, &json!({"view": "parties", "source": "trial", "trial": out2, "resultId": "旧编号"})).unwrap_err();
    assert!(err.to_string().contains("不符"), "{err}");
    let err = query(&c, &json!({"view": "parties", "source": "trial"})).unwrap_err();
    assert!(err.to_string().contains("临时试算"), "{err}");
}

/// 状态各阶段：未计算（默认起止日与规则）、已保存（编号与完成时间）、零行结果、关账重开。
#[test]
fn 状态各阶段与默认规则() {
    let file = path("auditbook");
    let mut c2 = crate::db::open(&file).unwrap();
    save(&mut c2, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,己\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let st = query(&c2, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "not_calculated");
    assert_eq!(st["defaultStart"], json!("2026-01-01"));
    assert_eq!(st["defaultCutoff"], json!("2026-01-10"));
    assert_eq!(st["limitsDays"], json!(buckets::DEFAULT_LIMITS));
    assert!(st["subjects"].as_array().unwrap().iter().any(|s| s == "1122"));
    assert!(st["resultId"].is_null());
    let x = publish(&mut c2, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    assert_eq!(x["saved"], json!(true));
    let st = query(&c2, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    let rid = st["resultId"].as_str().unwrap().to_owned();
    assert!(!st["completedAt"].as_str().unwrap_or("").is_empty(), "应带完成时间");
    assert_eq!(st["preview"], json!(false));
    assert_eq!(st["exportable"], json!(true));
    assert_eq!(st["pendingAmount"], json!("0.0000"));
    assert_eq!(st["rows"], 1);
    assert_eq!(st["startDate"], json!("2026-01-01"));
    assert_eq!(st["cutoffDate"], json!("2026-01-31"));
    // 关账重开：同一文件连接读取同一结果。
    drop(c2);
    let mut c3 = crate::db::open(&file).unwrap();
    let st = query(&c3, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["resultId"], json!(rid));
    // 旧编号跨账拒绝：导入清空后按旧编号查询被拒绝。
    save(&mut c3, vec![journal(concat!(
        "202602,2026-02-10,记,4,1001,银行存款,收款,30,,\n",
        "202602,2026-02-10,记,4,1122,应收账款,回款,,30,己"
    ))]);
    assert_eq!(query(&c3, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    let err = query(&c3, &json!({"view": "parties", "resultId": rid})).unwrap_err();
    assert!(err.to_string().contains("失效") || err.to_string().contains("尚未计算"), "{err}");
    // 零行结果：账套确有数据但无往来余额，仍是“已计算”而非未计算。
    let mut c4 = fresh();
    save(&mut c4, vec![journal(concat!(
        "202601,2026-01-10,记,1,1001,银行存款,收款,100,,\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    publish(&mut c4, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let st = query(&c4, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["rows"], 0, "零行结果不能假设有一块");
}

/// 多截止日：cutoffDates 逐个排除未来证据；跨年保存后按截止日分段查询。
#[test]
fn 多截止日逐个排除未来证据() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202506,2025-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202506,2025-06-01,记,1,6001,主营业务收入,销售,,100,\n",
        "202602,2026-02-01,记,2,1001,银行存款,回款,100,,\n",
        "202602,2026-02-01,记,2,1122,应收账款,回款,,100,甲"
    ))]);
    let a = json!({"startDate": "2025-01-01", "cutoffDates": ["2025-12-31", "2026-12-31"]});
    let x = calculate(&c, &a).unwrap();
    assert_eq!(x["trial"], json!(true));
    assert_eq!(x["cutoffDates"].as_array().unwrap().len(), 2);
    let secs = x["sections"].as_array().unwrap();
    assert_eq!(secs.len(), 2);
    // 2025 截止段排除 2026 年回款（未来证据），期末仍为 100。
    let s0 = &secs[0];
    assert_eq!(s0["cutoffDate"], json!("2025-12-31"));
    let r0 = s0["results"].as_array().unwrap();
    let row0 = r0.iter().find(|r| r["code"] == "1122").expect("2025 段应有甲分户");
    assert_eq!(row0["closing"].as_i64().unwrap(), 100_0000);
    let e0 = row0["entries"].as_array().unwrap();
    assert!(
        e0.iter().all(|e| e["source_date"].as_str().unwrap_or("") <= "2025-12-31"),
        "不得借未来分录"
    );
    // 2026 截止段含回款，期末为 0。
    let s1 = &secs[1];
    let r1 = s1["results"].as_array().unwrap();
    let sum1: i64 = r1.iter().filter(|r| r["code"] == "1122").map(|r| r["closing"].as_i64().unwrap()).sum();
    assert_eq!(sum1, 0, "2026 段回款后余额为 0");
    // 试算来源按截止日分段查询：仍标记 trial，各截止日保留各自数字。
    let tr0 = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2025-12-31"})).unwrap();
    assert_eq!(tr0["trial"], json!(true));
    assert_eq!(tr0["cutoffDate"], json!("2025-12-31"));
    let tr0_row = tr0["rows"].as_array().unwrap().iter().find(|r| r["code"] == "1122").expect("试算 2025 段应有行");
    assert_eq!(tr0_row["closing"], "100.0000");
    let tr1 = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2026-12-31"})).unwrap();
    assert_eq!(tr1["trial"], json!(true));
    assert_eq!(tr1["cutoffDate"], json!("2026-12-31"));
    assert!(
        tr1["total"] == 0
            || tr1["rows"].as_array().unwrap().iter().all(|r| r["closing"] == "0.0000")
    );
    // 保存后一份结果，分段查询；未计算日期不得替代，已存分段不标试算。
    let x = publish(&mut c, &a).unwrap();
    let id = x["resultId"].as_str().unwrap().to_owned();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["cutoffDates"].as_array().unwrap().len(), 2);
    let t0 = query(&c, &json!({"view": "parties", "cutoffDate": "2025-12-31", "resultId": id})).unwrap();
    assert_eq!(t0["trial"], json!(false), "已存多截止日分段不得标成试算");
    let row0 = t0["rows"].as_array().unwrap().iter().find(|r| r["code"] == "1122");
    assert_eq!(row0.expect("2025 段应有行")["closing"], "100.0000");
    let t1 = query(&c, &json!({"view": "parties", "cutoffDate": "2026-12-31", "resultId": id})).unwrap();
    assert_eq!(t1["trial"], json!(false));
    let ok1 = t1["total"] == 0
        || t1["rows"].as_array().unwrap().iter().all(|r| r["closing"] == "0.0000");
    assert!(ok1, "2026 段余额应为 0：{t1}");
    let err = query(&c, &json!({"view": "parties", "resultId": id})).unwrap_err();
    assert!(err.to_string().contains("截止日"), "{err}");
    let err = query(&c, &json!({"view": "parties", "cutoffDate": "2027-06-30", "resultId": id})).unwrap_err();
    assert!(
        err.to_string().contains("未计算") || err.to_string().contains("不能用其他日期替代"),
        "{err}"
    );
}

/// 发布复核：发布前输入或原账变化必须拒绝；启动时结果编号不符拒绝；成功后编号更新。
#[test]
fn 发布复核与并发拒绝() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,辛\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let a = json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"});
    // 先发布一次，取得基准编号。
    let x1 = publish(&mut c, &a).unwrap();
    let id1 = x1["resultId"].as_str().unwrap().to_owned();
    // 输入变化（实际改变规则并清空结果）：晚到试算载荷不得写回。
    let out = calculate(&c, &a).unwrap();
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-06-30"})).unwrap();
    let err = publish_calculated(&mut c, &a, &out).unwrap_err();
    assert!(err.to_string().contains("输入已变化"), "{err}");
    // 原账变化（新导入历史未清理）：试算载荷不得写回。
    let out = calculate(&c, &a).unwrap();
    c.execute("INSERT INTO history(summary) VALUES('模拟再导入')", []).unwrap();
    let err = publish_calculated(&mut c, &a, &out).unwrap_err();
    assert!(err.to_string().contains("原账已变化"), "{err}");
    // 启动时结果编号已被后来的提交替换：拒绝覆盖。
    let x2 = publish(&mut c, &a).unwrap();
    let id2 = x2["resultId"].as_str().unwrap().to_owned();
    assert_ne!(id1, id2, "重算应有新编号");
    let out = calculate(&c, &a).unwrap();
    let err = publish_calculated(&mut c, &json!({"resultId": id1}), &out).unwrap_err();
    assert!(err.to_string().contains("更新的账龄结果"), "{err}");
    // 基准编号一致时成功提交。
    let out = calculate(&c, &a).unwrap();
    let x = publish_calculated(&mut c, &json!({"resultId": id2}), &out).unwrap();
    assert_eq!(x["saved"], json!(true));
    assert_ne!(x["resultId"].as_str().unwrap(), id2);
    // 请求字段与载荷不一致时拒绝。
    let out = calculate(&c, &a).unwrap();
    let err = publish_calculated(&mut c, &json!({"startDate": "2026-02-01", "cutoffDate": "2026-12-31"}), &out).unwrap_err();
    assert!(err.to_string().contains("不一致"), "{err}");
}

/// 保存设置：部分字段合并、期初行借/贷与元字符串换算、无效整体不改（原子无效不改）。
#[test]
fn 设置部分字段与期初换算() {
    let mut c = fresh();
    save(&mut c, vec![
        aux(concat!(
            "202601,1122,应收账款,己,100,,,100\n",
            "202601,2202,应付账款,庚,-30,,,-30"
        )),
        journal(concat!(
            "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,己\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
        )),
    ]);
    publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    // 只改日期：分档与票据开关沿用已存设置，结果清空。
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "not_calculated");
    assert_eq!(st["limitsDays"], json!(buckets::DEFAULT_LIMITS));
    // 只改分档：日期沿用已存设置。
    save_settings(&c, &json!({"save": true, "limitsDays": [100, 200, 300], "includeBills": true})).unwrap();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "not_calculated");
    assert_eq!(st["limitsDays"], json!([100, 200, 300]));
    assert_eq!(st["includeBills"], json!(true));
    assert_eq!(st["startDate"], json!("2026-01-01"), "日期沿用已存设置");
    // save=false 只校验不落库。
    let ok = save_settings(&c, &json!({"save": false, "limitsDays": [50, 100]})).unwrap();
    assert_eq!(ok["validated"], json!(true));
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["limitsDays"], json!([100, 200, 300]), "校验不得改变设置");
    // 期初行：借/贷方向与元字符串换算为分配，写入后清空结果。
    save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "己", "dir": "借", "balance": "100.0000", "bands": ["60.0000", "40.0000", "0.0000", "0.0000"]},
        {"code": "2202", "party": "庚", "dir": "贷", "balance": "30.0000", "bands": ["30.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap();
    let allocs = input::allocations_raw(&c).unwrap().0;
    assert_eq!(allocs.len(), 2);
    let a0 = allocs.iter().find(|a| a.code == "1122").unwrap();
    assert_eq!(a0.direction, "debit");
    assert_eq!(a0.buckets, vec![600000, 400000, 0, 0]);
    let a1 = allocs.iter().find(|a| a.code == "2202").unwrap();
    assert_eq!(a1.direction, "credit");
    assert_eq!(a1.buckets, vec![300000, 0, 0, 0]);
    // 无效期初：档合计与余额不符 → 整体不生效，原分配原设置原样保留。
    let err = save_settings(&c, &json!({"save": true, "limitsDays": [400, 800], "opening": [
        {"code": "1122", "party": "己", "dir": "借", "balance": "100.0000", "bands": ["50.0000", "0.0000", "0.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("不符"), "{err}");
    let allocs = input::allocations_raw(&c).unwrap().0;
    assert_eq!(allocs[0].buckets, vec![600000, 400000, 0, 0], "无效保存不得改动原分配");
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["limitsDays"], json!([100, 200, 300]), "无效保存不得改动原设置");
    // 档列数不符同样整体拒绝，不能先改规则再让计算失败。
    let err = save_settings(&c, &json!({"save": true, "limitsDays": [400, 800], "opening": [
        {"code": "1122", "party": "己", "dir": "借", "balance": "100.0000", "bands": ["60.0000", "40.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("分档列数"), "{err}");
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["limitsDays"], json!([100, 200, 300]));
    // 无效方向同样整体不改。
    let err = save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "己", "dir": "多", "bands": ["1.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("方向"), "{err}");
    assert_eq!(input::allocations_raw(&c).unwrap().0[0].buckets, vec![600000, 400000, 0, 0]);
    // 再导入原账：结果清空，人工期初分配保留。
    save(&mut c, vec![journal(concat!(
        "202602,2026-02-10,记,4,1001,银行存款,收款,30,,\n",
        "202602,2026-02-10,记,4,1122,应收账款,回款,,30,己"
    ))]);
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 2, "导入不抹人工分配");
}

/// 核实判断：从待核实候选还原证据，改判后从核实记录回看；候选不存在时拒绝。
#[test]
fn 核实判断候选还原与改判() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,50,,戊\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,50,\n",
        "202601,2026-01-20,记,2,1121,应收票据,收银行承兑,50,,戊\n",
        "202601,2026-01-20,记,2,1122,应收账款,收银行承兑,,50,戊"
    ))]);
    let x = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true})).unwrap();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["preview"], json!(true), "银行承兑须待确认");
    assert_eq!(st["pendingCount"], 1);
    assert_eq!(st["exportable"], json!(false));
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let pending = rv["pending"].as_array().unwrap();
    assert_eq!(pending.len(), 1);
    let pid = pending[0]["id"].as_str().unwrap().to_owned();
    assert!(pid.starts_with("票据:"), "{pid}");
    assert_eq!(pending[0]["amount"], "50.0000");
    // 只传 id、决定与依据：证据从候选还原；显式金额（元字符串）覆盖。
    save_review(&c, &json!({"id": pid, "decision": "承接原款", "basis": "已核实原债权终止确认", "amount": "50.0000"})).unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["pendingCount"], 0);
    assert_eq!(rv["pendingAmount"], json!("0.0000"));
    let recs = rv["records"].as_array().unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0]["decision"], "承接原款");
    assert_eq!(recs[0]["status"], "有效");
    assert!(!recs[0]["time"].as_str().unwrap_or("").is_empty());
    // 改判：按新款计龄，留痕可回看。
    save_review(&c, &json!({"id": pid, "decision": "按新款计龄", "basis": "终止确认附件"})).unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let recs = rv["records"].as_array().unwrap();
    assert_eq!(recs.len(), 2);
    assert_eq!(recs[0]["status"], "已改判");
    assert_eq!(recs[1]["status"], "有效");
    assert_eq!(recs[1]["decision"], "按新款计龄");
    // 判断保存清空结果，重新发布后编号不同且候选消除。
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    let x2 = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true})).unwrap();
    assert_ne!(x2["resultId"].as_str().unwrap(), x["resultId"].as_str().unwrap());
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["preview"], json!(false), "改判后不再候选");
    // 候选不存在：不能直接登记判断。
    let err = save_review(&c, &json!({"id": "往来:不存在", "decision": "承接原款", "basis": "凭空"})).unwrap_err();
    assert!(err.to_string().contains("不存在"), "{err}");
    // 承接判断必须填写依据。
    let err = save_review(&c, &json!({"id": pid, "decision": "承接原款"})).unwrap_err();
    assert!(err.to_string().contains("依据"), "{err}");
}

/// 期初视图：当前起算日的分户与已存分配可在尚未计算时取。
#[test]
fn 期初视图与分配联动() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202601,1122,应收账款,己,60,, ,60".replace(" ", "").as_str()),
        journal(concat!(
            "202601,2026-01-10,记,1,1122,应收账款,赊销,40,,己\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,40,"
        )),
    ]);
    // 尚未计算即可取期初。
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    assert_eq!(o["startDate"], json!("2026-01-01"));
    let rows = o["rows"].as_array().unwrap();
    assert!(!rows.is_empty());
    let row = rows.iter().find(|r| r["code"] == "1122" && r["party"] == "己").unwrap();
    assert_eq!(row["balance"], "60.0000");
    assert_eq!(row["dir"], "借");
    // 期初视图与 Excel/计算共用完整分档清单：默认行即按当前六档给出全额第一档，
    // 来源明确标“默认起算”，不能只给一列让导入/计算各自补齐。
    assert_eq!(
        row["bands"],
        json!(["60.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"])
    );
    assert_eq!(row["defaultBands"], row["bands"]);
    assert_eq!(row["saved"], json!(false));
    assert_eq!(row["source"], "默认起算");
    // 保存期初分配后回填分档与来源（列数须与当前六档规则一致）。
    save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "己", "dir": "借", "balance": "60.0000", "bands": ["40.0000", "20.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap();
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = o["rows"].as_array().unwrap().iter().find(|r| r["code"] == "1122").unwrap();
    assert_eq!(row["bands"], json!(["40.0000", "20.0000", "0.0000", "0.0000", "0.0000", "0.0000"]));
    assert_eq!(row["source"], "手工");
    // 指定档参与计算（含期初余额 60 与本期发生 40）。
    let x = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "己").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 100_0000);
}

/// 未建表清空不失败：未使用账龄的账套不建表，导入共用提交点可安全调用。
#[test]
fn 未建表清空不失败() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1001,银行存款,收款,100,,\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='analysis_results')", [], |r| r.get(0)).unwrap();
    assert!(!exists, "未使用账龄不应建表");
    clear(&c).unwrap();
    let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='analysis_results')", [], |r| r.get(0)).unwrap();
    assert!(!exists, "清空不得为未使用账龄的账套建表");
}

/// 发布保存与导入清空：判断保存清结果、导入清结果但人工判断保留、其他类别不受影响。
#[test]
fn 发布保存与导入清空() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,50,,戊\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,50,\n",
        "202601,2026-01-20,记,2,1121,应收票据,收银行承兑,50,,戊\n",
        "202601,2026-01-20,记,2,1122,应收账款,收银行承兑,,50,戊"
    ))]);
    let x = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true})).unwrap();
    assert_eq!(x["saved"], json!(true));
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    let id1 = st["resultId"].as_str().unwrap().to_owned();
    // 从候选保存判断（同一事务清空当前结果并递增修订）。
    let pid = query(&c, &json!({"view": "reviews"})).unwrap()["pending"][0]["id"].as_str().unwrap().to_owned();
    save_review(&c, &json!({"id": pid, "decision": "承接原款", "basis": "已核实", "amount": "50.0000"})).unwrap();
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    // 重算编号不同。
    let x2 = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true})).unwrap();
    assert_ne!(x2["resultId"].as_str().unwrap(), id1);
    // 再次导入原账：账龄清空，人工输入保留。
    save(&mut c, vec![journal(concat!(
        "202602,2026-02-10,记,4,1001,银行存款,收款,30,,\n",
        "202602,2026-02-10,记,4,1122,应收账款,回款,,30,戊"
    ))]);
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["records"].as_array().unwrap().len(), 1, "导入后人工判断保留");
    // 清算结果不影响其他类别。
    c.execute_batch("CREATE TABLE IF NOT EXISTS analysis_results(kind TEXT,request TEXT,until INTEGER,history INTEGER,basis TEXT,data BLOB,PRIMARY KEY(kind,request))").unwrap();
    c.execute("INSERT INTO analysis_results VALUES('班福','k',202601,1,'b',x'00')", []).unwrap();
    clear(&c).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM analysis_results WHERE kind='班福'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

/// 多户发布：几百户的保存、状态与读取一致性。
#[test]
fn 多户发布与状态行数() {
    let mut c = fresh();
    let mut rows = String::new();
    for i in 0..600 {
        let unit = format!("户{i:03}");
        rows.push_str(&format!("202601,2026-01-10,记,{i},1122,应收账款,赊销,100,,{unit}\n"));
        rows.push_str(&format!("202601,2026-01-10,记,{i},6001,主营业务收入,销售,,100,\n"));
    }
    save(&mut c, vec![journal(rows.trim_end())]);
    let x = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    assert_eq!(x["saved"], json!(true));
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["rows"], 600);
    let t = query(&c, &json!({"view": "parties", "index": 0})).unwrap();
    assert_eq!(t["total"], 600);
    assert!(t["rows"].as_array().unwrap().len() <= 512, "单页不超过 512 行");
    // 读取回整：600 户完整并回。
    let back = store::read(&c).unwrap();
    assert_eq!(back.results.len(), 600);
}

/// 保存读核对 resultId：错误编号拒绝，导入清空后旧编号拒绝。
#[test]
fn saved旧编号拒绝() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,辛\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let rid = query(&c, &json!({"view": "status"})).unwrap()["resultId"].as_str().unwrap().to_owned();
    // 当前编号可以查询。
    let t = query(&c, &json!({"view": "parties", "resultId": rid})).unwrap();
    assert_eq!(t["total"], 1);
    // 错误编号拒绝。
    let err = query(&c, &json!({"view": "parties", "resultId": "2026-01-01:2026-12-31:1:deadbeef"})).unwrap_err();
    assert!(err.to_string().contains("不符") || err.to_string().contains("失效"), "{err}");
    // 再次导入（原账变化）后旧编号拒绝。
    save(&mut c, vec![journal(concat!(
        "202602,2026-02-10,记,4,1001,银行存款,收款,10,,\n",
        "202602,2026-02-10,记,4,1122,应收账款,回款,,10,辛"
    ))]);
    let err = query(&c, &json!({"view": "parties", "resultId": rid})).unwrap_err();
    assert!(err.to_string().contains("尚未计算") || err.to_string().contains("失效"), "{err}");
}

/// 期初指定档经天数顺延：与 Python 原算法实测一致（同日 60→第 0 档、40 扣 30 剩 10 在
/// 第 1 档；提前 14 天起算则 60 顺延到第 1 档、40 顺延到第 2 档，剩余 10 在第 2 档）。
/// 默认起算 0 天则不论经过 14 天都在第一档；换起算日同额分档登记新条件。
#[test]
fn 期初指定档经天数顺延() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202601,1122,应收账款,甲,100,,,100"),
        journal(concat!(
            "202601,2026-01-15,记,2,1001,银行存款,当天收回,30,,\n",
            "202601,2026-01-15,记,2,1122,应收账款,当天收回,,30,甲"
        )),
    ]);
    let bands = json!(["60.0000", "40.0000", "0.0000", "0.0000", "0.0000", "0.0000"]);
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-15", "cutoffDate": "2026-01-15",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000", "bands": bands}]}))
    .unwrap();
    let x = calculate(&c, &json!({"startDate": "2026-01-15", "cutoffDate": "2026-01-15"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 700_000);
    assert_eq!(r["buckets"], json!([600_000, 100_000, 0, 0, 0, 0]));
    let es = r["entries"].as_array().unwrap();
    assert_eq!(es.len(), 2, "{es:?}");
    assert_eq!(
        (es[0]["amount"].as_i64().unwrap(), es[0]["days"].as_i64().unwrap(), es[0]["bucket"].as_i64().unwrap()),
        (100_000, 730, 1)
    );
    assert_eq!(
        (es[1]["amount"].as_i64().unwrap(), es[1]["days"].as_i64().unwrap(), es[1]["bucket"].as_i64().unwrap()),
        (600_000, 365, 0)
    );
    // 起算日提前到 01-01（经过 14 天）：指定档整体顺延，跨档归较老档。
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-15",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000", "bands": bands}]}))
    .unwrap();
    assert_eq!(allocation_check(&c).unwrap().0.len(), 1);
    {
        let (raw, metas) = input::allocations_raw(&c).unwrap();
        assert!(
            raw.iter()
                .zip(&metas)
                .any(|(a, m)| a.unit == "甲" && m.start_date == "2026-01-01"),
            "新条件分配应登记为 2026-01-01"
        );
        assert!(
            raw.iter()
                .zip(&metas)
                .any(|(a, m)| a.unit == "甲" && m.start_date == "2026-01-15"),
            "已登记的旧条件分配保留，切回原条件可复用"
        );
    }
    let y = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-15"})).unwrap();
    let r = y["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 700_000);
    assert_eq!(r["buckets"], json!([0, 600_000, 100_000, 0, 0, 0]));
    let es = r["entries"].as_array().unwrap();
    assert_eq!(
        (es[0]["amount"].as_i64().unwrap(), es[0]["days"].as_i64().unwrap(), es[0]["bucket"].as_i64().unwrap()),
        (100_000, 744, 2)
    );
    assert_eq!(
        (es[1]["amount"].as_i64().unwrap(), es[1]["days"].as_i64().unwrap(), es[1]["bucket"].as_i64().unwrap()),
        (600_000, 379, 1)
    );
    // 上一版页面提交整行默认档（来源默认起算、全额第一档）：不落指定档并恢复默认 0 天。
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-15",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000", "source": "默认起算",
            "bands": ["100.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}]}))
    .unwrap();
    // 当前条件恢复为默认：当前条件不套用分配；旧条件分配保留但同样未套用并说明原因。
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty(), "恢复默认后当前条件不应套用旧分档：{notes:?}");
    assert!(notes.iter().any(|n| n.contains("未套用")), "{notes:?}");
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    assert!(
        o["warnings"]
            .as_array()
            .is_some_and(|w| w.iter().any(|x| x.as_str().unwrap_or("").contains("未套用"))),
        "期初视图应显示未套用原因：{}",
        o["warnings"]
    );
    let d = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-15"})).unwrap();
    let r = d["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["buckets"], json!([700_000, 0, 0, 0, 0, 0]));
    let es = r["entries"].as_array().unwrap();
    assert_eq!(
        (es[0]["amount"].as_i64().unwrap(), es[0]["days"].as_i64().unwrap(), es[0]["bucket"].as_i64().unwrap()),
        (700_000, 14, 0)
    );
    let same = calculate(&c, &json!({"startDate": "2026-01-15", "cutoffDate": "2026-01-15"})).unwrap();
    let r = same["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["buckets"], json!([700_000, 0, 0, 0, 0, 0]));
    let es = r["entries"].as_array().unwrap();
    assert_eq!(
        (es[0]["amount"].as_i64().unwrap(), es[0]["days"].as_i64().unwrap(), es[0]["bucket"].as_i64().unwrap()),
        (700_000, 0, 0)
    );
}

/// 期初视图同户多末级合并一行并保留 leaves；分配可按归集父码或原末级码保存，
/// 同一归集户重复（父码＋末级码）拒绝，方向不符拒绝且不改动原设置与分配。
#[test]
fn 期初同户多末级与分配保存() {
    let mut c = fresh();
    save(&mut c, vec![aux(concat!(
        "202601,112201,应收账款—A,甲,60,,,60\n",
        "202601,112202,应收账款—B,甲,40,,,40\n",
        "202601,1122,应收账款,乙,20,,,20"
    ))]);
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let rows = o["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let jia = rows.iter().find(|r| r["party"] == "甲").unwrap();
    assert_eq!(jia["code"], "1122");
    assert_eq!(jia["balance"], "100.0000");
    assert_eq!(jia["dir"], "借");
    let leaves = jia["leaves"].as_array().unwrap();
    assert_eq!(leaves.len(), 2);
    assert_eq!(leaves[0]["code"], "112201");
    assert_eq!(leaves[0]["balance"], "60.0000");
    assert_eq!(leaves[1]["code"], "112202");
    assert_eq!(leaves[1]["balance"], "40.0000");
    let yi = rows.iter().find(|r| r["party"] == "乙").unwrap();
    assert_eq!(yi["balance"], "20.0000");
    assert_eq!(yi["defaultBands"].as_array().unwrap().len(), 6);
    // 同一归集户父码与末级码同时提交：按归集科目识别重复并拒绝。
    let before_rev = revision(&c).unwrap();
    let err = save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000",
         "bands": ["50.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
        {"code": "112201", "party": "甲", "dir": "借", "balance": "100.0000",
         "bands": ["50.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("重复"), "{err}");
    assert_eq!(revision(&c).unwrap(), before_rev);
    assert!(input::allocations_raw(&c).unwrap().0.is_empty());
    // 按父级归集码保存：默认乙不落分配，甲手工分档生效。
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000",
            "bands": ["50.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}]}))
    .unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 1);
    assert_eq!(raw[0].code, "1122");
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let rows = o["rows"].as_array().unwrap();
    let jia = rows.iter().find(|r| r["party"] == "甲").unwrap();
    assert_eq!(jia["saved"], json!(true));
    assert_eq!(jia["source"], "手工");
    assert_eq!(jia["bands"], json!(["50.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]));
    let yi = rows.iter().find(|r| r["party"] == "乙").unwrap();
    assert_eq!(yi["saved"], json!(false));
    assert_eq!(yi["source"], "默认起算");
    // 按原末级码保存：归一到同一归集户，覆盖而非新增第二行。
    save_settings(&c, &json!({"save": true, "opening": [
        {"code": "112201", "party": "甲", "dir": "借", "balance": "100.0000",
         "bands": ["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 1, "同户末级码分配覆盖原父码分配");
    assert_eq!(raw[0].code, "112201");
    assert_eq!(raw[0].buckets, vec![400_000, 600_000, 0, 0, 0, 0]);
    assert_eq!(allocation_check(&c).unwrap().0.len(), 1);
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let jia = o["rows"].as_array().unwrap().iter().find(|r| r["party"] == "甲").cloned().unwrap();
    assert_eq!(jia["saved"], json!(true));
    assert_eq!(jia["bands"], json!(["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]));
    // 方向不符：拒绝且原设置与分配不变。
    let rev = revision(&c).unwrap();
    let err = save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "甲", "dir": "贷", "balance": "100.0000",
         "bands": ["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("方向"), "{err}");
    assert_eq!(revision(&c).unwrap(), rev);
    assert_eq!(input::allocations_raw(&c).unwrap().0[0].code, "112201");
}

/// 四种方向（应收借余、应收贷余反向、应付贷余、应付借余反向）经期初视图、保存核对、
/// 指定多档与对抵前原账勾稽全程一致；贷余反向指定档顺延档位与 Python 原算法实测一致。
#[test]
fn 四种方向与反向指定档及对抵前勾稽() {
    let mut c = fresh();
    save(&mut c, vec![aux(concat!(
        "202601,1122,应收账款,甲,50,,,50\n",
        "202601,1122,应收账款,乙,-20,,,-20\n",
        "202601,2202,应付账款,丙,-100,,,-100\n",
        "202601,2202,应付账款,丁,10,,,10"
    ))]);
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let rows = o["rows"].as_array().unwrap();
    let row = |unit: &str| rows.iter().find(|r| r["party"] == unit).cloned().unwrap();
    assert_eq!((row("甲")["dir"].clone(), row("甲")["balance"].clone()), (json!("借"), json!("50.0000")));
    assert_eq!((row("乙")["dir"].clone(), row("乙")["balance"].clone()), (json!("贷"), json!("20.0000")));
    assert_eq!((row("丙")["dir"].clone(), row("丙")["balance"].clone()), (json!("贷"), json!("100.0000")));
    assert_eq!((row("丁")["dir"].clone(), row("丁")["balance"].clone()), (json!("借"), json!("10.0000")));
    save_settings(&c, &json!({
        "save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31",
        "opening": [
            {"code": "1122", "party": "甲", "dir": "借", "balance": "50.0000",
             "bands": ["20.0000", "30.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
            {"code": "1122", "party": "乙", "dir": "贷", "balance": "20.0000",
             "bands": ["12.0000", "8.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
            {"code": "2202", "party": "丙", "dir": "贷", "balance": "100.0000",
             "bands": ["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
            {"code": "2202", "party": "丁", "dir": "借", "balance": "10.0000",
             "bands": ["4.0000", "6.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
        ]
    }))
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 4, "{notes:?}");
    assert!(notes.is_empty(), "{notes:?}");
    // 反向户方向填反必须拒绝且不改动已有四行分配。
    let rev = revision(&c).unwrap();
    let err = save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "乙", "dir": "借", "balance": "20.0000",
         "bands": ["12.0000", "8.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("方向"), "{err}");
    assert_eq!(revision(&c).unwrap(), rev);
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 4);
    let x = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    let results = x["results"].as_array().unwrap();
    let find = |code: &str, unit: &str| {
        results
            .iter()
            .find(|r| r["code"] == code && r["unit"] == unit)
            .unwrap_or_else(|| panic!("缺少 {code} {unit}：{results:?}"))
            .clone()
    };
    // 应收借余指定档 [20,30] 顺延 30 天 → 第 1、2 档。
    let jia = find("1122", "甲");
    assert_eq!(jia["closing"].as_i64().unwrap(), 500_000);
    assert_eq!(jia["buckets"], json!([0, 200_000, 300_000, 0, 0, 0]));
    // 应收贷余 20 反向重分类到预收账款：指定档 [12,8] 顺延 30 天后按天落第 1、2 档
    // （与 Python 原算法“反向贷余指定档顺延30天”实测 bucket_totals [0,12,8,0,0,0] 一致）。
    let yi = find("2203", "乙");
    assert_eq!(yi["name"], "预收账款");
    assert_eq!(yi["closing"].as_i64().unwrap(), 200_000);
    assert_eq!(yi["buckets"], json!([0, 120_000, 80_000, 0, 0, 0]));
    // 应付贷余 100 指定档 [40,60] 顺延 30 天 → 第 1、2 档。
    let bing = find("2202", "丙");
    assert_eq!(bing["closing"].as_i64().unwrap(), 1_000_000);
    assert_eq!(bing["buckets"], json!([0, 400_000, 600_000, 0, 0, 0]));
    // 应付借余 10 反向重分类到预付账款：指定档 [4,6] 顺延 30 天 → 第 1、2 档。
    let ding = find("1123", "丁");
    assert_eq!(ding["name"], "预付账款");
    assert_eq!(ding["closing"].as_i64().unwrap(), 100_000);
    assert_eq!(ding["buckets"], json!([0, 40_000, 60_000, 0, 0, 0]));
    // 对抵前原账逐户核对：反向余额保持原账真实借/贷符号，不因重分类改变勾稽。
    let accounts = x["reconcile"]["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 4);
    assert!(accounts.iter().all(|a| a["ok"] == json!(true)), "{accounts:?}");
    let acct = |code: &str, unit: &str| {
        accounts
            .iter()
            .find(|a| a["code"] == code && a["unit"] == unit)
            .unwrap_or_else(|| panic!("勾稽缺少 {code} {unit}"))
            .clone()
    };
    assert_eq!(acct("1122", "乙")["dir"], "借");
    assert_eq!(acct("1122", "乙")["closing"], "-20.0000");
    assert_eq!(acct("2202", "丁")["dir"], "贷");
    assert_eq!(acct("2202", "丁")["closing"], "-10.0000");
    assert!(x["reconcile"]["partyCutoff"].as_array().unwrap().is_empty(), "{}", x["reconcile"]);
    let reclass = x["reclass"].as_array().unwrap();
    assert_eq!(reclass.len(), 2, "{reclass:?}");
}

/// 期初保存：仅变动项、未手动默认行不变、显式选第一档按区间、恢复默认、相同保存不失效、
/// 旧条件与跨日/不平/重复拒绝并复核真实账面、Excel 整表导入覆盖并保留来源。
#[test]
fn 期初保存仅变动项默认恢复与整表导入() {
    let mut c = fresh();
    save(&mut c, vec![
        aux(concat!(
            "202601,1122,应收账款,甲,100,,20,80\n",
            "202601,1122,应收账款,乙,60,,,60\n",
            "202601,2202,应付账款,丙,-30,,,-30"
        )),
        journal(concat!(
            "202601,2026-01-15,记,1,1001,银行存款,收款,20,,\n",
            "202601,2026-01-15,记,1,1122,应收账款,收款,,20,甲"
        )),
    ]);
    // 1. 只保存甲一项手工分档。
    save_settings(&c, &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000", "source": "手工",
            "bands": ["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}]}))
    .unwrap();
    let rev1 = revision(&c).unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 1);
    assert_eq!((raw[0].code.as_str(), raw[0].unit.as_str()), ("1122", "甲"));
    // 2. 上一版页面提交全部行：甲已手工原样带回，乙/丙为默认整行（来源默认起算），
    //    不得把默认行存成指定档，也不得改动甲或递增修订号。
    let legacy = json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31",
        "limitsDays": buckets::DEFAULT_LIMITS, "includeBills": false, "opening": [
            {"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000", "source": "手工",
             "bands": ["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
            {"code": "1122", "party": "乙", "dir": "借", "balance": "60.0000", "source": "默认起算",
             "bands": ["60.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
            {"code": "2202", "party": "丙", "dir": "贷", "balance": "30.0000", "source": "默认起算",
             "bands": ["30.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
        ]});
    save_settings(&c, &legacy).unwrap();
    assert_eq!(revision(&c).unwrap(), rev1, "未手动默认整行不改动分配与修订号");
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 1);
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row_of = |unit: &str| {
        o["rows"].as_array().unwrap().iter().find(|r| r["party"] == unit).cloned().unwrap()
    };
    assert_eq!(row_of("乙")["source"], "默认起算");
    assert_eq!(row_of("乙")["saved"], json!(false));
    assert_eq!(row_of("乙")["bands"], json!(["60.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]));
    // 3. 仅提交变动的丙：新界面显式标记（即使全额选第一档、来源显示默认）仍按指定档保存，
    //    甲保持不变。
    let save_bing = json!({"save": true, "opening": [
        {"code": "2202", "party": "丙", "dir": "贷", "balance": "30.0000", "source": "默认起算",
         "explicit": true, "bands": ["30.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]});
    save_settings(&c, &save_bing).unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 2, "只动丙，保留甲");
    let bing = raw.iter().find(|a| a.unit == "丙").unwrap();
    assert_eq!(bing.source, "手工");
    assert_eq!(bing.buckets, vec![300_000, 0, 0, 0, 0, 0]);
    assert_eq!(raw.iter().find(|a| a.unit == "甲").unwrap().buckets, vec![400_000, 600_000, 0, 0, 0, 0]);
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let bing_row = o["rows"].as_array().unwrap().iter().find(|r| r["party"] == "丙").cloned().unwrap();
    assert_eq!(bing_row["saved"], json!(true));
    assert_eq!(bing_row["source"], "手工");
    assert_eq!(bing_row["bands"], json!(["30.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]));
    // 4. 发布结果：甲手工 [40,60] 与丙显式第一档均按经过 30 天顺延；乙默认 0 天留在第一档。
    let calc = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    let results = calc["results"].as_array().unwrap();
    let x = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    let id1 = x["resultId"].as_str().unwrap().to_owned();
    let find = |unit: &str| results.iter().find(|r| r["unit"] == unit).unwrap().clone();
    let jia = find("甲");
    assert_eq!(jia["closing"].as_i64().unwrap(), 800_000);
    assert_eq!(jia["buckets"], json!([0, 400_000, 400_000, 0, 0, 0]));
    let yi = find("乙");
    assert_eq!(yi["closing"].as_i64().unwrap(), 600_000);
    assert_eq!(yi["buckets"], json!([600_000, 0, 0, 0, 0, 0]), "默认起算不变");
    let es = yi["entries"].as_array().unwrap();
    assert_eq!(
        (es[0]["amount"].as_i64().unwrap(), es[0]["days"].as_i64().unwrap(), es[0]["bucket"].as_i64().unwrap()),
        (600_000, 30, 0)
    );
    let bing = find("丙");
    assert_eq!(bing["closing"].as_i64().unwrap(), 300_000);
    assert_eq!(bing["buckets"], json!([0, 300_000, 0, 0, 0, 0]), "显式选第一档按区间顺延到第 2 档");
    let es = bing["entries"].as_array().unwrap();
    assert_eq!(
        (es[0]["amount"].as_i64().unwrap(), es[0]["days"].as_i64().unwrap(), es[0]["bucket"].as_i64().unwrap()),
        (300_000, 395, 1)
    );
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "ready");
    // 5. 保存相同内容：不递增修订号、不清结果，原结果编号仍有效。
    let rev2 = revision(&c).unwrap();
    save_settings(&c, &save_bing).unwrap();
    assert_eq!(revision(&c).unwrap(), rev2, "相同保存不失效");
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["resultId"], json!(id1));
    // 6. 恢复默认：各档清零（余额仍填 30）即移除丙的指定档，丙回到默认 0 天第一档。
    save_settings(&c, &json!({"save": true, "opening": [
        {"code": "2202", "party": "丙", "dir": "贷", "balance": "30.0000",
         "bands": ["0.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 1, "恢复默认移除丙的旧分配，甲保留");
    assert_eq!(raw[0].unit, "甲");
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let bing_row = o["rows"].as_array().unwrap().iter().find(|r| r["party"] == "丙").cloned().unwrap();
    assert_eq!(bing_row["source"], "默认起算");
    assert_eq!(bing_row["saved"], json!(false));
    let y = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"})).unwrap();
    let bing = y["results"].as_array().unwrap().iter().find(|r| r["unit"] == "丙").unwrap();
    assert_eq!(bing["buckets"], json!([300_000, 0, 0, 0, 0, 0]), "恢复默认后回到第一档");
    // 7. 换起算日：旧条件分配不沿用；跨日填旧分档必须复核真实账面并拒绝。
    save_settings(&c, &json!({"save": true, "startDate": "2026-02-01", "cutoffDate": "2026-02-28"})).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|n| n.contains("起算日")), "{notes:?}");
    let rev3 = revision(&c).unwrap();
    let err = save_settings(&c, &json!({"save": true, "startDate": "2026-02-01", "cutoffDate": "2026-02-28",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000",
            "bands": ["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}]})).unwrap_err();
    assert!(err.to_string().contains("不符"), "{err}");
    assert_eq!(revision(&c).unwrap(), rev3);
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 1);
    assert_eq!(allocation_check(&c).unwrap().0.len(), 0);
    // 按新起算日真实余额 80 重新登记新条件。
    save_settings(&c, &json!({"save": true, "startDate": "2026-02-01", "cutoffDate": "2026-02-28",
        "opening": [{"code": "1122", "party": "甲", "dir": "借", "balance": "80.0000",
            "bands": ["30.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}]})).unwrap();
    let (raw, metas) = input::allocations_raw(&c).unwrap();
    let cur: Vec<_> = raw
        .iter()
        .zip(&metas)
        .filter(|(_, m)| m.start_date == "2026-02-01")
        .collect();
    assert_eq!(cur.len(), 1, "当前起算日仅一条分配");
    assert_eq!(cur[0].0.buckets, vec![300_000, 500_000, 0, 0, 0, 0]);
    assert!(
        raw.len() > 1,
        "旧起算日/旧档位的分配保留在表中，切回原条件可复用"
    );
    assert_eq!(allocation_check(&c).unwrap().0.len(), 1);
    // 重复行与方向不符整体拒绝。
    let rev4 = revision(&c).unwrap();
    let dup = json!({"save": true, "opening": [
        {"code": "1122", "party": "甲", "dir": "借", "balance": "80.0000",
         "bands": ["30.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
        {"code": "1122", "party": "甲", "dir": "借", "balance": "80.0000",
         "bands": ["30.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]});
    let err = save_settings(&c, &dup).unwrap_err();
    assert!(err.to_string().contains("重复"), "{err}");
    let err = save_settings(&c, &json!({"save": true, "opening": [
        {"code": "1122", "party": "甲", "dir": "贷", "balance": "80.0000",
         "bands": ["30.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]})).unwrap_err();
    assert!(err.to_string().contains("方向"), "{err}");
    assert_eq!(revision(&c).unwrap(), rev4);
    let (raw4, metas4) = input::allocations_raw(&c).unwrap();
    let cur4 = raw4
        .iter()
        .zip(&metas4)
        .find(|(_, m)| m.start_date == "2026-02-01")
        .unwrap();
    assert_eq!(cur4.0.buckets, vec![300_000, 500_000, 0, 0, 0, 0]);
    // 8. Excel 整表导入：覆盖已有分配且逐行保留文件/工作表/行号来源。
    let imported = json!({"save": true, "startDate": "2026-02-01", "cutoffDate": "2026-02-28", "opening": [
        {"code": "1122", "party": "甲", "dir": "借", "balance": "80.0000", "source": "期初导入",
         "file": "期初.xlsx", "sheet": "期初表", "row": 2,
         "bands": ["30.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
        {"code": "1122", "party": "乙", "dir": "借", "balance": "60.0000", "source": "期初导入",
         "file": "期初.xlsx", "sheet": "期初表", "row": 3,
         "bands": ["60.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
        {"code": "2202", "party": "丙", "dir": "贷", "balance": "30.0000", "source": "期初导入",
         "file": "期初.xlsx", "sheet": "期初表", "row": 4,
         "bands": ["30.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]});
    save_settings(&c, &imported).unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 3, "整表覆盖后为三户");
    let bing = raw.iter().find(|a| a.unit == "丙").unwrap();
    assert_eq!(bing.source, "期初导入");
    assert_eq!((bing.file.as_str(), bing.sheet.as_str(), bing.row), ("期初.xlsx", "期初表", 4));
    let jia = raw.iter().find(|a| a.unit == "甲").unwrap();
    assert_eq!(jia.buckets, vec![300_000, 500_000, 0, 0, 0, 0]);
    assert_eq!((jia.file.as_str(), jia.row), ("期初.xlsx", 2));
    // 整表导入漏户：必须复核当前账面并拒绝，原整表分配与设置不变。
    let rev5 = revision(&c).unwrap();
    let missing = json!({"save": true, "opening": [
        {"code": "1122", "party": "甲", "dir": "借", "balance": "80.0000", "source": "期初导入",
         "file": "期初.xlsx", "sheet": "期初表", "row": 2,
         "bands": ["30.0000", "50.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
        {"code": "1122", "party": "乙", "dir": "借", "balance": "60.0000", "source": "期初导入",
         "file": "期初.xlsx", "sheet": "期初表", "row": 3,
         "bands": ["60.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}
    ]});
    let err = save_settings(&c, &missing).unwrap_err();
    assert!(err.to_string().contains("缺少科目 2202 单位 丙"), "{err}");
    assert_eq!(revision(&c).unwrap(), rev5);
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 3);
}

/// 期初显式选择与默认区分（后端接口）：未编辑默认行、显式第一档全额、touched 标记、
/// 明确恢复默认与全零档恢复均按契约处理；显式第一档按区间顺延而非默认 0 天。
#[test]
fn 期初显式第一档与默认及恢复区分() {
    let mut c = fresh();
    save(&mut c, vec![
        aux(concat!(
            "202501,1122,应收账款,甲,100,,,100\n",
            "202501,1122,应收账款,乙,100,,,100\n",
            "202601,1122,应收账款,甲,100,,,100\n",
            "202601,1122,应收账款,乙,100,,,100"
        )),
    ]);
    let req = |yi: serde_json::Value| -> serde_json::Value {
        json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2026-01-01", "opening": [
            {"code": "1122", "party": "甲", "dir": "借", "balance": "100.0000", "source": "默认起算",
             "bands": ["100.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]},
            yi
        ]})
    };
    // 显式第一档全额：与默认 0 天形状相同，但必须按指定区间顺延保存。
    save_settings(&c, &req(json!({"code": "1122", "party": "乙", "dir": "借", "balance": "100.0000",
        "source": "默认起算", "explicit": true,
        "bands": ["100.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}))).unwrap();
    let raw = input::allocations_raw(&c).unwrap().0;
    assert_eq!(raw.len(), 1, "只保存明确选择的乙，未编辑默认甲不落分配");
    assert_eq!((raw[0].unit.as_str(), raw[0].source.as_str()), ("乙", "手工"));
    assert_eq!(raw[0].buckets, vec![1_000_000, 0, 0, 0, 0, 0]);
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2026-01-01"})).unwrap();
    let results = x["results"].as_array().unwrap();
    let jia = results.iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(
        jia["buckets"],
        json!([1_000_000, 0, 0, 0, 0, 0]),
        "未编辑甲仍按默认 0 天，第 365 天在第 0 档"
    );
    let yi = results.iter().find(|r| r["unit"] == "乙").unwrap();
    assert_eq!(
        yi["buckets"],
        json!([0, 1_000_000, 0, 0, 0, 0]),
        "显式第一档顺延 365 天到第 1 档"
    );
    // touched=true（即使同时传 explicit=false）同样视为明确选择。
    save_settings(&c, &req(json!({"code": "1122", "party": "乙", "dir": "借", "balance": "100.0000",
        "source": "默认起算", "explicit": false, "touched": true,
        "bands": ["100.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}))).unwrap();
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 1);
    // 明确恢复默认：restore=true 即使档列仍是第一档全额也移除旧分配。
    save_settings(&c, &req(json!({"code": "1122", "party": "乙", "dir": "借", "balance": "100.0000",
        "source": "默认起算", "restore": true,
        "bands": ["100.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}))).unwrap();
    assert!(input::allocations_raw(&c).unwrap().0.is_empty(), "恢复默认移除指定档");
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = |unit: &str| {
        o["rows"].as_array().unwrap().iter().find(|r| r["party"] == unit).cloned().unwrap()
    };
    assert_eq!(row("乙")["saved"], json!(false));
    assert_eq!(row("乙")["source"], "默认起算");
    assert_eq!(row("乙")["defaultBands"], row("乙")["bands"]);
    let y = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2026-01-01"})).unwrap();
    let yi2 = y["results"].as_array().unwrap().iter().find(|r| r["unit"] == "乙").unwrap();
    assert_eq!(yi2["buckets"], json!([1_000_000, 0, 0, 0, 0, 0]), "恢复默认后回到 0 天第一档");
    // 显式选择后再全零档提交，也按恢复默认移除。
    save_settings(&c, &req(json!({"code": "1122", "party": "乙", "dir": "借", "balance": "100.0000",
        "source": "默认起算", "explicit": true,
        "bands": ["100.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}))).unwrap();
    assert_eq!(input::allocations_raw(&c).unwrap().0.len(), 1);
    save_settings(&c, &req(json!({"code": "1122", "party": "乙", "dir": "借", "balance": "100.0000",
        "source": "手工", "explicit": true,
        "bands": ["0.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}))).unwrap();
    assert!(input::allocations_raw(&c).unwrap().0.is_empty(), "全零档恢复默认");
}

/// 起算日齐全、截止日单独缺原账依据：属于本次纳入科目的缺口必须阻断正式结果；
/// 普通无辅助（只有科目控制数）按未填明细合成原户，不当作缺口。
#[test]
fn 截止日缺原账依据阻断正式结果而普通无辅助不误报() {
    // 1. 起算日 2025-01-01 有 1 月余额表与辅助余额，2、3 月无余额依据、无完整序时账：
    //    截止日 2025-03-31 缺可核实原账余额（gap=0，金额未知，不是差额为零）。
    let mut c = fresh();
    save(&mut c, vec![
        balance("202501,1122,应收账款,100,0,0,100"),
        aux("202501,1122,应收账款,甲,100,,,100"),
    ]);
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-03-31"})).unwrap();
    assert_eq!(x["preview"], json!(true), "{}", x["reconcile"]);
    assert_eq!(x["exportable"], json!(false));
    assert!(
        x["reconcile"]["startGaps"].as_array().unwrap().is_empty(),
        "起算日应齐全无缺口：{}",
        x["reconcile"]
    );
    let notes = x["reconcile"]["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|n| {
            let t = n.as_str().unwrap_or("");
            t.contains("截止日科目 1122") && t.contains("缺少可核实的原账余额依据")
        }),
        "截止日缺依据须写入勾稽说明：{notes:?}"
    );
    assert!(
        notes.iter().all(|n| !n.as_str().unwrap_or("").contains("起算日有")),
        "起算日不得虚报缺口：{notes:?}"
    );
    let saved = publish(&mut c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-03-31"})).unwrap();
    assert_eq!(saved["saved"], json!(true));
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["preview"], json!(true), "截止日缺原账依据必须为核查预览");
    assert_eq!(st["exportable"], json!(false));

    // 2. 普通无辅助：起算日与截止日都只有科目控制数，不当作缺口、可正式导出。
    let mut d = fresh();
    save(&mut d, vec![balance("202501,1122,应收账款,100,0,0,100")]);
    let ok = calculate(&d, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(ok["preview"], json!(false), "{}", ok["reconcile"]);
    assert_eq!(ok["exportable"], json!(true));
    assert!(
        ok["reconcile"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| !n.as_str().unwrap_or("").contains("1122")),
        "普通无辅助不得识别为原账缺口：{}",
        ok["reconcile"]
    );
}

/// 外部待核实（转户候选、票据待确认）须回挂到相关分户的剩余批次：
/// 每笔待核实只计一次，涉及的剩余批次带同一待核实标识且不重复。
#[test]
fn 外部待核实回挂剩余批次且金额不重复() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,60,甲\n",
        "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,60,,乙\n"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    assert_eq!(p.pending.len(), 1, "{:?}", p.pending);
    let id = p.pending[0].id.clone();
    assert_eq!(p.pending.iter().map(|x| x.amount).sum::<i64>(), 60_0000, "转户待核金额不得重复计");
    let mut marked = 0;
    for (code, unit, expect_amount) in [("1122", "甲", 40_0000), ("1221", "乙", 60_0000)] {
        let r = p.results.iter().find(|r| r.code == code && r.unit == unit).unwrap();
        assert_eq!(r.closing, expect_amount);
        for e in &r.entries {
            if e.continuity_pending.iter().any(|x| x == &id) {
                assert_eq!(
                    e.continuity_pending.iter().filter(|x| *x == &id).count(),
                    1,
                    "待核实标识不得重复登记"
                );
                marked += e.amount;
            }
        }
    }
    assert_eq!(marked, 100_0000, "转出方剩余 40 与转入方 60 均须回挂待核实");
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["pendingCount"], json!(1));
    assert_eq!(st["pendingAmount"], json!("60.0000"));

    let mut d = fresh();
    save(&mut d, vec![journal(concat!(
        "202501,2025-01-10,记,1,1122,应收账款,赊销,100,,戊\n",
        "202601,2026-01-20,记,2,1122,应收账款,银行承兑,,50,戊\n",
        "202601,2026-01-20,记,2,1121,应收票据,银行承兑,50,,戊\n"
    ))]);
    let b = json!({"startDate": "2025-01-01", "cutoffDate": "2026-01-31", "includeBills": true});
    publish(&mut d, &b).unwrap();
    let p = store::read(&d).unwrap();
    assert_eq!(p.pending.len(), 1, "{:?}", p.pending);
    let id = p.pending[0].id.clone();
    assert!(id.starts_with("票据:"), "{id}");
    assert_eq!(p.pending.iter().map(|x| x.amount).sum::<i64>(), 50_0000, "票据待核金额不得重复计");
    let mut marked = 0;
    for code in ["1122", "1121"] {
        let r = p.results.iter().find(|r| r.code == code).unwrap();
        assert_eq!(r.closing, 50_0000);
        for e in &r.entries {
            if e.continuity_pending.iter().any(|x| x == &id) {
                assert_eq!(
                    e.continuity_pending.iter().filter(|x| *x == &id).count(),
                    1,
                    "票据待核实标识不得重复登记"
                );
                marked += e.amount;
            }
        }
    }
    assert_eq!(marked, 100_0000, "票据待确认须同时回挂应收账款与应收票据剩余批次");
}

fn norm_payload(p: &store::Payload) -> serde_json::Value {
    let mut results: Vec<serde_json::Value> = p
        .results
        .iter()
        .map(|r| {
            let mut entries: Vec<serde_json::Value> = r
                .entries
                .iter()
                .map(|e| {
                    json!({
                        "amount": e.amount,
                        "days": e.days,
                        "bucket": e.bucket,
                        "source_date": e.source_date.clone().unwrap_or_default(),
                    })
                })
                .collect();
            entries.sort_by(|a, b| {
                let key = |v: &serde_json::Value| {
                    (
                        -v["amount"].as_i64().unwrap_or(0),
                        v["source_date"].as_str().unwrap_or("").to_owned(),
                        v["days"].as_i64().unwrap_or(0),
                        v["bucket"].as_i64().unwrap_or(0),
                    )
                };
                key(a).cmp(&key(b))
            });
            json!({
                "code": r.code,
                "unit": r.unit,
                "closing": r.closing,
                "buckets": r.buckets,
                "entries": entries,
            })
        })
        .collect();
    results.sort_by(|a, b| {
        (a["code"].as_str(), a["unit"].as_str()).cmp(&(b["code"].as_str(), b["unit"].as_str()))
    });
    // 与 Python 原算法的 continuity_records 对照：只取承接回放产生的记录状态，
    // 排除“暂估识别”及票据计划等过程记录；本地确认中的“已承接”已在载荷合并时去除重复。
    let mut records: Vec<serde_json::Value> = p
        .records
        .iter()
        .filter(|r| {
            matches!(
                r.status.as_str(),
                "已承接" | "已冲回" | "转入记账日未到" | "原款批次待核实"
            )
        })
        .map(|r| {
            json!({
                "kind": r.kind,
                "from_unit": r.from_unit,
                "to_unit": r.to_unit,
                "amount": r.amount,
                "source_date": r.origin_date.clone().unwrap_or_default(),
                "status": r.status,
            })
        })
        .collect();
    records.sort_by(|a, b| {
        let key = |v: &serde_json::Value| {
            (
                v["kind"].as_str().unwrap_or("").to_owned(),
                v["from_unit"].as_str().unwrap_or("").to_owned(),
                v["to_unit"].as_str().unwrap_or("").to_owned(),
                v["amount"].as_i64().unwrap_or(0),
                v["source_date"].as_str().unwrap_or("").to_owned(),
                v["status"].as_str().unwrap_or("").to_owned(),
            )
        };
        key(a).cmp(&key(b))
    });
    let mut pending: Vec<String> = p.pending.iter().map(|x| x.reason.clone()).collect();
    pending.sort();
    let mut reclass: Vec<serde_json::Value> = p
        .reclass
        .iter()
        .map(|r| {
            json!({
                "unit": r.unit,
                "from": r.from_subject,
                "to": r.to_subject,
                "amount": r.amount,
            })
        })
        .collect();
    reclass.sort_by(|a, b| {
        (
            a["unit"].as_str(),
            a["from"].as_str(),
            a["to"].as_str(),
            a["amount"].as_i64(),
        )
            .cmp(&(
                b["unit"].as_str(),
                b["from"].as_str(),
                b["to"].as_str(),
                b["amount"].as_i64(),
            ))
    });
    let mut offsets: Vec<serde_json::Value> = p
        .offsets
        .iter()
        .map(|r| {
            json!({
                "pair": r.pair,
                "unit": r.unit,
                "asset": r.asset,
                "liability": r.liability,
                "offset": r.offset,
                "net": r.net,
            })
        })
        .collect();
    offsets.sort_by(|a, b| {
        (a["pair"].as_str(), a["unit"].as_str()).cmp(&(b["pair"].as_str(), b["unit"].as_str()))
    });
    json!({
        "results": results,
        "records": records,
        "pending": pending,
        "reclass": reclass,
        "offsets": offsets,
    })
}

/// 在真实生产管线中按候选金额确认人工承接，返回该候选编号（事项编号）。
fn confirm_candidate(c: &mut Connection, a: &serde_json::Value, amount: i64, extra: serde_json::Value) -> String {
    // 真实页面先发布保存结果，核实候选随已保存结果提供，才能登记判断。
    publish(c, a).unwrap();
    let p = store::read(c).unwrap();
    let cand = p
        .pending
        .iter()
        .find(|x| x.amount == amount)
        .unwrap_or_else(|| panic!("缺少金额 {amount} 的待核实候选：{:?}", p.pending));
    let id = cand.id.clone();
    let mut payload = json!({
        "id": id,
        "decision": "承接原款",
        "basis": "经核实原凭证及对应转移附件为同一笔款",
    });
    if let Some(extra) = extra.as_object() {
        for (k, v) in extra {
            payload[k] = v.clone();
        }
    }
    save_review(c, &payload).unwrap();
    id
}

fn ev_item(name: &str, v: &serde_json::Value) -> serde_json::Value {
    let mut item = v.clone();
    item["name"] = json!(name);
    item
}

/// 原算法对照证据：合成账走导入→生产管线→保存→读取，标准化后打印供 Python 对照。
#[test]
fn 原算法合成账对照证据() {
    let start = "2020-01-01";
    let cutoff = "2025-12-31";
    let mut evidence: Vec<serde_json::Value> = Vec::new();

    // S1 例一：人工确认跨单位转户后保留原形成日，历史转移 60 与期末留存 40 分列。
    {
        let mut c = fresh();
        save(&mut c, vec![journal(concat!(
            "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
            "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,60,甲\n",
            "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,60,,乙\n",
            "202509,2025-09-01,记,3,1221,其他应收款,还款,,20,乙"
        ))]);
        let a = json!({"startDate": "2023-01-01", "cutoffDate": cutoff});
        confirm_candidate(&mut c, &a, 60_0000, json!({}));
        publish(&mut c, &a).unwrap();
        let p = store::read(&c).unwrap();
        let v = norm_payload(&p);
        assert_eq!(v["results"][0]["closing"], 40_0000);
        assert_eq!(v["results"][0]["entries"][0]["days"], 944);
        assert_eq!(v["results"][0]["entries"][0]["bucket"], 2);
        assert_eq!(v["results"][0]["entries"][0]["source_date"], "2023-06-01");
        assert_eq!(v["results"][1]["closing"], 40_0000);
        assert_eq!(v["results"][1]["entries"][0]["days"], 944);
        assert_eq!(v["records"].as_array().unwrap().len(), 1);
        assert_eq!(v["records"][0]["amount"], 60_0000);
        assert!(v["pending"].as_array().unwrap().is_empty());
        evidence.push(ev_item("S1_例一转户保留原日期", &v));
    }

    // S2 暂估先冲估、实际付款与正式入账的 FIFO。
    {
        let mut c = fresh();
        save(&mut c, vec![journal(concat!(
            "202001,2020-01-01,记,1,2202,应付账款,暂估采购,,100,材料厂\n",
            "202301,2023-01-01,记,2,2202,应付账款,材料款,,100,材料厂\n",
            "202501,2025-01-02,记,3,2202,应付账款,冲回暂估,100,,材料厂\n",
            "202501,2025-01-03,记,4,2202,应付账款,银行付款,100,,材料厂\n",
            "202501,2025-01-04,记,5,2202,应付账款,收到发票正式入账,,100,材料厂"
        ))]);
        let a = json!({"startDate": start, "cutoffDate": cutoff});
        publish(&mut c, &a).unwrap();
        let p = store::read(&c).unwrap();
        let v = norm_payload(&p);
        assert_eq!(v["results"][0]["closing"], 100_0000);
        assert_eq!(v["results"][0]["entries"][0]["days"], 2191);
        assert_eq!(v["results"][0]["entries"][0]["bucket"], 5);
        assert_eq!(v["results"][0]["entries"][0]["source_date"], "2020-01-01");
        assert_eq!(v["records"].as_array().unwrap().len(), 1);
        assert_eq!(v["records"][0]["kind"], "暂估转正式");
        assert!(v["pending"].as_array().unwrap().is_empty());
        evidence.push(ev_item("S2_暂估冲估与正式入账FIFO", &v));
    }

    // S3 同一转移两个原批次分别追踪：收款核销 + 部分冲回 + 期末对抵。
    {
        let mut c = fresh();
        save(&mut c, vec![journal(concat!(
            "202001,2020-01-01,记,1,1122,应收账款,,60,,青川材料\n",
            "202101,2021-01-01,记,2,1122,应收账款,,40,,青川材料\n",
            "202501,2025-01-01,记,3,1122,应收账款,调户待核,,100,青川材料\n",
            "202501,2025-01-01,记,3,1122,应收账款,调户待核,100,,浙北运输\n",
            "202501,2025-01-02,记,4,1122,应收账款,银行收款,,75,浙北运输\n",
            "202501,2025-01-03,记,5,1122,应收账款,调户待核,,15,浙北运输\n",
            "202501,2025-01-03,记,5,1122,应收账款,调户待核,15,,青川材料\n",
            "202501,2025-01-04,记,6,2203,预收账款,,,10,浙北运输"
        ))]);
        let a = json!({"startDate": start, "cutoffDate": cutoff});
        let first = confirm_candidate(&mut c, &a, 100_0000, json!({}));
        confirm_candidate(&mut c, &a, 15_0000, json!({"reversal": first}));
        publish(&mut c, &a).unwrap();
        let p = store::read(&c).unwrap();
        let v = norm_payload(&p);
        let result = v["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["code"] == "1122" && r["unit"] == "青川材料")
            .unwrap();
        assert_eq!(result["closing"], 15_0000);
        assert_eq!(result["entries"][0]["days"], 1825);
        assert_eq!(result["entries"][0]["bucket"], 4);
        assert_eq!(result["entries"][0]["source_date"], "2021-01-01");
        let records = v["records"].as_array().unwrap();
        assert_eq!(records.len(), 3);
        assert!(records.iter().any(|r| r["status"] == "已冲回" && r["amount"] == 15_0000));
        assert!(v["pending"].as_array().unwrap().is_empty());
        evidence.push(ev_item("S3_分批次与部分冲回", &v));
    }

    // S4 四类承接：暂估转正式、跨单位、同单位跨科目、票据互转，金额各只消费一次。
    {
        let mut c = fresh();
        save(&mut c, vec![journal(concat!(
            "202306,2023-06-01,记,1,2202,应付账款,暂估采购,,40,青川材料\n",
            "202506,2025-06-01,记,2,2202,应付账款,冲暂估,40,,青川材料\n",
            "202506,2025-06-01,记,2,2202,应付账款,正式入账,,40,青川材料\n",
            "202506,2025-06-02,记,3,2202,应付账款,调户待核,40,,青川材料\n",
            "202506,2025-06-02,记,3,2202,应付账款,调户待核,,40,浙北运输\n",
            "202306,2023-06-01,记,4,1122,应收账款,,60,,宁波仓储\n",
            "202506,2025-06-01,记,5,1122,应收账款,调户待核,,60,宁波仓储\n",
            "202506,2025-06-01,记,5,1221,其他应收款,调户待核,60,,宁波仓储\n",
            "202306,2023-06-01,记,6,1122,应收账款,,100,,南山机械\n",
            "202506,2025-06-01,记,7,1122,应收账款,商业承兑,,100,南山机械\n",
            "202506,2025-06-01,记,7,1121,应收票据,商业承兑,100,,南山机械"
        ))]);
        let a = json!({"startDate": "2023-01-01", "cutoffDate": cutoff, "includeBills": true});
        confirm_candidate(&mut c, &a, 40_0000, json!({}));
        confirm_candidate(&mut c, &a, 60_0000, json!({}));
        publish(&mut c, &a).unwrap();
        let p = store::read(&c).unwrap();
        let v = norm_payload(&p);
        let results = v["results"].as_array().unwrap();
        assert_eq!(results.len(), 3, "{results:?}");
        assert!(results.iter().any(|r| r["code"] == "1121" && r["closing"] == 100_0000));
        assert!(results.iter().any(|r| r["code"] == "1221" && r["closing"] == 60_0000));
        assert!(results.iter().any(|r| r["code"] == "2202" && r["closing"] == 40_0000));
        let kinds: std::collections::BTreeSet<String> = v["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["kind"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(kinds.len(), 4, "{kinds:?}");
        assert!(v["pending"].as_array().unwrap().is_empty());
        evidence.push(ev_item("S4_四类承接不重复消费", &v));
    }

    // S5 反向重分类与四组对抵（仅账龄内，最老优先）。
    {
        let mut c = fresh();
        save(&mut c, vec![journal(concat!(
            "202401,2024-01-01,记,1,1486,合同资产,确认,100,,丙公司\n",
            "202506,2025-06-01,记,2,2204,合同负债,预收,,30,丙公司\n",
            "202505,2025-05-01,记,3,1122,应收账款,提前收款,,20,乙公司"
        ))]);
        let a = json!({"startDate": "2024-01-01", "cutoffDate": cutoff});
        publish(&mut c, &a).unwrap();
        let p = store::read(&c).unwrap();
        let v = norm_payload(&p);
        let results = v["results"].as_array().unwrap();
        let asset = results.iter().find(|r| r["code"] == "1486").unwrap();
        assert_eq!(asset["closing"], 70_0000);
        assert_eq!(asset["entries"][0]["days"], 730);
        let reclass = results.iter().find(|r| r["code"] == "2203").unwrap();
        assert_eq!(reclass["closing"], 20_0000);
        assert_eq!(reclass["entries"][0]["source_date"], "2025-05-01");
        assert_eq!(v["reclass"].as_array().unwrap().len(), 1);
        let offsets = v["offsets"].as_array().unwrap();
        assert!(offsets.iter().any(|o| o["pair"] == "合同资产 / 合同负债" && o["offset"] == 30_0000));
        assert!(v["records"].as_array().unwrap().is_empty());
        evidence.push(ev_item("S5_反向重分类与合同对抵", &v));
    }

    for item in &evidence {
        println!("EVIDENCE_JSON {}", serde_json::to_string(item).unwrap());
    }
}

/// R1：暂估承接缺口按剩余金额列待核实，且暂估缺口候选不能保存会造成永久重算失败的决定。
#[test]
fn 暂估缺口按剩余计且不能保存导致重算失败的决定() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,2202,应付账款,暂估采购,,60,青川材料\n",
        "202506,2025-06-01,记,2,2202,应付账款,冲回暂估,100,,青川材料\n",
        "202506,2025-06-02,记,3,2202,应付账款,收到发票正式入账,,100,青川材料"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    let cand = p
        .pending
        .iter()
        .find(|x| x.id.starts_with("暂估"))
        .unwrap_or_else(|| panic!("缺少暂估缺口候选：{:?}", p.pending));
    assert_eq!(cand.amount, 40_0000, "暂估缺口待核金额应为剩余 40，不是整笔 100");
    assert_eq!(
        p.pending.iter().map(|x| x.amount).sum::<i64>(),
        40_0000,
        "待核实金额不得重复计"
    );
    let rec = p
        .records
        .iter()
        .find(|r| r.status == "原款批次待核实")
        .expect("应有原款批次待核实记录");
    assert_eq!(rec.amount, 40_0000);
    assert_eq!(
        p.records
            .iter()
            .filter(|r| r.status == "原款批次待核实")
            .map(|r| r.amount)
            .sum::<i64>(),
        40_0000
    );
    for decision in ["承接原款", "按新款计龄", "排除"] {
        let err = save_review(
            &c,
            &json!({"id": cand.id, "decision": decision, "basis": "尝试确认原批次"}),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("暂估"),
            "暂估缺口候选不能保存{decision}：{err}"
        );
    }
    save_review(
        &c,
        &json!({"id": cand.id, "decision": "退回待核实", "basis": "待核对原批次"}),
    )
    .unwrap();
    let x = publish(&mut c, &a).unwrap();
    assert_eq!(x["saved"], json!(true), "退回后重算不得报错：{x}");
}

/// R2：2.2 无独立业务单号/记账顺序列，不新增列也不造凭据；跨日转户线索按真实摘要与
/// 凭证引用进入待核，不自动承接；普通同额分录没有转移线索不得乱报。
#[test]
fn 跨日转户线索入待核而不乱报普通同额分录() {
    // 仅摘要“往来转户”跨日两行：无法唯一核实，列待核、不自动承接。
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202505,2025-05-31,记,2,1122,应收账款,往来转户,,100,甲\n",
        "202506,2025-06-02,记,3,1221,其他应收款,往来转户,100,,乙"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});
    let x = calculate(&c, &a).unwrap();
    assert_eq!(x["preview"], json!(true), "跨日转户线索待核必须阻断正式结果：{}", x["warnings"]);
    assert!(
        x["pending"].as_array().unwrap().iter().any(|p| {
            p["reason"].as_str().unwrap_or("").contains("跨日转户线索")
        }),
        "跨日线索须入待核：{}",
        x["pending"]
    );
    assert!(
        x["records"].as_array().unwrap().iter().all(|r| {
            r["status"] != "已承接" || (r["kind"] != flow::CROSS_UNIT && r["kind"] != flow::CROSS_ACCOUNT)
        }),
        "不得无依据自动承接：{}",
        x["records"]
    );
    let yi = x["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "1221" && r["unit"] == "乙")
        .unwrap();
    assert_eq!(yi["entries"][0]["source_date"], "2025-06-02", "不得借用甲原形成日");

    // 摘要引用另一张凭证（真实字段“关联凭证 记-11”）：跨日跨凭证组入待核。
    let mut d = fresh();
    save(&mut d, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202505,2025-05-31,记,10,1122,应收账款,往来转户 关联凭证 记-11,,100,甲\n",
        "202506,2025-06-02,记,11,1221,其他应收款,往来转户,100,,乙"
    ))]);
    let y = calculate(&d, &a).unwrap();
    assert_eq!(y["preview"], json!(true), "{}", y["warnings"]);
    assert!(
        y["pending"].as_array().unwrap().iter().any(|p| {
            p["id"].as_str().unwrap_or("").starts_with("引用:")
                || p["reason"].as_str().unwrap_or("").contains("须核实对应关系")
        }),
        "凭证引用线索须入待核：{}",
        y["pending"]
    );
    assert!(
        y["records"].as_array().unwrap().iter().all(|r| {
            r["status"] != "已承接" || (r["kind"] != flow::CROSS_UNIT && r["kind"] != flow::CROSS_ACCOUNT)
        }),
        "{}",
        y["records"]
    );

    // 普通同额分录没有任何转移线索：不生成候选。
    let mut e = fresh();
    save(&mut e, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202505,2025-05-31,记,2,1122,应收账款,回款,,100,甲\n",
        "202506,2025-06-02,记,3,1221,其他应收款,销售,100,,乙"
    ))]);
    let z = calculate(&e, &a).unwrap();
    assert!(
        z["pending"].as_array().unwrap().is_empty(),
        "普通同额分录不得误报：{}",
        z["pending"]
    );
    assert_eq!(z["preview"], json!(false), "{}", z["warnings"]);
}

/// R3：票据“按新款计龄”的占用必须并入普通转户共同预留，不能同一笔金额被转户再承接。
#[test]
fn 票据按新款计龄占用防止转户重复承接() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202301,2023-01-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202506,2025-06-01,记,2,1122,应收账款,将甲户余额转至乙户,,100,甲\n",
        "202506,2025-06-01,记,2,1121,应收票据,银行承兑,100,,甲\n",
        "202506,2025-06-01,记,3,1122,应收账款,将甲户余额转至乙户,100,,乙"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31", "includeBills": true});
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    let ticket = p
        .pending
        .iter()
        .find(|x| x.id.starts_with("票据:"))
        .unwrap_or_else(|| panic!("缺少票据待确认候选：{:?}", p.pending));
    save_review(
        &c,
        &json!({"id": ticket.id, "decision": "按新款计龄", "basis": "按新款计龄，不连续"}),
    )
    .unwrap();
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    assert!(
        p.records.iter().all(|r| {
            !(r.status == "已承接" && (r.kind == flow::CROSS_UNIT || r.kind == flow::CROSS_ACCOUNT))
        }),
        "票据按新款占用后不得再自动转户：{:?}",
        p.records
    );
    let yi = p
        .results
        .iter()
        .find(|r| r.code == "1122" && r.unit == "乙")
        .expect("乙应有应收");
    assert_eq!(yi.closing, 100_0000);
    assert_eq!(yi.entries.len(), 1);
    assert_eq!(
        yi.entries[0].source_date.as_deref(),
        Some("2025-06-01"),
        "乙不得承接甲的 2023 老批次"
    );
    assert_eq!(yi.entries[0].days, 213);
    let score = p
        .results
        .iter()
        .find(|r| r.code == "1122" && r.unit == "甲")
        .map(|r| r.closing)
        .unwrap_or(0);
    assert_eq!(score, 0);
}

/// R4：红字分录证据保留真实借贷方向与金额，重导后金额、科目、单位变化均不得沿用。
#[test]
fn 红字证据按真实借贷金额定位且票面变化不沿用() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202505,2025-05-31,记,1,1122,应收账款,调户待核,-100,,甲\n",
        "202505,2025-05-31,记,1,1221,其他应收款,调户待核,100,,乙"
    ))]);
    let a = json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31"});
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    let cand = p
        .pending
        .iter()
        .find(|x| x.id.starts_with("凭证:"))
        .unwrap_or_else(|| panic!("缺少红字转户候选：{:?}", p.pending));
    save_review(
        &c,
        &json!({"id": cand.id, "decision": "承接原款", "basis": "核实红字冲回为真实转户"}),
    )
    .unwrap();
    let ev = input::reviews_with_evidence(&c).unwrap().pop().unwrap().1;
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(v["srcDir"], "贷", "红字借方 -100 的真实方向是贷方：{v}");
    assert_eq!(v["srcAmount"], 100_0000);
    assert_eq!(v["dstDir"], "借");
    assert_eq!(v["dstAmount"], 100_0000);
    assert_eq!(v["srcCode"], "1122");
    assert_eq!(v["dstCode"], "1221");
    assert!(!v["srcVoucherKey"].as_str().unwrap_or("").is_empty());
    assert!(!v["dstVoucherKey"].as_str().unwrap_or("").is_empty());
    let (eff, notes) = input::effective_reviews_checked(&c).unwrap();
    assert_eq!(eff.len(), 1, "红字证据应能唯一定位：{notes:?}");
    let (src_id, dst_id): (i64, i64) = c
        .query_row(
            "SELECT (SELECT id FROM entries WHERE k='J' AND code='1122'),(SELECT id FROM entries WHERE k='J' AND code='1221')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((eff[0].source_row, eff[0].target_row), (src_id, dst_id));
    // 金额变化：旧证据不得命中。
    c.execute("UPDATE entries SET dr=-1200000 WHERE k='J' AND id=?", [src_id]).unwrap();
    let (eff, notes) = input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty(), "金额变化不得沿用旧判断");
    assert!(notes.iter().any(|n| n.contains("无法唯一定位")), "{notes:?}");
    // 恢复金额后改科目。
    c.execute(
        "UPDATE entries SET dr=-1000000, code='1221', name='其他应收款' WHERE k='J' AND id=?",
        [src_id],
    )
    .unwrap();
    let (eff, notes) = input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty(), "科目变化不得沿用旧判断：{notes:?}");
    // 恢复科目后改单位。
    c.execute(
        "UPDATE entries SET code='1122', name='应收账款', party='丙', main='丙', dims='客户:丙' WHERE k='J' AND id=?",
        [src_id],
    )
    .unwrap();
    let (eff, notes) = input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty(), "单位变化不得沿用旧判断：{notes:?}");
}

/// R4：切换日期时，双方完整在期外（过去或未来）不拦截本次结果且不显示有效；
/// 一方在期外属错配，必须转待核实并阻断正式导出。
#[test]
fn 切换日期区分完整期外与一方错配且未来不干扰之前() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202401,2024-01-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202503,2025-03-31,记,2,1122,应收账款,调户待核,,100,甲\n",
        "202504,2025-04-02,记,3,1221,其他应收款,调户待核,100,,乙"
    ))]);
    let c0 = c.query_row("SELECT id FROM entries WHERE k='J' AND code='1122' ORDER BY id LIMIT 1", [], |r| r.get::<_, i64>(0)).unwrap();
    let src = c.query_row("SELECT id FROM entries WHERE k='J' AND code='1122' ORDER BY id DESC LIMIT 1", [], |r| r.get::<_, i64>(0)).unwrap();
    let dst = c.query_row("SELECT id FROM entries WHERE k='J' AND code='1221'", [], |r| r.get::<_, i64>(0)).unwrap();
    let rv: input::Review = serde_json::from_value(json!({
        "id": "往来:期间测试", "kind": "转户确认", "sourceRow": src, "targetRow": dst,
        "amount": "100.0000", "basis": "核实转户", "decision": "承接原款"
    }))
    .unwrap();
    let ev: input::ReviewEvidence = serde_json::from_value(json!({
        "srcVoucher": "记-2", "srcDate": "2025-03-31", "srcDir": "贷",
        "srcAmount": 100_0000, "srcParty": "甲", "srcCode": "1122",
        "dstVoucher": "记-3", "dstDate": "2025-04-02", "dstDir": "借",
        "dstAmount": 100_0000, "dstParty": "乙", "dstCode": "1221"
    }))
    .unwrap();
    input::save_review_with_evidence(&c, &rv, &ev).unwrap();
    assert!(c0 > 0);
    // 双方都在期内：正常沿用。
    let inside = json!({"startDate": "2024-01-01", "cutoffDate": "2025-12-31"});
    let x = calculate(&c, &inside).unwrap();
    assert_eq!(
        x["preview"],
        json!(false),
        "warnings={} pending={} records={} reconcile={}",
        x["warnings"],
        x["pending"],
        x["records"],
        x["reconcile"]
    );
    assert!(
        x["records"].as_array().unwrap().iter().any(|r| r["status"] == "已承接"),
        "期内决定应正常承接：{}",
        x["records"]
    );
    // 一方错配：起算日落在双方之间，不得静默忽略，应转待核实并阻断。
    let mismatch = json!({"startDate": "2025-04-01", "cutoffDate": "2025-12-31"});
    let m = calculate(&c, &mismatch).unwrap();
    assert_eq!(m["preview"], json!(true), "一方错配必须阻断正式导出：{}", m["warnings"]);
    assert!(
        m["warnings"].as_array().unwrap().iter().any(|w| {
            let t = w.as_str().unwrap_or("");
            t.contains("一方") && t.contains("待核实")
        }),
        "{}",
        m["warnings"]
    );
    assert!(
        m["records"].as_array().unwrap().iter().all(|r| r["status"] != "已承接"),
        "{}",
        m["records"]
    );
    // 双方完整在期外（过去）：不拦截、不参与，记录状态不能显示有效。
    let past = json!({"startDate": "2025-05-01", "cutoffDate": "2025-12-31"});
    let p = calculate(&c, &past).unwrap();
    assert_eq!(p["preview"], json!(false), "完整期外不得阻断：{}", p["warnings"]);
    assert!(
        p["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap_or("").contains("一方")),
        "{}",
        p["warnings"]
    );
    // 未来不影响之前：截止日在双方之前，决定不参与本次也不阻断。
    let future = json!({"startDate": "2024-01-01", "cutoffDate": "2025-02-28"});
    let f = calculate(&c, &future).unwrap();
    assert_eq!(f["preview"], json!(false), "未来决定不得干扰之前：{}", f["warnings"]);
    assert!(f["pending"].as_array().unwrap().is_empty(), "{}", f["pending"]);
    // 保存设置后核实视图按期间区分状态：完整期外不是“有效”，错配需重新核实。
    for (start, cutoff, expect) in [
        ("2025-04-01", "2025-12-31", "需重新核实"),
        ("2025-05-01", "2025-12-31", "期外未参与"),
        ("2024-01-01", "2025-02-28", "期外未参与"),
        ("2024-01-01", "2025-12-31", "有效"),
    ] {
        save_settings(
            &c,
            &json!({"save": true, "startDate": start, "cutoffDate": cutoff}),
        )
        .unwrap();
        let rv = query(&c, &json!({"view": "reviews"})).unwrap();
        let rec = &rv["records"].as_array().unwrap()[0];
        assert_eq!(rec["status"], expect, "期间 {start}~{cutoff}：{rv}");
    }
}

/// R5：票据自动配对按凭证键（含凭证字）区分，同号不同凭证字不得直接连续承接。
#[test]
fn 票据自动配对区分凭证字() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202301,2023-01-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202506,2025-06-01,记,1,1122,应收账款,,,100,甲\n",
        "202506,2025-06-01,银,1,1121,应收票据,商业承兑,100,,甲"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31", "includeBills": true});
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    assert!(
        p.records.iter().all(|r| r.kind != flow::BILL || r.status != "连续计龄"),
        "同日同号不同凭证字不得自动票据承接：{:?}",
        p.records
    );
    assert!(
        p.records.iter().all(|r| r.kind != flow::BILL),
        "{:?}",
        p.records
    );
    assert!(p.pending.is_empty(), "{:?}", p.pending);
    let bill = p.results.iter().find(|r| r.code == "1121").expect("票据结果");
    assert_eq!(bill.closing, 100_0000);
    assert_eq!(bill.entries.len(), 1);
    assert_eq!(bill.entries[0].source_date.as_deref(), Some("2025-06-01"));
    assert_eq!(bill.entries[0].days, 213);
}

/// 待核实事项补齐涉及分户、期末涉及分户，待核标识随下游批次追踪且金额不重复。
#[test]
fn 待核实分户与期末涉及分户随下游批次追踪() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202506,2025-06-01,记,2,1122,应收账款,调户待核,,100,甲\n",
        "202506,2025-06-01,记,2,1122,应收账款,调户待核,100,,乙\n",
        "202506,2025-06-02,记,3,1122,应收账款,将乙户余额转至丙户,,100,乙\n",
        "202506,2025-06-02,记,3,1122,应收账款,将乙户余额转至丙户,100,,丙\n",
        "202506,2025-06-03,记,4,1122,应收账款,收到货款,,100,丙\n",
        "202506,2025-06-04,记,5,1122,应收账款,销售,50,,丙"
    ))]);
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-06-02"});
    publish(&mut c, &a).unwrap();
    let p = store::read(&c).unwrap();
    assert_eq!(p.pending.len(), 1, "{:?}", p.pending);
    let item = &p.pending[0];
    assert_eq!(item.amount, 100_0000);
    assert!(item.keys.contains(&("1122".into(), "丙".into())), "涉及分户应含下游丙：{:?}", item.keys);
    let closing = flow::closing_keys(&p.results, &item.id);
    assert!(
        closing.contains(&("1122".into(), "丙".into())),
        "期末涉及分户应含丙：{:?}",
        closing
    );
    let pid = item.id.clone();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let prow = rv["pending"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == pid.as_str())
        .unwrap_or_else(|| panic!("核实视图缺少待核 {pid}：{rv}"));
    let ck = prow["closingKeys"].as_array().unwrap();
    assert!(
        ck.iter().any(|k| k[0] == "1122" && k[1] == "丙"),
        "核实视图期末涉及分户应含丙：{rv}"
    );
    // 截止日推后：丙收到货款后旧批次已不在账，期末涉及分户不再列丙。
    let b = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});
    publish(&mut c, &b).unwrap();
    let p = store::read(&c).unwrap();
    let item = p.pending.iter().find(|x| x.id == "凭证:2025-06-01:2:2").unwrap_or(&p.pending[0]);
    let closing = flow::closing_keys(&p.results, &item.id);
    assert!(
        !closing.contains(&("1122".into(), "丙".into())),
        "已核销下游不再列期末涉及分户：{:?}",
        closing
    );
    // 另外：外部待核实也有明确涉及分户与期末涉及分户，金额不重复。
    let mut d = fresh();
    save(&mut d, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,60,甲\n",
        "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,60,,乙"
    ))]);
    publish(&mut d, &json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"})).unwrap();
    let q = store::read(&d).unwrap();
    let it = &q.pending[0];
    assert_eq!(it.amount, 60_0000);
    assert!(it.keys.contains(&("1122".into(), "甲".into())), "{:?}", it.keys);
    assert!(it.keys.contains(&("1221".into(), "乙".into())), "{:?}", it.keys);
    let closing = flow::closing_keys(&q.results, &it.id);
    assert!(closing.contains(&("1122".into(), "甲".into())), "{:?}", closing);
    assert!(closing.contains(&("1221".into(), "乙".into())), "{:?}", closing);
    assert_eq!(q.pending.iter().map(|x| x.amount).sum::<i64>(), 60_0000);
}

/// 冲回事项待核定时，涉及分户须扩展到仍持有原事项批次的关联分户。
#[test]
fn 冲回待核实涉及分户扩展到持有原批次的下游分户() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202401,2024-01-01,记,1,1122,应收账款,赊销,100,,青川\n",
        "202501,2025-01-01,记,2,1122,应收账款,调户待核,,100,青川\n",
        "202501,2025-01-01,记,2,1122,应收账款,调户待核,100,,浙北\n",
        "202501,2025-01-02,记,3,1122,应收账款,将浙北户余额转至丁户,,100,浙北\n",
        "202501,2025-01-02,记,3,1122,应收账款,将浙北户余额转至丁户,100,,丁\n",
        "202501,2025-01-03,记,4,1122,应收账款,冲回,,100,浙北\n",
        "202501,2025-01-03,记,4,1122,应收账款,冲回,100,,青川"
    ))]);
    let id_of = |c: &Connection, day: &str, code: &str, unit: &str, credit: bool| -> i64 {
        let sql = if credit {
            "SELECT id FROM entries WHERE k='J' AND day=? AND code=? AND party=? AND cr>0 ORDER BY id LIMIT 1"
        } else {
            "SELECT id FROM entries WHERE k='J' AND day=? AND code=? AND party=? AND dr>0 ORDER BY id LIMIT 1"
        };
        c.query_row(sql, rusqlite::params![day, code, unit], |r| r.get(0)).unwrap()
    };
    let s1 = id_of(&c, "2025-01-01", "1122", "青川", true);
    let t1 = id_of(&c, "2025-01-01", "1122", "浙北", false);
    let s2 = id_of(&c, "2025-01-03", "1122", "浙北", true);
    let t2 = id_of(&c, "2025-01-03", "1122", "青川", false);
    let r1: input::Review = serde_json::from_value(json!({
        "id": "原转移", "kind": "转户确认", "sourceRow": s1, "targetRow": t1,
        "amount": "100.0000", "basis": "核实", "decision": "承接原款"
    }))
    .unwrap();
    let e1: input::ReviewEvidence = serde_json::from_value(json!({
        "srcVoucher": "记-2", "srcDate": "2025-01-01", "srcDir": "贷",
        "srcAmount": 100_0000, "srcParty": "青川", "srcCode": "1122",
        "dstVoucher": "记-2", "dstDate": "2025-01-01", "dstDir": "借",
        "dstAmount": 100_0000, "dstParty": "浙北", "dstCode": "1122"
    }))
    .unwrap();
    input::save_review_with_evidence(&c, &r1, &e1).unwrap();
    let r2: input::Review = serde_json::from_value(json!({
        "id": "冲回", "kind": "转户确认", "sourceRow": s2, "targetRow": t2,
        "amount": "100.0000", "basis": "核实冲回", "decision": "承接原款", "reversal": "原转移"
    }))
    .unwrap();
    let e2: input::ReviewEvidence = serde_json::from_value(json!({
        "srcVoucher": "记-4", "srcDate": "2025-01-03", "srcDir": "贷",
        "srcAmount": 100_0000, "srcParty": "浙北", "srcCode": "1122",
        "dstVoucher": "记-4", "dstDate": "2025-01-03", "dstDir": "借",
        "dstAmount": 100_0000, "dstParty": "青川", "dstCode": "1122"
    }))
    .unwrap();
    input::save_review_with_evidence(&c, &r2, &e2).unwrap();
    let x = calculate(&c, &json!({"startDate": "2024-01-01", "cutoffDate": "2025-12-31"})).unwrap();
    let p = x["pending"].as_array().unwrap();
    let item = p
        .iter()
        .find(|x| x["reason"].as_str().unwrap_or("").contains("未冲回余额不足"))
        .unwrap_or_else(|| panic!("缺少冲回待核：{p:?}"));
    let keys = item["keys"].as_array().unwrap();
    let has = keys.iter().any(|k| k[0] == "1122" && k[1] == "丁");
    assert!(has, "冲回待核涉及分户应扩展到仍持有原批次的丁：{keys:?}");
    assert_eq!(item["amount"].as_i64().unwrap(), 100_0000);
}

/// 截止日余额说明确有独立原因（如多值冲突）时同步到当期相关缺口说明；无独立信息不堆砌。
#[test]
fn 截止日独立余额冲突说明同步到勾稽缺口() {
    let mut c = fresh();
    save(&mut c, vec![
        balance("202501,1122,应收账款,100,0,0,100"),
        aux("202501,1122,应收账款,甲,100,,,100"),
    ]);
    c.execute(
        "INSERT INTO entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,dims)
         VALUES('B',202505,202505,202505,202505,'1122','应收账款',100,0,0,100,''),
               ('B',202505,202505,202505,202505,'1122','应收账款',100,0,0,120,'')",
        [],
    )
    .unwrap();
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-05-31"})).unwrap();
    assert_eq!(x["preview"], json!(true), "{}", x["reconcile"]);
    let notes = x["reconcile"]["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|n| n.as_str().unwrap_or("").contains("多个不一致的期末数")),
        "独立余额冲突说明须同步到勾稽：{notes:?}"
    );
}

/// 四阶复核补正1：可用范围按账套实际覆盖年度核对；余额表已覆盖的年末不因序时账最后发生日被拦，
/// 超界日期明确提示最早/最晚可用日，保存与试算同样拒绝。
#[test]
fn 补正_可用范围允许余额表覆盖年末并拒绝超界() {
    let mut c = fresh();
    save(&mut c, vec![
        balance("202512,1122,应收账款,100,,,100"),
        journal(concat!(
            "202501,2025-01-10,记,1,1122,应收账款,赊销,100,,甲\n",
            "202501,2025-01-10,记,1,6001,主营业务收入,销售,,100,"
        )),
    ]);
    assert_eq!(
        data::available_range(&c).unwrap(),
        Some(("2025-01-01".to_owned(), "2025-12-31".to_owned())),
        "最小年度取自在账年度，最晚年度取余额表覆盖年度"
    );
    // 序时账最后发生日为 2025-01-10，但 202512 余额表覆盖年末：2025-12-31 可用。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31"})).unwrap();
    assert_eq!(x["trial"], json!(true));
    let r = x["results"].as_array().unwrap().iter().find(|r| r["code"] == "1122").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 100_0000);
    // 超最晚年、早于最早年的起算与截止均应拒绝并明确提示可用范围。
    let err = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2026-01-01"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围") && err.contains("最晚可用日 2025-12-31"), "{err}");
    let err = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2099-12-31"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围") && err.contains("最晚可用日 2025-12-31"), "{err}");
    let err = calculate(&c, &json!({"startDate": "2024-12-31", "cutoffDate": "2025-12-31"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围") && err.contains("最早可用日 2025-01-01"), "{err}");
    let err = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围") && err.contains("最晚可用日 2025-12-31"), "{err}");
    // 正式保存与设置保存同样拒绝超界。
    let err = publish(&mut c, &json!({"startDate": "2025-01-01", "cutoffDate": "2099-12-31"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围"), "{err}");
    let err = save_settings(&c, &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2099-12-31"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围"), "{err}");
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    // 期初视图同样受可用范围约束。
    let err = query(&c, &json!({"view": "opening", "startDate": "2099-01-01"})).unwrap_err().to_string();
    assert!(err.contains("超出可用范围"), "{err}");
}

/// 四阶复核补正2：原账核对视图用独立原账对照分别列示对抵前原账与对抵后列示，
/// 合同资产100/合同负债30抵后70不得把100当70或假平；独立控制差单独列示。
#[test]
fn 补正_原账核对显示对抵前后与独立控制差() {
    // 合同资产 100、合同负债 30，对抵后合同资产 70。
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1486,合同资产,确认,100,,丙\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,确认,,100,\n",
        "202601,2026-01-20,记,2,2204,合同负债,预收,,30,丙\n",
        "202601,2026-01-20,记,2,1001,银行存款,收款,30,,"
    ))]);
    let done = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    let rec = query(&c, &json!({"view": "reconcile", "resultId": rid, "cutoffDate": "2026-12-31"})).unwrap();
    assert_eq!(rec["view"], "reconcile");
    let cols: Vec<&str> = rec["cols"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    for want in ["对抵前期初", "对抵前期末", "对抵后分档合计", "原账与列示差额", "对抵后列示", "对抵/重分类调整", "独立控制数", "控制差"] {
        assert!(cols.contains(&want), "缺少列 {want}：{cols:?}");
    }
    let rows = rec["rows"].as_array().unwrap();
    let asset = rows.iter().find(|r| r["code"] == "1486" && r["dir"] == "借").expect("应有合同资产行");
    assert_eq!(asset["opening"], "0.0000", "对抵前期初为 0，本期借方发生 100：{asset}");
    assert_eq!(asset["dr"], "100.0000");
    assert_eq!(asset["closing"], "100.0000", "对抵前原账期末仍为 100");
    assert_eq!(asset["bands"], "70.0000", "对抵后分档合计为 70");
    assert_eq!(asset["diff"], "30.0000", "原账 100 与列示 70 的差额须列示，不得假平");
    assert_eq!(asset["postClosing"], "70.0000");
    assert_eq!(asset["adjust"], "-30.0000");
    assert!(asset["control"].is_null() && asset["controlGap"].is_null(), "无独立日末控制数不得假造控制差");
    let liab = rows.iter().find(|r| r["code"] == "2204" && r["dir"] == "贷").expect("应有合同负债行");
    assert_eq!(liab["closing"], "30.0000", "对抵前原账负债 30");
    assert_eq!(liab["bands"], "0.0000", "对抵后负债列示为 0");
    assert_eq!(liab["postClosing"], "0.0000");
    assert_eq!(liab["adjust"], "-30.0000");
    // 合计按行汇总：原账 130、列示 70、差额 60，不能显示为平。
    assert_eq!(rec["totals"]["closing"], "130.0000");
    assert_eq!(rec["totals"]["bands"], "70.0000");
    assert_eq!(rec["totals"]["postClosing"], "70.0000");
    assert_eq!(rec["totals"]["diff"], "60.0000");
    assert_eq!(rec["totals"]["adjust"], "-60.0000");
    assert!(rec["totals"]["controlGap"].is_null());
    let notes: Vec<String> = rec["notes"].as_array().unwrap().iter().map(|x| x.as_str().unwrap_or("").to_owned()).collect();
    assert!(notes.iter().any(|n| n.contains("对抵") && n.contains("100.0000") && n.contains("30.0000") && n.contains("70.0000")), "须写明对抵前后金额：{notes:?}");
    assert!(notes.iter().any(|n| n.contains("控制差") && n.contains("未适用")), "无独立控制数须明确控制差未适用：{notes:?}");
    assert!(notes.iter().any(|n| n.contains("口径") && n.contains("独立原账")), "须标注口径：{notes:?}");

    // 独立日末控制数与账龄净额相差 10：控制差单独列出，不以原账自身加减冒充一致。
    let mut d = fresh();
    save(&mut d, vec![
        balance("202501,1122,应收账款,100,20,0,130"),
        aux("202501,1122,应收账款,甲,100,,,130"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-07,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let done = publish(&mut d, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    let st = query(&d, &json!({"view": "status"})).unwrap();
    assert_eq!(st["preview"], json!(true), "原表期末与账龄不一致须为核查预览");
    assert_eq!(st["exportable"], json!(false));
    let rec = query(&d, &json!({"view": "reconcile", "resultId": rid, "cutoffDate": "2025-01-31"})).unwrap();
    let row = rec["rows"].as_array().unwrap().iter().find(|r| r["code"] == "1122").expect("应有 1122 行");
    assert_eq!(row["closing"], "120.0000", "{row}");
    assert_eq!(row["bands"], "120.0000");
    assert_eq!(row["diff"], "0.0000");
    assert_eq!(row["control"], "130.0000", "独立日末控制数");
    assert_eq!(row["controlGap"], "-10.0000", "控制差为账龄净额减独立控制数");
    assert_eq!(rec["totals"]["controlGap"], "-10.0000");
    let notes: Vec<String> = rec["notes"].as_array().unwrap().iter().map(|x| x.as_str().unwrap_or("").to_owned()).collect();
    assert!(notes.iter().any(|n| n.contains("控制差") && n.contains("1 项差异")), "{notes:?}");
}

/// 四阶复核补正3-4：查询拒绝与结果头不符的起算日/截止日/编号，独立试算与已存结果同样校验；
/// 单日与列表二选一及重复/顺序/范围校验在核心层生效。
#[test]
fn 补正_查询拒绝篡改日期与试算快照校验() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,庚\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    // 单日与列表二选一、重复、倒序与超范围均在计算层拒绝。
    let err = calculate(&c, &json!({
        "startDate": "2026-01-01", "cutoffDate": "2026-12-31",
        "cutoffDates": ["2026-12-31"]
    })).unwrap_err().to_string();
    assert!(err.contains("二选一"), "{err}");
    let err = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDates": []})).unwrap_err().to_string();
    assert!(err.contains("不能为空"), "{err}");
    let err = calculate(&c, &json!({
        "startDate": "2026-01-01", "cutoffDates": ["2026-06-30", "2026-06-30"]
    })).unwrap_err().to_string();
    assert!(err.contains("不得重复"), "{err}");
    let err = calculate(&c, &json!({"startDate": "2026-12-31", "cutoffDate": "2026-06-30"})).unwrap_err().to_string();
    assert!(err.contains("晚于截止日"), "{err}");
    let done = publish(&mut c, &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"})).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    // 已保存结果：起算日/截止日/编号不符一律拒绝，不能改标签。
    let err = query(&c, &json!({"view": "parties", "resultId": rid, "cutoffDate": "2026-12-31", "startDate": "2099-01-01"})).unwrap_err().to_string();
    assert!(err.contains("起算日") && err.contains("不符"), "{err}");
    let err = query(&c, &json!({"view": "status", "startDate": "2099-01-01"})).unwrap_err().to_string();
    assert!(err.contains("起算日") && err.contains("不符"), "{err}");
    let err = query(&c, &json!({"view": "parties", "resultId": rid, "cutoffDate": "2026-06-30"})).unwrap_err().to_string();
    assert!(err.contains("不能用其他日期替代") || err.contains("未计算"), "{err}");
    let err = query(&c, &json!({"view": "parties", "resultId": "旧编号", "cutoffDate": "2026-12-31"})).unwrap_err().to_string();
    assert!(err.contains("不符") || err.contains("失效"), "{err}");
    let err = query(&c, &json!({"view": "status", "cutoffDates": ["2026-12-31"]})).unwrap_err().to_string();
    assert!(err.contains("cutoffDates"), "{err}");
    // 正常查询标签取结果头本身。
    let ok = query(&c, &json!({"view": "parties", "resultId": rid, "cutoffDate": "2026-12-31", "startDate": "2026-01-01"})).unwrap();
    assert_eq!(ok["startDate"], "2026-01-01");
    assert_eq!(ok["cutoffDate"], "2026-12-31");
    assert_eq!(ok["rows"][0]["closing"], "100.0000");
    // 试算多日：同请求试算载荷按截止日分段，查询必须与试算起算日/截止日/编号一致。
    let x = calculate(&c, &json!({"startDate": "2026-01-01", "cutoffDates": ["2026-06-30", "2026-12-31"]})).unwrap();
    let tid = x["resultId"].as_str().unwrap().to_owned();
    let t0 = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2026-06-30"})).unwrap();
    assert_eq!(t0["trial"], true);
    assert_eq!(t0["startDate"], "2026-01-01");
    assert_eq!(t0["cutoffDate"], "2026-06-30");
    assert_eq!(t0["rows"][0]["closing"], "100.0000");
    let err = query(&c, &json!({
        "view": "parties", "source": "trial", "trial": x,
        "cutoffDate": "2026-06-30", "startDate": "2099-01-01"
    })).unwrap_err().to_string();
    assert!(err.contains("起算日") && err.contains("不符"), "{err}");
    let err = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2027-01-01"})).unwrap_err().to_string();
    assert!(err.contains("未包含截止日"), "{err}");
    let err = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2026-06-30", "resultId": "错编号"})).unwrap_err().to_string();
    assert!(err.contains("编号不符"), "{err}");
    let err = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2026-06-30", "resultId": tid, "cutoffDates": ["2026-12-31"]})).unwrap_err().to_string();
    assert!(err.contains("cutoffDates"), "{err}");
    // 试算起算日视图同样禁止改起算日。
    let err = query(&c, &json!({"view": "opening", "source": "trial", "trial": x, "startDate": "2099-01-01"})).unwrap_err().to_string();
    assert!(err.contains("起算日") && err.contains("不符"), "{err}");
}

/// 四阶复核补正6：试算 opening 使用试算自身快照（起算日、分档、票据开关），
/// 不混用已保存设置的档数、科目开关，标签与分档数一致。
#[test]
fn 补正_试算opening按试算快照且标签一致() {
    let mut c = fresh();
    save(&mut c, vec![
        aux(concat!(
            "202601,1122,应收账款,甲,100,,,100\n",
            "202601,1121,应收票据,甲,40,,,40"
        )),
        journal(concat!(
            "202601,2026-01-10,记,1,1122,应收账款,赊销,20,,甲\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    save_settings(&c, &json!({
        "save": true, "startDate": "2026-01-01", "cutoffDate": "2026-12-31",
        "limitsDays": [365, 1095], "includeBills": false
    })).unwrap();
    // 已保存期初：按已保存 [365,1095] 三档、票据关闭。
    let saved = query(&c, &json!({"view": "opening"})).unwrap();
    assert_eq!(saved["limitsDays"], json!([365, 1095]));
    assert_eq!(saved["bandCount"], 3);
    let saved_rows = saved["rows"].as_array().unwrap();
    assert!(saved_rows.iter().all(|r| r["code"] != "1121"), "已保存口径票据关闭：{saved_rows:?}");
    let saved_ar = saved_rows.iter().find(|r| r["code"] == "1122").unwrap();
    assert_eq!(saved_ar["bands"].as_array().unwrap().len(), 3, "{saved_ar}");
    // 试算快照：分档 [30,60]、开启票据、起算日 2026-01-01。
    let x = calculate(&c, &json!({
        "startDate": "2026-01-01", "cutoffDate": "2026-12-31",
        "limitsDays": [30, 60], "includeBills": true
    })).unwrap();
    let op = query(&c, &json!({"view": "opening", "source": "trial", "trial": x})).unwrap();
    assert_eq!(op["limitsDays"], json!([30, 60]), "试算期初必须使用试算分档");
    assert_eq!(op["bandCount"], 3);
    assert_eq!(op["startDate"], "2026-01-01");
    let rows = op["rows"].as_array().unwrap();
    let ar = rows.iter().find(|r| r["code"] == "1122" && r["party"] == "甲").expect("应有应收账款甲");
    assert_eq!(ar["balance"], "100.0000");
    assert_eq!(ar["bands"], json!(["100.0000", "0.0000", "0.0000"]));
    assert!(
        rows.iter().any(|r| r["code"] == "1121" && r["party"] == "甲"),
        "试算开启票据后期初含应收票据：{rows:?}"
    );
}

/// 四阶复核补正5-7：试算多日汇总状态按候选去重、逐段给出预览与可导出性；
/// 试算标识与预览标记独立，各视图按截止日查询；full 与 all 均取全。
#[test]
fn 补正_试算多日状态与预览标识独立() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
        "202306,2023-06-01,记,1,1001,银行存款,,  ,100,\n",
        "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,60,甲\n",
        "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,60,,乙\n",
        "202509,2025-09-01,记,3,1001,银行存款,还款,20,,\n",
        "202509,2025-09-01,记,3,1221,其他应收款,还款,,20,乙"
    ))]);
    // 前一段不含待核候选（可导出），后一段含转户候选（预览不可导出）。
    let x = calculate(&c, &json!({
        "startDate": "2023-01-01",
        "cutoffDates": ["2025-01-31", "2025-12-31"]
    })).unwrap();
    assert_eq!(x["trial"], json!(true));
    assert_eq!(x["preview"], json!(true));
    assert_eq!(x["exportable"], json!(false));
    let secs = x["sections"].as_array().unwrap();
    assert_eq!(secs.len(), 2);
    assert_eq!(secs[0]["cutoffDate"], "2025-01-31");
    assert_eq!(secs[0]["preview"], json!(false), "首段无待核：{:?}", secs[0].get("warnings"));
    assert_eq!(secs[0]["exportable"], json!(true));
    assert_eq!(secs[1]["cutoffDate"], "2025-12-31");
    assert_eq!(secs[1]["preview"], json!(true));
    assert_eq!(secs[1]["exportable"], json!(false));
    assert!(secs[0]["pending"].as_array().is_some_and(|l| l.is_empty()), "首段不应有待核：{:?}", secs[0]["pending"]);
    assert!(!secs[1]["pending"].as_array().unwrap().is_empty(), "末段应含转户候选：{:?}", secs[1]["pending"]);
    // 整体状态：trial 标记保持 true，与预览/可导出分开；逐段给出状态且待核按编号去重。
    let st = query(&c, &json!({"view": "status", "source": "trial", "trial": x})).unwrap();
    assert_eq!(st["trial"], json!(true));
    assert_eq!(st["preview"], json!(true));
    assert_eq!(st["exportable"], json!(false));
    assert_eq!(st["cutoffDates"], json!(["2025-01-31", "2025-12-31"]));
    let ssecs = st["sections"].as_array().unwrap();
    assert_eq!(ssecs.len(), 2);
    assert_eq!(ssecs[0]["preview"], json!(false));
    assert_eq!(ssecs[0]["exportable"], json!(true));
    assert_eq!(ssecs[1]["preview"], json!(true));
    assert_eq!(ssecs[1]["exportable"], json!(false));
    assert!(st["pendingCount"].as_u64().unwrap() >= 1, "{st}");
    // 各日状态：trial 标识保留，预览/可导出按该日实际结果判定。
    let d0 = query(&c, &json!({"view": "status", "source": "trial", "trial": x, "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(d0["trial"], json!(true));
    assert_eq!(d0["preview"], json!(false));
    assert_eq!(d0["exportable"], json!(true));
    let d1 = query(&c, &json!({"view": "status", "source": "trial", "trial": x, "cutoffDate": "2025-12-31"})).unwrap();
    assert_eq!(d1["trial"], json!(true));
    assert_eq!(d1["preview"], json!(true));
    assert_eq!(d1["exportable"], json!(false));
    // 各日明细按各自截止日取数：首段未含 2025-06 转户，客户明细无其他应收；后段含乙。
    let p0 = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(p0["trial"], json!(true));
    assert_eq!(p0["cutoffDate"], "2025-01-31");
    assert!(p0["rows"].as_array().unwrap().iter().all(|r| r["code"] != "1221"), "首日不得借未来转户：{p0}");
    let p1 = query(&c, &json!({"view": "parties", "source": "trial", "trial": x, "cutoffDate": "2025-12-31"})).unwrap();
    assert_eq!(p1["cutoffDate"], "2025-12-31");
    assert!(p1["rows"].as_array().unwrap().iter().any(|r| r["code"] == "1221"), "末日应含其他应收：{p1}");
    // 汇总摘要（summary_json）与完整 JSON 一致：trial 独立，逐段预览/可导出及顶部汇总正确。
    let calc = calculate_typed_cancellable(&c, &json!({
        "startDate": "2023-01-01",
        "cutoffDates": ["2025-01-31", "2025-12-31"]
    }), &|| false).unwrap();
    let sum = calc.summary_json().unwrap();
    assert_eq!(sum["trial"], json!(true));
    assert_eq!(sum["preview"], json!(true));
    assert_eq!(sum["exportable"], json!(false));
    assert_eq!(sum["sections"][0]["preview"], json!(false));
    assert_eq!(sum["sections"][0]["exportable"], json!(true));
    assert_eq!(sum["sections"][1]["preview"], json!(true));
    assert_eq!(sum["sections"][1]["exportable"], json!(false));
    assert_eq!(sum["sections"][0]["pendingCount"], json!(0));
    assert!(sum["sections"][1]["pendingCount"].as_u64().unwrap() >= 1);
    assert_eq!(sum["pendingCount"], st["pendingCount"]);
    assert_eq!(sum["pendingAmount"], st["pendingAmount"]);
    // 同载荷完整 JSON 顶部预览/可导出与摘要一致。
    assert_eq!(x["preview"], sum["preview"]);
    assert_eq!(x["exportable"], sum["exportable"]);
}

/// 五阶补正①：同批多条待核事项在首个判断清空结果后仍可连续处置，不保留旧余额；
/// 改设置、重导或变账后快照失效，剩余待办不得凭旧行号提交。
#[test]
fn 补正_同批核实连续处置与失效快照() {
    let two_bills = || {
        journal(concat!(
            "202601,2026-01-10,记,1,1122,应收账款,赊销,80,,戊\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,80,\n",
            "202601,2026-01-20,记,2,1121,应收票据,收银行承兑,50,,戊\n",
            "202601,2026-01-20,记,2,1122,应收账款,收银行承兑,,50,戊\n",
            "202601,2026-01-25,记,3,1121,应收票据,收银行承兑,30,,戊\n",
            "202601,2026-01-25,记,3,1122,应收账款,收银行承兑,,30,戊"
        ))
    };
    let setup = |c: &mut Connection| {
        save(c, vec![two_bills()]);
        save_settings(
            c,
            &json!({
                "save": true,
                "startDate": "2026-01-01",
                "cutoffDate": "2026-12-31",
                "includeBills": true
            }),
        )
        .unwrap();
        let a = json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true});
        let first = publish(c, &a).unwrap();
        let st = query(c, &json!({"view": "status"})).unwrap();
        assert_eq!(st["preview"], json!(true), "{st}");
        assert_eq!(st["pendingCount"], json!(2), "{st}");
        let rv = query(c, &json!({"view": "reviews"})).unwrap();
        let ids: Vec<String> = rv["pending"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids.len(), 2, "{rv}");
        (
            a,
            first["resultId"].as_str().unwrap().to_owned(),
            ids[0].clone(),
            ids[1].clone(),
        )
    };

    // 同批连续处置：首个判断立即清结果，剩余待办保留，仍可继续保存第二条。
    {
        let mut c = fresh();
        let (a, rid, p1, p2) = setup(&mut c);
        save_review(
            &c,
            &json!({"id": p1, "decision": "承接原款", "basis": "已核实原债权终止确认"}),
        )
        .unwrap();
        let st = query(&c, &json!({"view": "status"})).unwrap();
        assert_eq!(st["state"], "not_calculated", "{st}");
        assert!(st["resultId"].is_null(), "首个判断后不得保留旧结果：{st}");
        assert!(
            query(&c, &json!({"view": "parties", "resultId": rid})).is_err(),
            "旧结果编号不得再读取旧余额"
        );
        let rv = query(&c, &json!({"view": "reviews"})).unwrap();
        let pend = rv["pending"].as_array().unwrap();
        assert_eq!(pend.len(), 1, "首个判断清结果后同批剩余待办应保留：{rv}");
        assert_eq!(pend[0]["id"], json!(p2));
        assert_eq!(pend[0]["amount"], json!("30.0000"));
        save_review(
            &c,
            &json!({"id": p2, "decision": "按新款计龄", "basis": "第二笔按新款计龄"}),
        )
        .unwrap();
        let rv = query(&c, &json!({"view": "reviews"})).unwrap();
        assert_eq!(rv["pendingCount"], json!(0), "{rv}");
        assert_eq!(rv["records"].as_array().unwrap().len(), 2);
        let again = publish(&mut c, &a).unwrap();
        assert_eq!(again["saved"], json!(true));
        assert_ne!(again["resultId"].as_str().unwrap(), rid);
        let st = query(&c, &json!({"view": "status"})).unwrap();
        assert_eq!(st["state"], "ready");
        assert_eq!(st["preview"], json!(false), "全部核实后不应再有候选：{st}");
        assert_eq!(st["exportable"], json!(true));
    }
    // 改设置后修订号变化：快照失效，剩余待办不得沿用旧行号。
    {
        let mut c = fresh();
        let (_, _, p1, p2) = setup(&mut c);
        save_review(
            &c,
            &json!({"id": p1, "decision": "承接原款", "basis": "已核实原债权终止确认"}),
        )
        .unwrap();
        save_settings(&c, &json!({"save": true, "limitsDays": [30, 60, 90]})).unwrap();
        let rv = query(&c, &json!({"view": "reviews"})).unwrap();
        assert_eq!(rv["pendingCount"], json!(0), "改设置后快照应失效：{rv}");
        let err = save_review(
            &c,
            &json!({"id": p2, "decision": "承接原款", "basis": "旧快照"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("不存在或已处理"), "{err}");
    }
    // 重导后原账行号变化：快照待办不可再展示或凭旧行号提交。
    {
        let mut c = fresh();
        let (_, _, p1, p2) = setup(&mut c);
        save_review(
            &c,
            &json!({"id": p1, "decision": "承接原款", "basis": "已核实原债权终止确认"}),
        )
        .unwrap();
        save(
            &mut c,
            vec![journal(concat!(
                "202512,2025-12-31,记,9,1122,应收账款,期初转入,10,,己\n",
                "202512,2025-12-31,记,9,6001,主营业务收入,期初转入,,10,\n",
                "202601,2026-01-10,记,1,1122,应收账款,赊销,80,,戊\n",
                "202601,2026-01-10,记,1,6001,主营业务收入,销售,,80,\n",
                "202601,2026-01-20,记,2,1121,应收票据,收银行承兑,50,,戊\n",
                "202601,2026-01-20,记,2,1122,应收账款,收银行承兑,,50,戊\n",
                "202601,2026-01-25,记,3,1121,应收票据,收银行承兑,30,,戊\n",
                "202601,2026-01-25,记,3,1122,应收账款,收银行承兑,,30,戊"
            ))],
        );
        let rv = query(&c, &json!({"view": "reviews"})).unwrap();
        assert_eq!(rv["pendingCount"], json!(0), "重导后待办不可再展示为可提交：{rv}");
        let err = save_review(
            &c,
            &json!({"id": p2, "decision": "承接原款", "basis": "重导后旧行号"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("无法唯一核对"), "{err}");
    }
    // 变账（原账金额被改动）但未重导：同样拒绝按旧行号提交。
    {
        let mut c = fresh();
        let (_, _, p1, p2) = setup(&mut c);
        save_review(
            &c,
            &json!({"id": p1, "decision": "承接原款", "basis": "已核实原债权终止确认"}),
        )
        .unwrap();
        c.execute(
            "UPDATE entries SET dr = dr + 1 WHERE k='J' AND day='2026-01-25' AND code='1121'",
            [],
        )
        .unwrap();
        let rv = query(&c, &json!({"view": "reviews"})).unwrap();
        assert_eq!(rv["pendingCount"], json!(0), "变账后证据不再唯一对应，待办不得沿用：{rv}");
        let err = save_review(
            &c,
            &json!({"id": p2, "decision": "承接原款", "basis": "变账后旧行号"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("无法唯一核对"), "{err}");
    }
}

/// 五阶补正②：无结果仍可回看原记录对象、双方凭证、原始额度与前后判断；
/// 改判按首次确认的原始份额核对，超份额或手填旧行号/类别一律拒绝；变账后不得改绑。
#[test]
fn 补正_无结果改判按原份额与唯一证据() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(concat!(
            "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
            "202306,2023-06-01,记,1,6001,主营业务收入,销售,,100,\n",
            "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,100,甲\n",
            "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,100,,乙\n"
        ))],
    );
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});
    save_settings(
        &c,
        &json!({"save": true, "startDate": "2023-01-01", "cutoffDate": "2025-12-31"}),
    )
    .unwrap();
    publish(&mut c, &a).unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let pend = rv["pending"].as_array().unwrap();
    assert_eq!(pend.len(), 1, "{rv}");
    assert_eq!(pend[0]["amount"], json!("100.0000"));
    assert_eq!(pend[0]["from"], json!("甲"));
    assert_eq!(pend[0]["to"], json!("乙"));
    assert_eq!(pend[0]["originalDate"], json!("2025-06-01"));
    assert!(!pend[0]["originalVoucher"].as_str().unwrap_or("").is_empty(), "{pend:?}");
    assert!(!pend[0]["voucherTo"].as_str().unwrap_or("").is_empty(), "{pend:?}");
    let id = pend[0]["id"].as_str().unwrap().to_owned();
    // 首次无结果：只确认 40（不超过原份额 100）。
    save_review(
        &c,
        &json!({
            "id": id,
            "decision": "承接原款",
            "amount": "40.0000",
            "basis": "首次确认40，原始额度100"
        }),
    )
    .unwrap();
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let recs = rv["records"].as_array().unwrap();
    assert_eq!(recs.len(), 1, "{rv}");
    assert_eq!(recs[0]["amount"], "40.0000");
    assert_eq!(recs[0]["originalAmount"], "100.0000");
    assert_eq!(recs[0]["share"], "100.0000");
    assert_eq!(recs[0]["object"], "甲");
    assert_eq!(recs[0]["from"], "甲");
    assert_eq!(recs[0]["to"], "乙");
    assert_eq!(recs[0]["code"], "1122");
    assert_eq!(recs[0]["codeName"], "应收账款");
    assert_eq!(recs[0]["originalDate"], "2025-06-01");
    assert_eq!(recs[0]["date"], "2025-06-01");
    assert!(!recs[0]["originalVoucher"].as_str().unwrap_or("").is_empty(), "{recs:?}");
    assert!(!recs[0]["voucherTo"].as_str().unwrap_or("").is_empty(), "{recs:?}");
    assert!(!recs[0]["originalKey"].as_str().unwrap_or("").is_empty(), "{recs:?}");
    assert!(!recs[0]["voucherToKey"].as_str().unwrap_or("").is_empty(), "{recs:?}");
    assert_eq!(recs[0]["status"], "有效");
    // 超原份额 100 改判必须拒绝，且不产生新记录。
    let err = save_review(
        &c,
        &json!({
            "id": id,
            "decision": "按新款计龄",
            "amount": "120.0000",
            "basis": "超额改判"
        }),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("超过可承接份额") && err.contains("100.0000"), "{err}");
    // 手填类别与行号与还原结果不符一律拒绝。
    let err = save_review(
        &c,
        &json!({
            "id": id,
            "decision": "按新款计龄",
            "basis": "手填类别",
            "kind": "票据确认"
        }),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不能手工指定"), "{err}");
    let err = save_review(
        &c,
        &json!({
            "id": id,
            "decision": "按新款计龄",
            "basis": "手填行号",
            "sourceRow": 999999
        }),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不能手工指定"), "{err}");
    let err = save_review(
        &c,
        &json!({
            "id": id,
            "decision": "按新款计龄",
            "basis": "手填行号",
            "targetRow": 999999
        }),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不能手工指定"), "{err}");
    // 无结果按原份额改判 60：允许，留痕记录含原份额与改判前判断。
    save_review(
        &c,
        &json!({
            "id": id,
            "decision": "按新款计龄",
            "amount": "60.0000",
            "basis": "补充核实改按新款60"
        }),
    )
    .unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let recs = rv["records"].as_array().unwrap();
    assert_eq!(recs.len(), 2, "{rv}");
    assert_eq!(recs[0]["status"], "已改判");
    assert_eq!(recs[1]["status"], "有效");
    assert_eq!(recs[1]["decision"], "按新款计龄");
    assert_eq!(recs[1]["amount"], "60.0000");
    assert_eq!(recs[1]["originalAmount"], "100.0000");
    assert_eq!(recs[1]["share"], "100.0000");
    assert!(recs[1]["prior"].as_str().unwrap_or("").contains("承接原款"), "{:?}", recs[1]);
    assert_eq!(recs[1]["from"], "甲");
    assert_eq!(recs[1]["to"], "乙");
    assert_eq!(recs[1]["object"], "甲");
    assert_eq!(recs[1]["originalDate"], "2025-06-01");
    assert!(!recs[1]["originalVoucher"].as_str().unwrap_or("").is_empty());
    // 变账后旧证据不能唯一定位：不得按旧行号改绑，但记录仍可回看原始信息。
    c.execute(
        "UPDATE entries SET dr = dr - 1 WHERE k='J' AND code='1221' AND day='2025-06-01'",
        [],
    )
    .unwrap();
    let err = save_review(
        &c,
        &json!({
            "id": id,
            "decision": "按新款计龄",
            "amount": "50.0000",
            "basis": "变账后改判"
        }),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("无法唯一定位") && err.contains("不能按旧行号改判"), "{err}");
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let recs = rv["records"].as_array().unwrap();
    assert_eq!(recs.len(), 2, "被拒改判不得写入记录：{rv}");
    assert_eq!(recs[1]["originalAmount"], "100.0000");
    assert_eq!(recs[1]["originalDate"], "2025-06-01");
    assert_eq!(recs[1]["object"], "甲");
    assert_eq!(recs[1]["from"], "甲");
    assert_eq!(recs[1]["to"], "乙");
    assert!(!recs[1]["originalVoucher"].as_str().unwrap_or("").is_empty());
    assert!(recs[1]["prior"].as_str().unwrap_or("").contains("承接原款"));
    assert_eq!(recs[1]["needsReverify"], json!(true), "{:?}", recs[1]);
    // 退回待核实仍允许，用于重新核实原账后再登记。
    save_review(&c, &json!({"id": id, "decision": "退回待核实", "basis": "原账变化待重核"}))
        .unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["records"].as_array().unwrap().len(), 3);
}

/// 五阶补正③：期初条件变动明确列出未套用原因，切回原条件仍复用原分档；手动恢复默认生效。
#[test]
fn 补正_期初改条件未套用与切回复用() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            aux("202601,1122,应收账款,己,60,,,60"),
            journal(concat!(
                "202601,2026-01-10,记,1,1122,应收账款,赊销,40,,己\n",
                "202601,2026-01-10,记,1,6001,主营业务收入,销售,,40,"
            )),
        ],
    );
    let opening = json!([{
        "code": "1122",
        "party": "己",
        "dir": "借",
        "balance": "60.0000",
        "bands": ["40.0000", "20.0000", "0.0000", "0.0000", "0.0000", "0.0000"]
    }]);
    save_settings(
        &c,
        &json!({
            "save": true,
            "startDate": "2026-01-01",
            "cutoffDate": "2026-01-31",
            "opening": opening
        }),
    )
    .unwrap();
    let row_now = |o: &serde_json::Value| -> serde_json::Value {
        o["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["code"] == "1122" && r["party"] == "己")
            .cloned()
            .unwrap()
    };
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = row_now(&o);
    assert_eq!(row["saved"], json!(true));
    assert_eq!(
        row["bands"],
        json!(["40.0000", "20.0000", "0.0000", "0.0000", "0.0000", "0.0000"])
    );
    // 修改档位定义（未重存期初）：旧分档不冒充当前已保存分档，并写明未套用原因。
    save_settings(&c, &json!({"save": true, "limitsDays": [100, 200, 300]})).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty(), "{kept:?}");
    assert!(
        notes.iter().any(|n| n.contains("档位定义与当前规则不同") && n.contains("未套用")),
        "{notes:?}"
    );
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = row_now(&o);
    assert_eq!(row["saved"], json!(false));
    assert_eq!(row["source"], "默认起算");
    assert_eq!(o["bandCount"], json!(4));
    let warnings: Vec<String> = o["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_owned())
        .collect();
    assert!(
        warnings.iter().any(|n| n.contains("档位定义与当前规则不同") && n.contains("未套用")),
        "{warnings:?}"
    );
    // 切回原档位定义：原分档仍被复用，不再提示未套用。
    save_settings(
        &c,
        &json!({"save": true, "limitsDays": buckets::DEFAULT_LIMITS}),
    )
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 1, "{notes:?}");
    assert!(notes.iter().all(|n| !n.contains("未套用")), "{notes:?}");
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = row_now(&o);
    assert_eq!(row["saved"], json!(true));
    assert_eq!(
        row["bands"],
        json!(["40.0000", "20.0000", "0.0000", "0.0000", "0.0000", "0.0000"])
    );
    // 手动恢复默认：整行清零移除当前条件分档并回到默认。
    save_settings(
        &c,
        &json!({"save": true, "opening": [{
            "code": "1122",
            "party": "己",
            "dir": "借",
            "balance": "60.0000",
            "bands": ["0.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"]
        }]}),
    )
    .unwrap();
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = row_now(&o);
    assert_eq!(row["saved"], json!(false));
    assert_eq!(row["source"], "默认起算");
    assert_eq!(
        row["bands"],
        json!(["60.0000", "0.0000", "0.0000", "0.0000", "0.0000", "0.0000"])
    );
    // 重新登记原分档后改起算日：逐条说明属旧起算日未套用；切回原起算日仍复用原分档。
    save_settings(
        &c,
        &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31", "opening": opening}),
    )
    .unwrap();
    save_settings(
        &c,
        &json!({"save": true, "startDate": "2026-02-01", "cutoffDate": "2026-02-28"}),
    )
    .unwrap();
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    assert_eq!(o["startDate"], "2026-02-01");
    let row = row_now(&o);
    assert_eq!(row["saved"], json!(false));
    let warnings: Vec<String> = o["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_owned())
        .collect();
    assert!(
        warnings.iter().any(|n| n.contains("属起算日 2026-01-01") && n.contains("未套用")),
        "{warnings:?}"
    );
    // 视图临时切换到其他起算日查看：旧起算日分配同样说明未套用。
    let o_other = query(&c, &json!({"view": "opening", "startDate": "2026-01-15"})).unwrap();
    let warnings: Vec<String> = o_other["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_owned())
        .collect();
    assert!(
        warnings
            .iter()
            .any(|n| n.contains("属起算日 2026-01-01") && n.contains("当前查看 2026-01-15")),
        "{warnings:?}"
    );
    save_settings(
        &c,
        &json!({"save": true, "startDate": "2026-01-01", "cutoffDate": "2026-01-31"}),
    )
    .unwrap();
    let o = query(&c, &json!({"view": "opening"})).unwrap();
    let row = row_now(&o);
    assert_eq!(row["saved"], json!(true));
    assert_eq!(
        row["bands"],
        json!(["40.0000", "20.0000", "0.0000", "0.0000", "0.0000", "0.0000"])
    );
}

/// 五阶补正⑤⑥：非标一级科目纳入后在状态/科目清单回显并参与计算；默认日期不固化，
/// 追加更早年度或更晚期间后自动伸缩，手选日期则保留。
#[test]
fn 补正_非标科目回显与日期不固化() {
    // 非标科目 1131 应收股利经确认纳入其他应收款。
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(concat!(
            "202601,2026-01-10,记,1,1131,应收股利,应收股利,100,,丁\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,确认,,100,"
        ))],
    );
    save_settings(
        &c,
        &json!({"save": true, "subjectScope": [{"level": "1131", "category": "其他应收款"}]}),
    )
    .unwrap();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "not_calculated");
    assert_eq!(
        st["subjectScope"],
        json!([{"level": "1131", "category": "其他应收款"}])
    );
    let subjects: Vec<&str> = st["subjects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(subjects.contains(&"1131"), "科目清单应含非标一级：{subjects:?}");
    assert!(subjects.contains(&"1221"), "{subjects:?}");
    assert_eq!(st["startDate"], "2026-01-01");
    assert_eq!(st["cutoffDate"], "2026-01-10");
    // 试算状态同样回显科目范围与非标科目。
    let a = json!({"startDate": "2026-01-01", "cutoffDate": "2026-01-31"});
    let trial = calculate(&c, &a).unwrap();
    let tst = query(&c, &json!({"view": "status", "source": "trial", "trial": trial})).unwrap();
    assert_eq!(tst["subjectScope"], st["subjectScope"]);
    assert!(
        tst["subjects"].as_array().unwrap().iter().any(|x| x == "1131"),
        "{tst}"
    );
    // 发布保存后科目范围随结果保留；1131 归入其他应收款。
    let done = publish(&mut c, &a).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(
        st["subjectScope"],
        json!([{"level": "1131", "category": "其他应收款"}])
    );
    assert!(
        st["subjects"].as_array().unwrap().iter().any(|x| x == "1131"),
        "{st}"
    );
    let pt = query(&c, &json!({"view": "parties", "resultId": rid})).unwrap();
    let row = pt["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "1221")
        .expect("非标科目应归入其他应收款");
    assert_eq!(row["unit"], json!("丁"));
    assert_eq!(row["closing"], "100.0000");

    // 默认日期不固化。
    let mut d = fresh();
    save(
        &mut d,
        vec![journal(concat!(
            "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,己\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
        ))],
    );
    save_settings(&d, &json!({"save": true, "limitsDays": buckets::DEFAULT_LIMITS})).unwrap();
    let raw_saved = input::settings(&d).unwrap().unwrap();
    assert!(
        !raw_saved.start_pinned && !raw_saved.cutoff_pinned,
        "未手选日期不应固化"
    );
    let json_text: String = d
        .query_row("SELECT value FROM aging_input WHERE kind='settings'", [], |r| r.get(0))
        .unwrap();
    assert!(
        json_text.contains("\"startPinned\":false") && json_text.contains("\"cutoffPinned\":false"),
        "{json_text}"
    );
    let st = query(&d, &json!({"view": "status"})).unwrap();
    assert_eq!(st["startDate"], "2026-01-01");
    assert_eq!(st["cutoffDate"], "2026-01-10");
    assert_eq!(st["defaultStart"], "2026-01-01");
    assert_eq!(st["defaultCutoff"], "2026-01-10");
    // 追加更早年度与更晚期间：默认起止日随账套伸缩，不保留旧默认值。
    save(
        &mut d,
        vec![journal(concat!(
            "202403,2024-03-05,记,1,1122,应收账款,赊销,50,,庚\n",
            "202403,2024-03-05,记,1,6001,主营业务收入,销售,,50,\n",
            "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,己\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,\n",
            "202602,2026-02-20,记,2,1122,应收账款,赊销,20,,辛\n",
            "202602,2026-02-20,记,2,6001,主营业务收入,销售,,20,"
        ))],
    );
    let s2 = input::settings(&d).unwrap().unwrap();
    assert!(!s2.start_pinned && !s2.cutoff_pinned);
    assert_eq!(
        (s2.start_date.as_str(), s2.cutoff_date.as_str()),
        ("2024-01-01", "2026-02-20")
    );
    let st = query(&d, &json!({"view": "status"})).unwrap();
    assert_eq!(st["startDate"], "2024-01-01");
    assert_eq!(st["cutoffDate"], "2026-02-20");
    assert_eq!(st["defaultStart"], "2024-01-01");
    assert_eq!(st["defaultCutoff"], "2026-02-20");
    // 仅手选起算日：起算日保留，截止日仍随默认伸缩。
    save_settings(&d, &json!({"save": true, "startDate": "2025-01-01"})).unwrap();
    let s3 = input::settings(&d).unwrap().unwrap();
    assert!(s3.start_pinned && !s3.cutoff_pinned);
    assert_eq!(s3.start_date, "2025-01-01");
    assert_eq!(s3.cutoff_date, "2026-02-20");
    // 再手选截止日：两者均保留，不受后续重导影响。
    save_settings(&d, &json!({"save": true, "cutoffDate": "2026-01-31"})).unwrap();
    save(
        &mut d,
        vec![journal(concat!(
            "202303,2023-03-01,记,1,1122,应收账款,赊销,10,,壬\n",
            "202303,2023-03-01,记,1,6001,主营业务收入,销售,,10,\n",
            "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,己\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
        ))],
    );
    let s4 = input::settings(&d).unwrap().unwrap();
    assert!(s4.start_pinned && s4.cutoff_pinned);
    assert_eq!(
        (s4.start_date.as_str(), s4.cutoff_date.as_str()),
        ("2025-01-01", "2026-01-31")
    );
    let st = query(&d, &json!({"view": "status"})).unwrap();
    assert_eq!(st["startDate"], "2025-01-01");
    assert_eq!(st["cutoffDate"], "2026-01-31");
    assert_eq!(st["defaultStart"], "2023-01-01");
    assert_eq!(st["defaultCutoff"], "2026-02-20");
}

/// 五阶补正：多截止日已保存结果按段保留预览/可导出标记，待核只在受影响段。
#[test]
fn 补正_已保存多截止日分段预览标记() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(concat!(
            "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
            "202306,2023-06-01,记,1,1001,银行存款,,  ,100,\n",
            "202506,2025-06-01,记,2,1122,应收账款,甲公司应收账款转给乙公司,,60,甲\n",
            "202506,2025-06-01,记,2,1221,其他应收款,甲公司应收账款转给乙公司,60,,乙\n",
            "202509,2025-09-01,记,3,1001,银行存款,还款,20,,\n",
            "202509,2025-09-01,记,3,1221,其他应收款,还款,,20,乙"
        ))],
    );
    let a = json!({"startDate": "2023-01-01", "cutoffDates": ["2025-01-31", "2025-12-31"]});
    let done = publish(&mut c, &a).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["preview"], json!(true), "末段有待核，整体为预览：{st}");
    assert_eq!(st["exportable"], json!(false));
    let secs = st["sections"].as_array().unwrap();
    assert_eq!(secs.len(), 2);
    assert_eq!(secs[0]["cutoffDate"], "2025-01-31");
    assert_eq!(secs[0]["preview"], json!(false));
    assert_eq!(secs[0]["exportable"], json!(true));
    assert_eq!(secs[0]["pendingCount"], json!(0));
    assert_eq!(secs[1]["cutoffDate"], "2025-12-31");
    assert_eq!(secs[1]["preview"], json!(true));
    assert_eq!(secs[1]["exportable"], json!(false));
    assert!(secs[1]["pendingCount"].as_u64().unwrap() >= 1);
    // 按截止日查询状态：各段保留自己的预览/可导出。
    let s0 = query(
        &c,
        &json!({"view": "status", "cutoffDate": "2025-01-31", "resultId": rid}),
    )
    .unwrap();
    assert_eq!(s0["preview"], json!(false));
    assert_eq!(s0["exportable"], json!(true));
    assert_eq!(s0["pendingCount"], json!(0));
    let s1 = query(
        &c,
        &json!({"view": "status", "cutoffDate": "2025-12-31", "resultId": rid}),
    )
    .unwrap();
    assert_eq!(s1["preview"], json!(true));
    assert_eq!(s1["exportable"], json!(false));
    // 各段核实待办按段可见：首段无待核，末段有候选。
    let r0 = query(&c, &json!({"view": "reviews", "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(r0["pendingCount"], json!(0), "{r0}");
    let r1 = query(&c, &json!({"view": "reviews", "cutoffDate": "2025-12-31"})).unwrap();
    assert!(r1["pendingCount"].as_u64().unwrap() >= 1, "{r1}");
}

/// 五阶待办①：同批快照绑定导入历史与修订；成功重导（含完全相同数据与行号）后
/// 剩余待办不复活，人工核实历史保留；清空结果即清掉旧批次快照，重算不复用旧批次。
#[test]
fn 补正_同批重导不复活与清空再算不复用旧批次() {
    let two_bills = || {
        journal(concat!(
            "202601,2026-01-10,记,1,1122,应收账款,赊销,80,,戊\n",
            "202601,2026-01-10,记,1,6001,主营业务收入,销售,,80,\n",
            "202601,2026-01-20,记,2,1121,应收票据,收银行承兑,50,,戊\n",
            "202601,2026-01-20,记,2,1122,应收账款,收银行承兑,,50,戊\n",
            "202601,2026-01-25,记,3,1121,应收票据,收银行承兑,30,,戊\n",
            "202601,2026-01-25,记,3,1122,应收账款,收银行承兑,,30,戊"
        ))
    };
    let snap_count = |c: &Connection| -> i64 {
        c.query_row(
            &format!("SELECT count(*) FROM {} WHERE kind='pending'", input::TABLE),
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let mut c = fresh();
    save(&mut c, vec![two_bills()]);
    save_settings(
        &c,
        &json!({
            "save": true,
            "startDate": "2026-01-01",
            "cutoffDate": "2026-12-31",
            "includeBills": true
        }),
    )
    .unwrap();
    let a = json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31", "includeBills": true});
    publish(&mut c, &a).unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let ids: Vec<String> = rv["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 2, "{rv}");
    let (p1, p2) = (ids[0].clone(), ids[1].clone());
    save_review(
        &c,
        &json!({"id": p1, "decision": "承接原款", "basis": "已核实原债权终止确认"}),
    )
    .unwrap();
    assert_eq!(snap_count(&c), 1, "首个判断后应保存同批剩余待办快照");
    // 成功重导完全相同的数据（同凭证、同行号）：历史号递增，旧快照失效。
    save(&mut c, vec![two_bills()]);
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["pendingCount"], json!(0), "重导后剩余待办不得复活：{rv}");
    assert!(rv["pending"].as_array().unwrap().is_empty());
    let records = rv["records"].as_array().unwrap();
    assert_eq!(records.len(), 1, "重导后人工核实历史须保留：{rv}");
    assert_eq!(records[0]["id"], json!(p1));
    assert_eq!(records[0]["decision"], json!("承接原款"));
    let err = save_review(
        &c,
        &json!({"id": p2, "decision": "承接原款", "basis": "重导后旧待办"}),
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("无法唯一核对"),
        "重导后旧快照待办不得按旧行号提交：{err}"
    );
    // 清空结果：旧批次快照随之清除，不能留待以后复用。
    store::clear(&c).unwrap();
    assert_eq!(snap_count(&c), 0, "清空结果须同时清除旧批次快照");
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["pendingCount"], json!(0), "清空后不得复用旧批次待办：{rv}");
    assert_eq!(rv["records"].as_array().unwrap().len(), 1, "清空不得清掉人工记录");
    // 重新计算：已保存的 p1 判断仍生效，p2 作为新结果的待办重新核实。
    let done = publish(&mut c, &a).unwrap();
    assert_eq!(done["saved"], json!(true));
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let pend = rv["pending"].as_array().unwrap();
    assert_eq!(pend.len(), 1, "重算后仅未决的一项应为新结果待办：{rv}");
    assert_eq!(pend[0]["rowCount"], json!(2));
    assert_eq!(pend[0]["needsPair"], json!(false));
    let fresh_id = pend[0]["id"].as_str().unwrap().to_owned();
    save_review(
        &c,
        &json!({"id": fresh_id, "decision": "按新款计龄", "basis": "第二笔按新款计龄"}),
    )
    .unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["pendingCount"], json!(0), "{rv}");
    assert_eq!(rv["records"].as_array().unwrap().len(), 2);
    publish(&mut c, &a).unwrap();
    let st = query(&c, &json!({"view": "status"})).unwrap();
    assert_eq!(st["state"], "ready");
    assert_eq!(st["preview"], json!(false), "全部核实后不应再有候选：{st}");
}

/// 五阶待办②：三行及以上候选不默认取前两行、不消失；与两行候选同批时先处置
/// 两行项清结果后三行项仍在；不选行/选错行/超份额/方向不适配均拒绝；
/// 明确选择真实来源与目标并经金额、方向、份额校验后才允许承接；退回待核实恢复整组。
#[test]
fn 补正_多行候选明确选择与校验后承接() {
    let build = |c: &mut Connection| {
        save(
            c,
            vec![journal(concat!(
                "202306,2023-06-01,记,1,1122,应收账款,赊销,100,,甲\n",
                "202306,2023-06-01,记,1,1001,银行存款,,  ,100,\n",
                "202506,2025-06-01,记,2,1122,应收账款,债权转让,,60,甲\n",
                "202506,2025-06-01,记,2,1221,其他应收款,债权转让,40,,乙\n",
                "202506,2025-06-01,记,2,1221,其他应收款,债权转让,20,,丙\n",
                "202506,2025-06-02,记,3,1122,应收账款,甲公司应收账款转给丁公司,,30,甲\n",
                "202506,2025-06-02,记,3,1221,其他应收款,甲公司应收账款转给丁公司,30,,丁"
            ))],
        );
        save_settings(
            c,
            &json!({
                "save": true,
                "startDate": "2023-01-01",
                "cutoffDate": "2025-12-31"
            }),
        )
        .unwrap();
    };
    let a = json!({"startDate": "2023-01-01", "cutoffDate": "2025-12-31"});

    // 同批：一条三行候选 X 与一条两行候选 Y。
    let mut c = fresh();
    build(&mut c);
    publish(&mut c, &a).unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["pendingCount"], json!(2), "{rv}");
    let pend = rv["pending"].as_array().unwrap();
    let multi = pend
        .iter()
        .find(|p| p["rowCount"] == json!(3))
        .unwrap_or_else(|| panic!("应保留三行候选且不默认取前两行：{rv}"));
    assert_eq!(multi["needsPair"], json!(true));
    assert_eq!(multi["rows"].as_array().unwrap().len(), 3);
    assert_eq!(multi["from"], json!(""), "多行候选不得给出默认转出摘要");
    assert_eq!(multi["to"], json!(""), "多行候选不得给出默认转入摘要");
    let mrows = multi["rows"].as_array().unwrap();
    assert!(mrows.iter().all(|r| !r["voucher"].as_str().unwrap().is_empty()
        && !r["date"].as_str().unwrap().is_empty()
        && !r["party"].as_str().unwrap().is_empty()
        && !r["direction"].as_str().unwrap().is_empty()
        && !r["amount"].as_str().unwrap().is_empty()), "多行候选须逐行保留原始凭证与需核实信息：{mrows:?}");
    let m_id = multi["id"].as_str().unwrap().to_owned();
    let single = pend
        .iter()
        .find(|p| p["rowCount"] == json!(2))
        .unwrap_or_else(|| panic!("应有两行候选：{rv}"));
    assert_eq!(single["needsPair"], json!(false));
    let s_id = single["id"].as_str().unwrap().to_owned();
    let row_of = |party: &str, dir: &str| -> i64 {
        mrows.iter()
            .find(|r| r["party"] == party && r["direction"] == dir)
            .unwrap_or_else(|| panic!("缺少 {party} {dir} 候选行：{mrows:?}"))["row"]
            .as_i64()
            .unwrap()
    };
    let src_a = row_of("甲", "贷");
    let dst_b = row_of("乙", "借");
    let dst_c = row_of("丙", "借");

    // 先处置两行候选 Y：结果清空后，三行候选 X 仍须完整保留在待办中（不能消失）。
    save_review(
        &c,
        &json!({"id": s_id, "decision": "承接原款", "basis": "两行候选核对后承接"}),
    )
    .unwrap();
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let pend = rv["pending"].as_array().unwrap();
    assert_eq!(pend.len(), 1, "清结果后同批三行候选不得消失：{rv}");
    assert_eq!(pend[0]["id"], json!(m_id));
    assert_eq!(pend[0]["rowCount"], json!(3), "{rv}");
    assert_eq!(pend[0]["needsPair"], json!(true), "{rv}");
    assert_eq!(pend[0]["rows"].as_array().unwrap().len(), 3, "{rv}");

    // 不选行不能默认取前两行。
    let err = save_review(
        &c,
        &json!({"id": m_id, "decision": "承接原款", "basis": "未选原账行"}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不能默认取前两行"), "{err}");
    // 转出与转入不能是同一行。
    let err = save_review(
        &c,
        &json!({"id": m_id, "decision": "承接原款", "basis": "同行", "sourceRow": src_a, "targetRow": src_a}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不能相同"), "{err}");
    // 不在候选中的行不能选用。
    let err = save_review(
        &c,
        &json!({"id": m_id, "decision": "承接原款", "basis": "越界行", "sourceRow": 999998, "targetRow": dst_b}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("不在本待核实候选的原账行中"), "{err}");
    // 金额超过可承接份额。
    let err = save_review(
        &c,
        &json!({"id": m_id, "decision": "承接原款", "basis": "超额", "amount": "61", "sourceRow": src_a, "targetRow": dst_b}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("超过可承接份额"), "{err}");
    // 金额在总额内但目标行可用份额不足 / 借贷方向不适配。
    let err = save_review(
        &c,
        &json!({"id": m_id, "decision": "承接原款", "basis": "目标份额不足", "amount": "40", "sourceRow": src_a, "targetRow": dst_c}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("可用份额不足或借贷方向不适配"), "{err}");
    // 明确选择真实来源与目标行并按份额/方向校验通过后承接。
    let ok = save_review(
        &c,
        &json!({"id": m_id, "decision": "承接原款", "basis": "核对真实来源与目标后承接", "amount": "40", "sourceRow": src_a, "targetRow": dst_b}),
    )
    .unwrap();
    assert_eq!(ok["saved"], json!(true), "{ok}");
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["pendingCount"], json!(0), "{rv}");
    assert_eq!(rv["records"].as_array().unwrap().len(), 2, "{rv}");
    let rec = rv["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(m_id))
        .unwrap();
    assert_eq!(rec["decision"], json!("承接原款"));
    assert_eq!(rec["amount"], json!("40.0000"));
    let stored = input::reviews(&c)
        .unwrap()
        .into_iter()
        .find(|r| r.id == m_id)
        .unwrap();
    assert_eq!((stored.source_row, stored.target_row), (src_a, dst_b));
    publish(&mut c, &a).unwrap();
    let saved = store::read(&c).unwrap();
    let mv = saved
        .records
        .iter()
        .find(|r| r.kind == flow::CROSS_UNIT && r.amount == 40_0000)
        .expect("明确选择的 甲→乙 40 应承接入账");
    assert_eq!(mv.status, "已承接");
    assert_eq!((mv.from_unit.as_str(), mv.to_unit.as_str()), ("甲", "乙"));
    assert_eq!(mv.from_code.as_str(), "1122");
    assert_eq!(mv.to_code.as_str(), "1221");

    // 退回待核实：整组三行原账行随判断保留，重算时恢复为同一待核实事项。
    let mut d = fresh();
    build(&mut d);
    publish(&mut d, &a).unwrap();
    let rv = query(&d, &json!({"view": "reviews"})).unwrap();
    let multi = rv["pending"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["rowCount"] == json!(3))
        .unwrap()
        .clone();
    let m_id = multi["id"].as_str().unwrap().to_owned();
    let orig_rows: Vec<i64> = multi["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["row"].as_i64().unwrap())
        .collect();
    let ok = save_review(
        &d,
        &json!({"id": m_id, "decision": "退回待核实", "basis": "待补原始依据"}),
    )
    .unwrap();
    assert_eq!(ok["saved"], json!(true), "{ok}");
    let saved = store::read(&d).unwrap();
    let stored = input::reviews(&d)
        .unwrap()
        .into_iter()
        .find(|r| r.id == m_id)
        .unwrap();
    assert_eq!(stored.pending_rows, orig_rows, "退回待核实须保留整组原账行");
    assert!(saved.pending.is_empty());
    publish(&mut d, &a).unwrap();
    let saved = store::read(&d).unwrap();
    let restored = saved
        .pending
        .iter()
        .find(|p| p.id == m_id)
        .unwrap_or_else(|| panic!("重算应恢复整组多行待办：{:?}", saved.pending));
    assert_eq!(restored.rows, orig_rows, "恢复的三行候选应为原整组，不默认取前两行");
    assert_eq!(restored.amount, 60_0000);
    assert!(saved
        .records
        .iter()
        .all(|r| r.id != m_id || r.status != "已承接"), "退回待核实不得自动改判承接");
    let rv = query(&d, &json!({"view": "reviews"})).unwrap();
    let pend = rv["pending"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!(m_id))
        .unwrap_or_else(|| panic!("恢复后核实视图应显示三行候选：{rv}"));
    assert_eq!(pend["rowCount"], json!(3));
    assert_eq!(pend["needsPair"], json!(true));
    assert_eq!(pend["rows"].as_array().unwrap().len(), 3);
}

/// 改写当前已存结果头（测试专用）：模拟上一版算法结果或依据过期。
fn rewrite_stored_meta(c: &Connection, edit: impl FnOnce(&mut serde_json::Value)) {
    use std::io::{Read as _, Write as _};
    let (request, basis): (String, String) = c
        .query_row(
            "SELECT request,basis FROM analysis_results WHERE kind='账龄' AND request LIKE '%:meta'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let data: Vec<u8> = c
        .query_row(
            "SELECT data FROM analysis_results WHERE kind='账龄' AND request=? AND basis=?",
            rusqlite::params![request, basis],
            |r| r.get(0),
        )
        .unwrap();
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(data.as_slice())
        .read_to_end(&mut raw)
        .unwrap();
    let mut meta: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    edit(&mut meta);
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&serde_json::to_vec(&meta).unwrap()).unwrap();
    let packed = enc.finish().unwrap();
    c.execute(
        "UPDATE analysis_results SET data=? WHERE kind='账龄' AND request=? AND basis=?",
        rusqlite::params![packed, request, basis],
    )
    .unwrap();
}

#[test]
fn 拒读旧算法第二版的整份结果和分段() {
    let mut c = fresh();
    save(&mut c, vec![journal("202601,2026-01-10,记,1,1122,应收账款,销售,100,,甲")]);
    let date = "2026-06-30";
    let done = publish(&mut c, &json!({
        "startDate":"2026-01-01", "cutoffDates":[date, "2026-12-31"]
    })).unwrap();
    let rid = &done["resultId"];
    rewrite_stored_meta(&c, |m| {
        m["header"]["version"] = json!("2.2.0-2");
        let sections = m["extra"]["sections"].as_array_mut().unwrap();
        assert_eq!(sections.len(), 2);
        for section in sections {
            section["header"]["version"] = json!("2.2.0-2");
        }
    });
    fn 须重算<T>(result: anyhow::Result<T>) {
        let err = result.err().expect("误用了旧算法结果").to_string();
        assert!(err.contains("重新计算"), "{err}");
    }
    须重算(store::status(&c));
    须重算(store::read(&c));
    须重算(store::read_section(&c, date));
    须重算(crate::aging::excel::export_bytes(&c, &json!({"resultId":rid}), None, &|| false));
    须重算(store::current_result(&c));
    for view in ["status", "subjects", "parties", "sources", "reconcile", "opening", "reviews"] {
        须重算(query(&c, &json!({"view":view, "resultId":rid, "cutoffDate":date, "code":"1122"})));
    }
}

/// 旧版本（2.2.0-1）结果一律失效拒读并提示重算，不阻止手动重算替代；
/// 查询、状态、来源、导出与试算同样拒绝旧版本，不自动计算。
#[test]
fn 补正_旧版本结果拒读与手动重算替代() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,旧版\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let a = json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"});
    let done = publish(&mut c, &a).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    rewrite_stored_meta(&c, |meta| {
        meta["header"]["version"] = json!("2.2.0-1");
        if let Some(secs) = meta["extra"]["sections"].as_array_mut() {
            for sec in secs {
                if !sec["header"].is_null() {
                    sec["header"]["version"] = json!("2.2.0-1");
                }
            }
        }
    });
    assert!(store::stale(&c).unwrap(), "旧版本结果须判为失效");
    assert!(store::current_result(&c).is_err(), "旧版本结果不得视为当前有效结果");
    let err = store::read(&c).unwrap_err().to_string();
    assert!(err.contains("重新计算"), "旧版本读取须提示重算：{err}");
    let err = query(&c, &json!({"view": "status"})).unwrap_err().to_string();
    assert!(err.contains("重新计算"), "旧版本状态须提示重算：{err}");
    assert!(query(&c, &json!({"view": "status", "cutoffDate": "2026-12-31"})).is_err());
    assert!(query(&c, &json!({"view": "parties", "resultId": rid})).is_err());
    assert!(query(&c, &json!({"view": "sources", "resultId": rid})).is_err());
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["staleResult"], json!(true), "核实视图须提示旧结果失效：{rv}");
    assert!(rv["staleMessage"].as_str().unwrap_or("").contains("重新计算"), "{rv}");
    let err = query(&c, &json!({"view": "reviews", "resultId": rid})).unwrap_err().to_string();
    assert!(err.contains("失效") && err.contains("重新计算"), "{err}");
    let err = crate::aging::excel::export_bytes(&c, &json!({"resultId": rid}), None, &|| false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("重新计算"), "旧版本导出须拒绝并提示重算：{err}");
    let op = query(&c, &json!({"view": "opening"})).unwrap();
    assert!(
        op.get("resultId").is_none_or(serde_json::Value::is_null),
        "无编号独立期初不得挂旧编号：{op}"
    );
    assert!(query(&c, &json!({"view": "opening", "resultId": rid})).is_err());
    // 旧版本不阻止手动重算，重算后正常替代旧结果。
    let again = publish(&mut c, &a).unwrap();
    assert_eq!(again["saved"], json!(true));
    let rid2 = again["resultId"].as_str().unwrap().to_owned();
    assert_eq!(store::read(&c).unwrap().header.unwrap().version, store::VERSION);
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "ready");
    assert!(query(&c, &json!({"view": "parties", "resultId": rid2})).is_ok());
    assert!(query(&c, &json!({"view": "parties", "resultId": rid})).is_err());
    assert!(!store::stale(&c).unwrap());
    // 旧版本试算载荷不得查询或保存。
    let x = calculate(&c, &a).unwrap();
    let mut old_x = x.clone();
    old_x["header"]["version"] = json!("2.2.0-1");
    let err = query(&c, &json!({"view": "status", "source": "trial", "trial": old_x}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("重新计算"), "旧版本试算查询须拒绝：{err}");
    let before = store::read(&c).unwrap().header.unwrap().id;
    let err = publish_calculated(
        &mut c,
        &json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"}),
        &old_x,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("重新计算") || err.contains("版本"), "旧版本试算保存须拒绝：{err}");
    assert_eq!(store::read(&c).unwrap().header.unwrap().id, before, "拒绝旧版本不得改动现存结果");
    // 新版本试算可正常查询。
    let st = query(&c, &json!({"view": "status", "source": "trial", "trial": x})).unwrap();
    assert_eq!(st["state"], "ready");
}

/// 查询显式 resultId 读期初/核实按当前真实有效结果核对；无编号独立视图可读且不挂旧号。
#[test]
fn 补正_查询期初与核实按当前有效结果核对() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202601,2026-01-10,记,1,1122,应收账款,赊销,100,,独立\n",
        "202601,2026-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let a = json!({"startDate": "2026-01-01", "cutoffDate": "2026-12-31"});
    let done = publish(&mut c, &a).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    assert!(query(&c, &json!({"view": "opening", "resultId": rid})).is_ok());
    let op = query(&c, &json!({"view": "opening"})).unwrap();
    assert!(
        op.get("resultId").is_none_or(serde_json::Value::is_null),
        "无编号期初不得挂结果编号：{op}"
    );
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert!(
        rv.get("resultId").is_none_or(serde_json::Value::is_null),
        "无编号核实不得挂结果编号：{rv}"
    );
    // 结果依据过期但旧结果头仍在：显式原编号不得冒用。
    rewrite_stored_meta(&c, |meta| {
        meta["header"]["inputRevision"] = json!(999999);
    });
    assert!(store::stale(&c).unwrap());
    let err = query(&c, &json!({"view": "opening", "resultId": rid})).unwrap_err().to_string();
    assert!(err.contains("不符") || err.contains("失效"), "{err}");
    let err = query(&c, &json!({"view": "reviews", "resultId": rid})).unwrap_err().to_string();
    assert!(err.contains("不符") || err.contains("失效"), "{err}");
    let op = query(&c, &json!({"view": "opening"})).unwrap();
    assert_eq!(op["startDate"], "2026-01-01");
    assert!(
        op.get("resultId").is_none_or(serde_json::Value::is_null),
        "过期后无编号期初仍可读且不得挂旧号：{op}"
    );
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    assert_eq!(rv["staleResult"], json!(true), "过期结果核实须提示重算：{rv}");
    assert!(
        rv.get("resultId").is_none_or(serde_json::Value::is_null),
        "过期后无编号核实仍可读且不得挂旧号：{rv}"
    );
}

#[test]
fn 原科目商承无票号反复转回沿用最早批次() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,1122,应收账款,挂账,100,,甲\n",
        "202406,2024-06-01,记,2,1122,应收账款,结算,,100,甲\n",
        "202406,2024-06-01,记,2,112101,应收票据商业承兑汇票,收票,100,,甲\n",
        "202407,2024-07-01,记,3,112101,应收票据商业承兑汇票,退票,,60,甲\n",
        "202407,2024-07-01,记,3,1122,应收账款,转回应收,60,,甲\n",
        "202408,2024-08-01,记,4,1122,应收账款,结算,,60,甲\n",
        "202408,2024-08-01,记,4,112101,应收票据商业承兑汇票,收票,60,,甲\n",
        "202409,2024-09-01,记,5,112101,应收票据商业承兑汇票,另收,30,,甲\n",
        "202410,2024-10-01,记,6,112101,应收票据商业承兑汇票,兑付,,110,甲
",
        "202501,2025-01-12,记,7,1122,应收账款,销售,1,,乙"
    ))]);
    let x = calculate(&c, &json!({"startDate":"2023-01-01","cutoffDate":"2025-12-31","includeBills":true})).unwrap();
    assert!(x["pending"].as_array().unwrap().is_empty(), "{}", x["pending"]);
    let r = x["results"].as_array().unwrap().iter().find(|r| r["code"]=="1121").unwrap();
    assert_eq!(r["closing"], 20_0000);
    assert_eq!(r["entries"][0]["days"], 486);
    assert!(x.to_string().contains("无票号") && x.to_string().contains("同客商先进先出"));
}

#[test]
fn 票据原表类型优先且兑付只核指定票号() {
    let mut c = fresh();
    save(&mut c, vec![sheet("序时账", concat!(
        "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,票据类型,票据号\n",
        "202401,2024-01-01,记,1,1122,应收账款,销售,100,,甲,,\n",
        "202402,2024-02-01,记,2,1122,应收账款,结算,,100,甲,,\n",
        "202402,2024-02-01,记,2,1121,应收票据,收票,100,,甲,商承,A01\n",
        "202403,2024-03-01,记,3,1121,应收票据,销售,100,,甲,商承,A02\n",
        "202404,2024-04-01,记,4,1121,应收票据,兑付,,100,甲,商承,A02\n",
        "202405,2024-05-01,记,5,1122,应收账款,结算,,30,乙,,\n",
        "202405,2024-05-01,记,5,1121,应收票据,商业承兑,30,,乙,银行承兑,B01\n",
        "202406,2024-06-01,记,6,1122,应收账款,结算,,30,丙,,\n",
        "202406,2024-06-01,记,6,112101,应收票据商业承兑,非商承,30,,丙,,C01"
    ))]);
    let x = calculate(&c, &json!({"startDate":"2024-01-01","cutoffDate":"2024-12-31","includeBills":true})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["code"]=="1121" && r["unit"]=="甲").unwrap();
    assert_eq!(r["closing"], 100_0000);
    assert_eq!(r["entries"][0]["days"], 365);
    assert_eq!(x["pending"].as_array().unwrap().len(), 2);
    assert!(!x.to_string().contains("无票号"));
}

#[test]
fn 旧版试算不得经两种导出入口复用() {
    let mut c = fresh();
    save(&mut c, vec![journal("202601,2026-01-10,记,1,1122,应收账款,销售,100,,甲")]);
    let a = json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31"});
    let mut calc = calculate_typed_cancellable(&c, &a, &|| false).unwrap();
    calc.sections[0].header.as_mut().unwrap().version = "2.2.0-1".into();
    let mut x = calculate(&c, &a).unwrap();
    x["header"]["version"] = json!("2.2.0-1");
    let export = json!({"source":"trial"});
    for result in [
        excel::export_bytes(&c, &export, Some(&x), &|| false),
        excel::export_calculated(&c, &export, &calc, &|| false),
    ] {
        let err = result.err().expect("旧版试算被导出").to_string();
        assert!(err.contains("版本") && err.contains("重新计算"), "{err}");
    }
}

#[test]
fn 多截止日任一段过期整份结果失效() {
    let mut c = fresh();
    save(&mut c, vec![journal("202601,2026-01-10,记,1,1122,应收账款,销售,100,,甲")]);
    let done = publish(&mut c, &json!({"startDate":"2026-01-01","cutoffDates":["2026-06-30","2026-12-31"]})).unwrap();
    rewrite_stored_meta(&c, |m| m["extra"]["sections"][1]["header"]["version"] = json!("2.2.0-1"));
    assert!(store::stale(&c).unwrap());
    for view in ["status", "subjects", "parties", "sources", "reconcile"] {
        let err = query(&c, &json!({"view":view,"resultId":done["resultId"],"cutoffDate":"2026-06-30"})).unwrap_err().to_string();
        assert!(err.contains("重新计算"), "{view} {err}");
    }
    assert!(store::read_pending(&c, None).is_err());
}

#[test]
fn 暂估红冲按原科目和年份锁定同号凭证() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,7,220201,应付账款,暂估材料,,20,甲\n",
        "202406,2024-06-01,记,7,220202,应付账款,暂估设备,,30,甲\n",
        "202406,2024-06-01,记,7,220201,应付账款,暂估材料,,40,甲\n",
        "202501,2025-01-01,记,8,220201,应付账款,红冲2024年6月#7,,-20,甲"
    ))]);
    let x = calculate(&c, &json!({"startDate":"2023-01-01","cutoffDate":"2025-12-31"})).unwrap();
    let r = &x["results"][0];
    assert_eq!(r["closing"], 70_0000);
    let amounts: Vec<_> = r["entries"].as_array().unwrap().iter().map(|e| e["amount"].as_i64().unwrap()).collect();
    assert_eq!(amounts, [20_0000, 30_0000, 20_0000]);
    assert!(x["records"].to_string().contains("引用原暂估凭证"));
}

#[test]
fn 暂估转正式不挪用同大类其他科目的普通新增() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,220201,应付账款暂估,暂估,,100,甲\n",
        "202501,2025-01-01,记,2,220201,应付账款暂估,冲回暂估,100,,甲\n",
        "202501,2025-01-02,记,3,220202,应付账款,另购设备,,100,甲\n",
        "202501,2025-01-03,记,4,220203,应付账款,收到发票转正式,,60,甲"
    ))]);
    let x = calculate(&c, &json!({"startDate":"2023-01-01","cutoffDate":"2025-12-31"})).unwrap();
    let entries = x["results"][0]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["source_date"], "2023-06-01");
    assert_eq!(entries[0]["amount"], 60_0000);
    assert_eq!(entries[1]["source_date"], "2025-01-02");
    assert_eq!(entries[1]["amount"], 100_0000);
}

#[test]
fn 无引用冲估不能从另一末级提取更老批次() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202306,2023-06-01,记,1,220201,应付账款暂估材料,材料,,80,甲\n",
        "202406,2024-06-01,记,2,220202,应付账款暂估设备,设备,,30,甲\n",
        "202501,2025-01-01,记,3,220202,应付账款暂估设备,冲回暂估,20,,甲"
    ))]);
    let x = calculate(&c, &json!({"startDate":"2023-01-01","cutoffDate":"2025-12-31"})).unwrap();
    let entries = &x["results"][0]["entries"];
    assert_eq!(entries[0]["amount"], 80_0000);
    assert_eq!(entries[1]["amount"], 10_0000);
}

#[test]
fn 闰年按批次判断一年与九十天首档和单档无关() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202312,2023-12-31,记,1,1122,应收账款,销售,10,,甲\n",
        "202401,2024-01-01,记,2,1122,应收账款,销售,20,,甲\n",
        "202409,2024-09-02,记,3,1122,应收账款,销售,30,,甲"
    ))]);
    for (limits, bands) in [(json!([365]), json!([50_0000,10_0000])),
        (json!([90,365]), json!([0,50_0000,10_0000])), (json!([]), json!([60_0000]))] {
        let x = calculate(&c, &json!({"startDate":"2023-01-01","cutoffDate":"2024-12-31","limitsDays":limits})).unwrap();
        let r = &x["results"][0];
        assert_eq!(r["buckets"], bands);
        for (i, days) in [366,365,120].into_iter().enumerate() {
            assert_eq!(r["entries"][i]["days"], days);
        }
        for view in ["parties","subjects","sources"] {
            let v = query(&c, &json!({"view":view,"source":"trial","trial":x,"code":"1122","olderThanDays":365})).unwrap();
            assert_eq!(v["total"], 1);
            let key = if view == "sources" { "amount" } else { "closing" };
            assert_eq!(v["rows"][0][key], "10.0000");
        }
    }
}

#[test]
fn 四对往来反向重分类与先抵老款不改原账() {
    for (asset, an, debt, dn) in [
        ("1122","应收账款","2203","预收账款"), ("1123","预付账款","2202","应付账款"),
        ("1221","其他应收款","2241","其他应付款"), ("1486","合同资产","2204","合同负债"),
    ] {
        let mut c = fresh();
        let lines = format!("202301,2023-01-01,记,1,{asset},{an},挂账,40,,甲\n\
            202501,2025-01-01,记,2,{asset},{an},挂账,80,,甲\n\
            202502,2025-02-01,记,3,{debt},{dn},挂账,,60,甲\n\
            202503,2025-03-01,记,4,{asset},{an},反向,,30,乙\n\
            202504,2025-04-01,记,5,{debt},{dn},反向,20,,丙");
        save(&mut c, vec![journal(&lines)]);
        let x = calculate(&c, &json!({"startDate":"2023-01-01","cutoffDate":"2025-12-31"})).unwrap();
        let rs = x["results"].as_array().unwrap();
        assert_eq!(rs.len(),3);
        for (u, code, amount, date) in [("甲",asset,60_0000,"2025-01-01"),("乙",debt,30_0000,"2025-03-01"),("丙",asset,20_0000,"2025-04-01")] {
            let r = rs.iter().find(|r| r["unit"]==u && r["code"]==code).unwrap();
            assert_eq!(r["closing"],amount);
            assert_eq!(r["entries"].as_array().unwrap().len(),1);
            assert_eq!(r["entries"][0]["source_date"],date);
            assert_eq!(r["entries"][0]["amount"],amount);
        }
        assert_eq!(x["reclass"].as_array().unwrap().len(),2);
        for (code,value) in [(asset,"120.0000"),(debt,"60.0000")] {
            let a = x["reconcile"]["accounts"].as_array().unwrap().iter().find(|a| a["code"]==code && a["unit"]=="甲").unwrap();
            assert_eq!(a["closing"],value);
            assert_eq!(a["ok"],true);
        }
    }
}

#[test]
fn 商承不得预支未来应收() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202501,2025-01-01,记,1,1122,应收账款,结算,,100,甲\n",
        "202501,2025-01-01,记,1,1121,应收票据商业承兑,收票,100,,甲\n",
        "202502,2025-02-01,记,2,1122,应收账款,销售,100,,甲"
    ))]);
    for end in ["2025-01-31","2025-12-31"] {
        let err = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":end,"includeBills":true})).unwrap_err();
        assert!(err.to_string().contains("余额不足"));
    }
}

#[test]
fn 导入事务失败原有效结果仍能查补导重导成功后清空() {
    let mut c = fresh();
    let base = "202501,2025-01-10,记,1,1122,应收账款,销售,100,,甲";
    save(&mut c, vec![journal(base)]);
    let a = json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31"});
    for (mode, body) in [("补新","202601,2026-01-10,记,2,1122,应收账款,销售,10,,甲"),("更新",base)] {
        let done = publish(&mut c, &a).unwrap();
        let rid = &done["resultId"];
        let q = json!({"view":"parties","resultId":rid});
        let before = query(&c,&q).unwrap();
        assert_eq!(before["totals"]["closing"],"100.0000");
        let mut batch = Batch::new(&c, vec![journal(body)]).unwrap();
        batch.preview(&mut c).unwrap();
        c.execute_batch("CREATE TEMP TRIGGER 阻止提交 BEFORE INSERT ON history BEGIN SELECT RAISE(ABORT,'核验回滚'); END;").unwrap();
        assert!(batch.commit(&mut c,mode).unwrap_err().to_string().contains("核验回滚"));
        assert_eq!(query(&c,&q).unwrap(),before);
        c.execute_batch("DROP TRIGGER 阻止提交").unwrap();
        batch.commit(&mut c,mode).unwrap();
        assert_eq!(query(&c,&json!({"view":"status"})).unwrap()["state"],"not_calculated");
        assert!(query(&c,&q).is_err());
    }
}

#[test]
fn 直接试算查询不得绕过算法版本校验() {
    let mut c = fresh();
    save(&mut c, vec![journal("202601,2026-01-10,记,1,1122,应收账款,销售,100,,甲")]);
    let mut calc = calculate_typed_cancellable(&c, &json!({"startDate":"2026-01-01","cutoffDate":"2026-12-31"}), &|| false).unwrap();
    let p = &mut calc.sections[0];
    p.header.as_mut().unwrap().version = "2.2.0-1".into();
    for view in ["status","subjects","parties","sources","reconcile","reviews"] {
        let a = json!({"source":"trial","view":view,"code":"1122"});
        for result in [query::run(&c,&a,Some(p)),query::run_payload(&c,&a,p,true,false)] {
            let err = result.err().expect("旧试算仍能查询").to_string();
            assert!(err.contains("重新计算") && err.contains("版本"),"{view} {err}");
        }
    }
}

#[test]
fn 票据列标商承但原科目银行承兑仍须确认() {
    let mut c = fresh();
    save(&mut c, vec![sheet("序时账", concat!(
        "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,票据类型\n",
        "202501,2025-01-01,记,1,1122,应收账款,挂账,100,,甲,\n",
        "202502,2025-02-01,记,2,1122,应收账款,结算,,100,甲,\n",
        "202502,2025-02-01,记,2,1121,应收票据银行承兑,收票,100,,甲,商承"
    ))]);
    let x = calculate(&c,&json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31","includeBills":true})).unwrap();
    assert_eq!(x["pending"].as_array().unwrap().len(),1);
    let reason = x["pending"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("银行承兑") && reason.contains("商承"));
}

#[test]
fn 匿名分支改名后仍不跨科目暂估承接() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202401,2024-01-01,记,1,220201,应付账款暂估,暂估,,100,\n",
        "202501,2025-01-01,记,2,220201,应付账款更名,冲回暂估,100,,,\n",
        "202501,2025-01-01,记,2,220202,应付账款正式,收到发票正式入账,,100,"
    ))]);
    let x = calculate(&c,&json!({"startDate":"2024-01-01","cutoffDate":"2025-12-31"})).unwrap();
    assert!(x["records"].as_array().unwrap().iter().all(|r| r["status"]!="已承接"));
    let r=&x["results"][0];
    assert!(r["unit"].as_str().unwrap().starts_with("无辅助 · "));
    assert_eq!(r["entries"][0]["source_date"],"2025-01-01");
}

#[test]
fn 五丙_b1_期初双票按号兑付() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "辅助余额",
                concat!(
                    "期间,科目编码,科目名称,客户,票据号,期初余额,借方发生额,贷方发生额,期末余额\n",
                    "202501,112101,应收票据商业承兑,甲,A01,70,,,70\n",
                    "202501,112101,应收票据商业承兑,甲,A02,30,,,30"
                ),
            ),
            sheet(
                "序时账",
                concat!(
                    "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,票据号\n",
                    "202502,2025-02-01,记,1,112101,应收票据商业承兑,兑付,,30,甲,A02\n",
                    "202503,2025-03-01,记,2,112101,应收票据商业承兑,兑付,,50,甲,A01"
                ),
            ),
        ],
    );
    let a = json!({"startDate":"2025-01-01","cutoffDate":"2025-03-31","includeBills":true});
    let x = calculate(&c, &a).unwrap();
    assert_eq!(x["results"][0]["closing"], 20_0000);
    assert_eq!(x["results"][0]["entries"][0]["batch"], "期初:0:0");
    assert!(!x.to_string().contains("无票号"));
    c.execute("UPDATE entries SET cr=310000 WHERE k='J' AND no='1'", [])
        .unwrap();
    let err = calculate(&c, &a).unwrap_err();
    assert!(err.to_string().contains("余额不足"), "{err}");
}

#[test]
fn 五丙_b2_非标一级与原码查询() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(concat!(
            "202501,2025-01-10,记,1,113101,应收股利,股利,100,,丁\n",
            "202501,2025-01-11,记,2,122101,其他应收款,其他,30,,丁"
        ))],
    );
    publish(
        &mut c,
        &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31",
        "subjectScope":[{"level":"1131","category":"其他应收款"}]}),
    )
    .unwrap();
    let st = query(&c, &json!({"view":"status","code":"1131"})).unwrap();
    assert!(st["subjects"].as_array().unwrap().contains(&json!("1131")));
    for (view, code) in [
        ("subjects", "1131"),
        ("parties", "1131"),
        ("sources", "1131"),
        ("sources", "113101"),
    ] {
        let x = query(&c, &json!({"view":view,"code":code})).unwrap();
        assert_eq!(x["rows"].as_array().unwrap().len(), 1, "{view}");
        assert_eq!(
            x["rows"][0][if view == "sources" { "amount" } else { "closing" }],
            "100.0000"
        );
    }
}

#[test]
fn 五丙_b3_未填项目与跨年客商统一核销() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "辅助余额",
                concat!(
                    "期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n",
                    "202501,1122,应收账款,甲,,60,,,60\n",
                    "202501,1122,应收账款,甲,A,40,,,40"
                ),
            ),
            sheet(
                "序时账",
                concat!(
                    "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,部门\n",
                    "202601,2026-01-03,记,1,1122,应收账款,收款,,80,甲,财务部"
                ),
            ),
        ],
    );
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2026-01-31"})).unwrap();
    assert_eq!(x["results"].as_array().unwrap().len(), 1);
    assert_eq!(x["results"][0]["unit"], "甲");
    assert_eq!(x["results"][0]["closing"], 20_0000);
}

#[test]
fn 五丙_b4_暂估双原码与正式期初() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            aux(concat!(
                "202501,220201,应付账款暂估材料,甲,-30,,,-30\n",
                "202501,220202,应付账款暂估设备,甲,-70,,,-70\n",
                "202501,220203,应付账款,甲,-10,,,-10"
            )),
            journal(concat!(
                "202502,2025-02-01,记,1,220202,应付账款暂估设备,冲回暂估,70,,甲\n",
                "202502,2025-02-01,记,1,220203,应付账款,收到发票转正式,,70,甲\n",
                "202503,2025-03-01,记,2,220201,应付账款暂估材料,冲回暂估,30,,甲\n",
                "202503,2025-03-01,记,2,220203,应付账款,收到发票转正式,,30,甲"
            )),
        ],
    );
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31"})).unwrap();
    assert_eq!(x["results"].as_array().unwrap().len(), 1);
    let entries = x["results"][0]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "{entries:?}");
    for (i, n) in [30, 70, 10].into_iter().enumerate() {
        let e = entries
            .iter()
            .find(|e| e["batch"] == format!("期初:{i}:0"))
            .unwrap();
        assert_eq!(e["amount"], n * 10000);
        assert_eq!(e["days"], 364);
    }
    assert_eq!(x["pending"], json!([]));
    for (i, code) in ["220201", "220202", "220203"].iter().enumerate() {
        let e = entries.iter().find(|e| e["raw_code"] == *code).unwrap();
        assert_eq!(e["continuity_parts"].as_array().unwrap().is_empty(), i == 2);
    }
}

#[test]
fn 五丙_m3_调整期不能配对正常期票据() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(concat!(
            "202501,2025-01-01,记,1,1122,应收账款,赊销,100,,甲\n",
            "202512,2025-12-31,记,2,1122,应收账款,收票,,100,甲\n",
            "202513,2025-12-31,记,2,1121,应收票据,商业承兑,100,,甲"
        ))],
    );
    let x = calculate(
        &c,
        &json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31","includeBills":true}),
    )
    .unwrap();
    assert_eq!(x["results"][0]["entries"][0]["source_date"], "2025-12-31");
    assert_eq!(x["records"], json!([]));
}

#[test]
fn 五丙_m5_试算按自身票据范围及期间核实() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(concat!(
            "202501,2025-01-10,记,1,1122,应收账款,销售,50,,甲\n",
            "202502,2025-02-01,记,2,1121,应收票据,银行承兑,50,,甲\n",
            "202502,2025-02-01,记,2,1122,应收账款,银行承兑,,50,甲"
        ))],
    );
    let a = json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31","includeBills":true});
    publish(&mut c, &a).unwrap();
    let r = query(&c, &json!({"view":"reviews"})).unwrap();
    save_review(
        &c,
        &json!({"id":r["pending"][0]["id"],"decision":"承接原款","basis":"已核实"}),
    )
    .unwrap();
    let t = calculate(
        &c,
        &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31",
        "includeBills":false,"subjectScope":[{"level":"1131","category":"其他应收款"}]}),
    )
    .unwrap();
    let r = query(&c, &json!({"view":"reviews","source":"trial","trial":t})).unwrap();
    assert_eq!(r["records"][0]["status"], "期外未参与");
    let calc = Calculated::from_json(&json!({}), &t).unwrap();
    let direct = query::run_payload(&c, &json!({"view":"reviews"}), &calc.sections[0], true, false).unwrap();
    assert_eq!(direct["records"][0]["status"], "期外未参与");
    assert_eq!(direct["rows"], direct["records"]);
}

#[test]
fn 五丙_m9_试算分档上下界() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal("202501,2025-01-10,记,1,1122,应收账款,销售,50,,甲")],
    );
    for (limits, ok) in [
        (vec![], true),
        (vec![1, 36500], true),
        (vec![0], false),
        (vec![36501], false),
    ] {
        let x = calculate(
            &c,
            &json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31","limitsDays":limits}),
        );
        assert_eq!(x.is_ok(), ok, "{limits:?}");
    }
}
