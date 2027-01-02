// 取数与输入存储测试：全部以真实账套导入（importer Batch）驱动，不按模拟表断言。
// 覆盖：1月1日年初口径、月中起算加起算日前分录、跨年按日历回退、末级与父级控制数、
// 无分户余额的科目级原户、调整期按发生日取舍、票据开关控制期初、同名异户不合并、
// 身份歧义保留独立原户、金额溢出明确报错、期初分配跨条件不照搬、同条件保存不清结果。

use super::*;
use crate::aging::{
    allocation_check, calculate, publish, query, revision, save_allocations, save_settings,
};
use crate::importer::{Batch, read::Sheet};
use rusqlite::Connection;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn path(ext: &str) -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "账龄取数测试-{}-{}-{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        ext
    ))
}

fn fresh() -> Connection {
    crate::db::open(&path("auditbook")).unwrap()
}

fn sheet(file: &str, s: &str) -> Sheet {
    Sheet {
        file: file.into(),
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

fn part_of(open: &DayOpen, code: &str, unit: &str) -> i64 {
    *open.parts.get(&(code.to_owned(), unit.to_owned())).unwrap_or(&0)
}

fn ins_b(c: &Connection, p: i64, code: &str, name: &str, opening: i64, dr: i64, cr: i64, closing: i64) {
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,code,name,opening,dr,cr,closing,dims)
         VALUES('B',?1,?1,?1,?2,?3,?4,?5,?6,?7,'')",
        rusqlite::params![p, code, name, opening, dr, cr, closing],
    )
    .unwrap();
}

fn ins_h(
    c: &Connection,
    p: i64,
    code: &str,
    name: &str,
    dims: &str,
    opening: i64,
    dr: i64,
    cr: i64,
    closing: i64,
) {
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,code,name,opening,dr,cr,closing,dims)
         VALUES('H',?1,?1,?1,?2,?3,?4,?5,?6,?7,?8)",
        rusqlite::params![p, code, name, opening, dr, cr, closing, dims],
    )
    .unwrap();
}

#[allow(clippy::too_many_arguments)]
fn ins_j(
    c: &Connection,
    p: i64,
    day: &str,
    word: &str,
    no: &str,
    code: &str,
    name: &str,
    memo: &str,
    dr: i64,
    cr: i64,
    dims: &str,
) {
    let v = if no.is_empty() {
        String::new()
    } else {
        format!("{day}:{word}:{no}")
    };
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,day,word,no,v,code,name,memo,dr,cr,dims,enabled)
         VALUES('J',?1,?1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'1')",
        rusqlite::params![p, day, word, no, v, code, name, memo, dr, cr, dims],
    )
    .unwrap();
}

/// 1月1日年初口径：1月表 firstp==202501 的期初列即年初数。
#[test]
fn 年初起算取一月期初() {
    let mut c = fresh();
    save(&mut c, vec![aux("202501,1122,应收账款,乙,60,,,60")]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "乙"), 60_0000);
    // 截止 2025-06-30：期初层 180 天，仍在第一档。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-06-30"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "乙").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 60_0000);
    assert_eq!(r["entries"][0]["days"].as_i64().unwrap(), 180);
    assert_eq!(r["entries"][0]["bucket"].as_i64().unwrap(), 0);
}

/// 月中起算：日初=月初余额+本月起算日前分录；起算日当天及以后的发生在期间内另算。
/// 旧实现漏加 6/1–6/14 发生，期末会把这 14 天净发生算丢。
#[test]
fn 月中起算补起算日前分录() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202506,1122,应收账款,甲,100,,,100"),
        journal(concat!(
            "202506,2025-06-03,记,1,1122,应收账款,赊销,40,,甲\n",
            "202506,2025-06-03,记,1,1001,银行存款,收款,,40,\n",
            "202506,2025-06-20,记,2,1122,应收账款,赊销,50,,甲\n",
            "202506,2025-06-20,记,2,6001,主营业务收入,销售,,50,"
        )),
    ]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-06-15", &aliases).unwrap();
    // 6月1日月初 100 + 6/3 借 40 = 起算日零时 140；6/20 不计入日初。
    assert_eq!(part_of(&open, "1122", "甲"), 140_0000);
    let x = calculate(&c, &json!({"startDate": "2025-06-15", "cutoffDate": "2025-06-30"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 190_0000, "100+40+50，不得漏 6/3 的 40");
    // 期初层 140 计龄起点 6/15（15 天）；6/20 新层 10 天，两批都在第一档。
    let es = r["entries"].as_array().unwrap();
    assert_eq!(es.len(), 2);
    assert_eq!(es.iter().map(|e| e["amount"].as_i64().unwrap()).sum::<i64>(), 190_0000);
    assert!(es.iter().all(|e| e["bucket"].as_i64().unwrap() == 0));
    // 期初当天发生的分录属于期间，不进日初。
    let open1 = day_open(&c, "2025-06-20", &aliases).unwrap();
    assert_eq!(part_of(&open1, "1122", "甲"), 140_0000 + 0, "6/20 当天分录不在 6/20 零时日初内");
}

/// 跨年：起算 2025-01-01 时上月是 2024-12（按日历回退，不用 YYYYMM-1），
/// 取 12 月期末作年初；缺 12 月表时明确列缺口，不跳到别期。
#[test]
fn 跨年取上月期末() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202412,1122,应收账款,甲,80,,,100"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-05,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "甲"), 100_0000, "年初=上年12月期末");
    // 日初不借起算月发生：1/5 的 20 不在日初内。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["opening"].as_i64().unwrap(), 100_0000);
    assert_eq!(r["closing"].as_i64().unwrap(), 120_0000);
    let e = r["entries"].as_array().unwrap();
    assert_eq!(e[0]["days"].as_i64().unwrap(), 30);
}

/// 序时账读入契约：借贷金额列单边空白属于“未发生的一边”，按 0 读入；
/// 红字负数原样保留；空白余额/控制数仍按原有口径列缺口，不在这里补零。
#[test]
fn 序时账空借空贷与红字负数() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202501,1122,应收账款,甲,100,,,100"),
        journal(concat!(
            "202501,2025-01-10,记,1,1122,应收账款,赊销,40,,甲\n",
            "202501,2025-01-10,记,1,1001,银行存款,收款,,40,\n",
            "202501,2025-01-15,记,2,1122,应收账款,收款,,30,甲\n",
            "202501,2025-01-15,记,2,1001,银行存款,收款,30,,\n",
            "202501,2025-01-20,记,3,1122,应收账款,红冲赊销,-10,,甲\n",
            "202501,2025-01-20,记,3,1001,银行存款,红冲收款,,-10,\n",
            "202501,2025-01-25,记,4,1122,应收账款,红冲收款,,-15,甲\n",
            "202501,2025-01-25,记,4,1001,银行存款,红冲收款,-15,,"
        )),
    ]);
    let input = build(&c, "2025-01-01", "2025-01-31", &[365, 730, 1095, 1460, 1825], false, &[], &[]).unwrap();
    let rows: Vec<_> = input.journal.iter().filter(|r| r.code == "1122").collect();
    assert_eq!(rows.len(), 4, "{:?}", input.journal);
    assert_eq!((rows[0].debit, rows[0].credit), (40_0000, 0), "空贷方按 0 读入");
    assert_eq!((rows[1].debit, rows[1].credit), (0, 30_0000), "空借方按 0 读入");
    assert_eq!((rows[2].debit, rows[2].credit), (-10_0000, 0), "红字借方负数原样保留");
    assert_eq!((rows[3].debit, rows[3].credit), (0, -15_0000), "红字贷方负数原样保留");
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["opening"].as_i64().unwrap(), 100_0000);
    assert_eq!(r["closing"].as_i64().unwrap(), 115_0000, "100+40-30-10+15");
}

/// 末级与父级：控制数按行级依据各编码单列，分户挂在末级并与末级控制数核平；
/// 父级不与分户相加，也不因父级有控制数而丢末级分户。
#[test]
fn 末级分户与父级控制数() {
    let mut c = fresh();
    save(&mut c, vec![
        balance(concat!(
            "202501,1122,应收账款,100,,,100\n",
            "202501,112201,应收账款—A,100,,,100"
        )),
        aux(concat!(
            "202501,112201,应收账款—A,甲,60,,,60\n",
            "202501,112201,应收账款—A,乙,40,,,40"
        )),
    ]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(open.controls.get("1122"), Some(&(100_0000, 0)));
    assert_eq!(open.controls.get("112201"), Some(&(100_0000, 0)));
    assert_eq!(part_of(&open, "112201", "甲"), 60_0000);
    assert_eq!(part_of(&open, "112201", "乙"), 40_0000);
    assert!(open.gaps.is_empty(), "分户合计与末级控制数核平：{:?}", open.gaps);
    // 汇总仍归集到八类：甲、乙各 60/40，父级不重复计入。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-06-30"})).unwrap();
    let rows = x["results"].as_array().unwrap();
    assert_eq!(rows.iter().filter(|r| r["code"] == "1122").count(), 2);
    assert_eq!(
        rows.iter().map(|r| r["closing"].as_i64().unwrap()).sum::<i64>(),
        100_0000
    );
}

/// 无分户余额：只有科目控制数、无辅助分户时，按原科目匿名户（无辅助 · 原科目）带入，不丢余额。
#[test]
fn 无分户余额保留科目级原户() {
    let mut c = fresh();
    save(&mut c, vec![balance("202501,1122,应收账款,100,,,100")]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "无辅助 · 应收账款"), 100_0000);
    assert_eq!(part_of(&open, "1122", "（未填明细）"), 0);
    assert!(open.gaps.is_empty(), "科目级原户与控制数自核平：{:?}", open.gaps);
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-06-30"})).unwrap();
    let r = &x["results"].as_array().unwrap()[0];
    assert_eq!(r["unit"], "无辅助 · 应收账款");
    assert_eq!(r["closing"].as_i64().unwrap(), 100_0000);
}

/// 调整期：分录取舍按发生日期，不按 YYYYMM 数字段；截止日前的调整期分录计入，
/// 截止日之后的不借。缺日期的分录明确报错。
#[test]
fn 调整期按发生日取舍() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202512,1122,应收账款,甲,30,,,70"),
        journal(concat!(
            "202512,2025-12-20,记,1,1122,应收账款,赊销,40,,甲\n",
            "202512,2025-12-20,记,1,6001,主营业务收入,销售,,40,\n",
            "202513,2025-12-31,记,2,1122,应收账款,补计,10,,甲\n",
            "202513,2025-12-31,记,2,6001,主营业务收入,补计,,10,"
        )),
    ]);
    let x = calculate(&c, &json!({"startDate": "2025-12-01", "cutoffDate": "2025-12-31"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 80_0000, "30+40+10，含 12/31 调整期分录");
    let y = calculate(&c, &json!({"startDate": "2025-12-01", "cutoffDate": "2025-12-30"})).unwrap();
    let r2 = y["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r2["closing"].as_i64().unwrap(), 70_0000, "截止 12/30 不含 12/31 调整期分录");
}

/// 票据开关同样控制期初：默认不纳入票据分户；开启后单列。
#[test]
fn 票据开关控制期初() {
    let mut c = fresh();
    save(&mut c, vec![aux(concat!(
        "202501,1121,应收票据,票据户,50,,,50\n",
        "202501,1122,应收账款,甲,30,,,30"
    ))]);
    let off = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-06-30"})).unwrap();
    assert!(off["results"].as_array().unwrap().iter().all(|r| r["code"] != "1121"));
    let on = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-06-30", "includeBills": true})).unwrap();
    let bill = on["results"].as_array().unwrap().iter().find(|r| r["code"] == "1121").expect("开启后票据期初单列");
    assert_eq!(bill["closing"].as_i64().unwrap(), 50_0000);
}

/// 同名异户：辅助编码不同的两个“甲”不合并；身份歧义（多客商维度或项目维度）
/// 保留维度原貌独立原户，不参与归并、不跨户轧差。
#[test]
fn 同名异户与身份歧义() {
    // 纯函数：身份识别规则。
    let id = party_of("客户:01 甲", "", "", 2025).unwrap();
    assert_eq!(id.raw, "01 甲");
    assert_eq!(id.key, "2025:客户:01 甲");
    let alias: std::collections::HashMap<String, (String, String)> =
        [( "2025:客户:01 甲".to_owned(), (String::new(), "甲公司".to_owned()))]
            .into_iter()
            .collect();
    assert_eq!(apply_aliases(Some(id), &alias).unit, "甲公司");
    // 多客商维度：不并入归并键，按原貌独立成户。
    let amb = party_of("客户:甲；供应商:乙", "", "", 2025).unwrap();
    assert!(amb.key.starts_with("2025#"));
    assert_eq!(apply_aliases(Some(amb), &alias).unit, "客户:甲；供应商:乙");
    // 项目维度不是客商：独立原户，不冒充客户。
    let proj = party_of("项目:工程A", "", "", 2025).unwrap();
    assert_eq!(proj.unit, "项目:工程A");
    // 无维度回退客商列；全空为未填明细。
    assert_eq!(party_of("", "丙", "", 2025).unwrap().raw, "丙");
    assert_eq!(apply_aliases(None, &alias).unit, "（未填明细）");

    // 真实导入：01 甲与 02 甲各成一户。
    let mut c = fresh();
    save(&mut c, vec![aux(concat!(
        "202501,1122,应收账款,01 甲,60,,,60\n",
        "202501,1122,应收账款,02 甲,40,,,40"
    ))]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "01 甲"), 60_0000);
    assert_eq!(part_of(&open, "1122", "02 甲"), 40_0000);
    assert_eq!(open.parts.len(), 2, "同名不同编码不合并");
}

/// 金额溢出：日初滚算超出上限时明确报错，不得 unwrap_or(0) 或静默截断。
#[test]
fn 金额溢出明确报错() {
    let mut c = fresh();
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,code,name,dr,cr,opening,dims)
         VALUES('B',202501,202501,202501,'1122','应收账款',NULL,NULL,9223372036854775807,'')",
        [],
    )
    .unwrap();
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,code,name,day,dr,cr,dims)
         VALUES('J',202501,202501,202501,'1122','应收账款','2025-01-01',1,0,'')",
        [],
    )
    .unwrap();
    let aliases = std::collections::HashMap::new();
    // 1 月 2 日起算：日初=1月1日期初 MAX + 1月1日借方 1，超出上限必须报错。
    let err = day_open(&c, "2025-01-02", &aliases).unwrap_err();
    assert!(err.to_string().contains("上限"), "{err}");
}

/// 期初分配跨条件不照搬：改起算日或档位定义后旧分配不套用并提示；
/// 切回相同条件且账面核平才可复用；分档合计与账面不平的不套用。
#[test]
fn 期初分配跨条件不照搬() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202501,1122,应收账款,甲,100,,,100"),
        journal(concat!(
            "202501,2025-01-10,记,1,1122,应收账款,赊销,10,,甲\n",
            "202501,2025-01-10,记,1,6001,主营业务收入,销售,,10,"
        )),
    ]);
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    })).unwrap();
    let alloc = json!([{
        "code": "1122", "unit": "甲", "direction": "debit",
        "buckets": [60_0000, 40_0000, 0, 0, 0, 0], "source": "手工",
        "file": "", "sheet": "", "row": 0
    }]);
    save_allocations(&c, &alloc).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 1, "与当前账面核平的分配可用");
    assert!(notes.is_empty(), "{notes:?}");
    // 改起算日：旧分配不套用。
    save_settings(&c, &json!({
        "startDate": "2025-02-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    })).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|s| s.contains("起算日")), "{notes:?}");
    // 切回原起算日：与账面逐户核平的分配可复用。
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    })).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 1, "{notes:?}");
    // 档位定义改变：不套用。
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [100, 200]
    })).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|s| s.contains("档位")), "{notes:?}");
    // 计算时列数不符或合计不平会被明确拒绝。
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    })).unwrap();
    save_allocations(&c, &json!([{
        "code": "1122", "unit": "甲", "direction": "debit",
        "buckets": [50_0000, 30_0000, 0, 0, 0, 0], "source": "手工",
        "file": "", "sheet": "", "row": 0
    }])).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty(), "合计 80 万与账面 100 万不平，不套用");
    assert!(notes.iter().any(|s| s.contains("不平")), "{notes:?}");
}

/// 同条件保存不丢结果：设置、分配、判断保存相同内容时不递增修订号、不清结果。
#[test]
fn 相同内容保存不清结果() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202501,2025-01-10,记,1,1122,应收账款,赊销,100,,己\n",
        "202501,2025-01-10,记,1,6001,主营业务收入,销售,,100,"
    ))]);
    let a = json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31"});
    let x = publish(&mut c, &a).unwrap();
    let id1 = x["resultId"].as_str().unwrap().to_owned();
    let s = json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    });
    save_settings(&c, &s).unwrap();
    let rev = revision(&c).unwrap();
    save_settings(&c, &s).unwrap();
    assert_eq!(revision(&c).unwrap(), rev, "相同设置不改修订号");
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "not_calculated");
    save_allocations(&c, &json!([])).unwrap();
    let rev2 = revision(&c).unwrap();
    save_allocations(&c, &json!([])).unwrap();
    assert_eq!(revision(&c).unwrap(), rev2, "相同分配不改修订号");
    // 重算后编号变化；同条件重复计算内容一致时重新保存有新编号。
    let x2 = publish(&mut c, &a).unwrap();
    assert_ne!(x2["resultId"].as_str().unwrap(), id1);
    assert_eq!(query(&c, &json!({"view": "status"})).unwrap()["state"], "ready");
}

/// 默认起止日含余额表年份：仅导入更早年度余额表时，起点不晚于余额表年度。
#[test]
fn 默认起点含余额表年份() {
    let mut c = fresh();
    save(&mut c, vec![
        aux("202301,1122,应收账款,甲,100,,,100"),
        journal(concat!(
            "202501,2025-01-10,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-10,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let (start, end) = default_dates(&c).unwrap();
    assert_eq!(start, "2023-01-01", "最早年份含余额表");
    assert_eq!(end, "2025-01-10", "截止日为最后可用日");
}

/// 未提供日期的序时分录明确报错，不静默丢行。
#[test]
fn 缺日期分录明确报错() {
    let mut c = fresh();
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,code,name,day,dr,cr,dims)
         VALUES('J',202501,202501,202501,'1122','应收账款','',50,0,'')",
        [],
    )
    .unwrap();
    let aliases = std::collections::HashMap::new();
    let err = day_open(&c, "2025-01-01", &aliases).unwrap_err();
    assert!(err.to_string().contains("日期"), "{err}");
}

/// 期初分配：父级归集码可配末级辅助户，末级码也可结算到归集期初；反向贷余按
/// 账面方向套用，方向相反、分档合计与账面不平的直接计算同样不套用并列明原因。
#[test]
fn 期初分配父级末级与反向余额() {
    let mut c = fresh();
    save(&mut c, vec![aux("202501,112201,应收账款—A,甲,100,,,100")]);
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    }))
    .unwrap();
    let s = crate::aging::input::settings(&c).unwrap().unwrap();
    let alloc = |code: &str, dir: &str, buckets: Vec<i64>| {
        json!([{
            "code": code, "unit": "甲", "direction": dir,
            "buckets": buckets, "source": "手工", "file": "", "sheet": "", "row": 0
        }])
    };
    // 末级码填写：H 为 112201，分配也填 112201。
    save_allocations(&c, &alloc("112201", "debit", vec![60_0000, 40_0000, 0, 0, 0, 0])).unwrap();
    let allocs = crate::aging::input::allocations(&c).unwrap();
    assert_eq!(allocs.len(), 1, "末级码分配应可用");
    let x = build(&c, &s.start_date, &s.cutoff_date, &s.limits_days, false, &s.subject_scope, &allocs).unwrap();
    let row = x.opening.iter().find(|r| r.code == "1122" && r.unit == "甲").unwrap();
    assert_eq!(row.buckets, vec![60_0000, 40_0000, 0, 0, 0, 0]);
    // 父级归集码填写：H 仍是 112201，填 1122 也不得判无此分户。
    save_allocations(&c, &alloc("1122", "debit", vec![70_0000, 30_0000, 0, 0, 0, 0])).unwrap();
    let allocs = crate::aging::input::allocations(&c).unwrap();
    assert_eq!(allocs.len(), 1, "父级归集码分配应可用");
    let x = build(&c, &s.start_date, &s.cutoff_date, &s.limits_days, false, &s.subject_scope, &allocs).unwrap();
    let row = x.opening.iter().find(|r| r.code == "1122" && r.unit == "甲").unwrap();
    assert_eq!(row.buckets, vec![70_0000, 30_0000, 0, 0, 0, 0]);
    // 方向相反：不套用并提示方向。
    save_allocations(&c, &alloc("1122", "credit", vec![60_0000, 40_0000, 0, 0, 0, 0])).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|n| n.contains("方向")), "{notes:?}");
    // 合计与账面不平：输入核对与直接 build 都不套用，不能只看列数。
    save_allocations(&c, &alloc("1122", "debit", vec![50_0000, 30_0000, 0, 0, 0, 0])).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|n| n.contains("不平")), "{notes:?}");
    let bad: Vec<crate::aging::input::Allocation> = serde_json::from_value(
        alloc("1122", "debit", vec![50_0000, 30_0000, 0, 0, 0, 0]),
    )
    .unwrap();
    let x = build(&c, &s.start_date, &s.cutoff_date, &s.limits_days, false, &s.subject_scope, &bad).unwrap();
    let row = x.opening.iter().find(|r| r.code == "1122" && r.unit == "甲").unwrap();
    assert!(row.buckets.is_empty(), "合计不平不得套用");
    assert!(x.notes.iter().any(|n| n.contains("不符")), "{:?}", x.notes);

    // 反向余额：1122 贷余 50，填 credit 才能套用，且 build 必须按账面贷方方向匹配。
    let mut r = fresh();
    save(&mut r, vec![aux("202501,1122,应收账款,甲,-50,,,-50")]);
    save_settings(&r, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    }))
    .unwrap();
    let s2 = crate::aging::input::settings(&r).unwrap().unwrap();
    save_allocations(&r, &alloc("1122", "credit", vec![30_0000, 20_0000, 0, 0, 0, 0])).unwrap();
    let allocs = crate::aging::input::allocations(&r).unwrap();
    assert_eq!(allocs.len(), 1, "反向户 credit 分配应可用");
    let y = build(&r, &s2.start_date, &s2.cutoff_date, &s2.limits_days, false, &s2.subject_scope, &allocs).unwrap();
    let row = y.opening.iter().find(|r| r.code == "1122" && r.unit == "甲").unwrap();
    assert_eq!(row.credit, 50_0000);
    assert_eq!(row.buckets, vec![30_0000, 20_0000, 0, 0, 0, 0]);
    save_allocations(&r, &alloc("1122", "debit", vec![30_0000, 20_0000, 0, 0, 0, 0])).unwrap();
    let (kept, notes) = allocation_check(&r).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|n| n.contains("方向")), "{notes:?}");
}

/// 核实记录：camelCase 字段可解析；证据按“凭证字-号/日期/方向/金额/客商”定位，
/// 重导后行号变化仍能唯一找回，票面或日期变更、行号消失则转待核实而不整体报错。
#[test]
fn 核实证据按票面定位不按旧行号() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202505,2025-05-31,记,1,1122,应收账款,转出,,100,甲\n",
        "202505,2025-05-31,记,2,1221,其他应收款,转入,100,,乙"
    ))]);
    let src_id: i64 = c.query_row("SELECT id FROM entries WHERE k='J' AND code='1122'", [], |r| r.get(0)).unwrap();
    let dst_id: i64 = c.query_row("SELECT id FROM entries WHERE k='J' AND code='1221'", [], |r| r.get(0)).unwrap();
    let review: crate::aging::input::Review = serde_json::from_value(json!({
        "id": "往来:1:2:1", "kind": "转户确认", "sourceRow": 999, "targetRow": 888,
        "amount": "100.0000", "basis": "三方协议", "decision": "承接原款"
    }))
    .unwrap();
    let ev: crate::aging::input::ReviewEvidence = serde_json::from_value(json!({
        "srcVoucher": "记-1", "srcDate": "2025-05-31", "srcDir": "贷",
        "srcAmount": 100_0000, "srcParty": "甲",
        "dstVoucher": "记-2", "dstDate": "2025-05-31", "dstDir": "借",
        "dstAmount": 100_0000, "dstParty": "乙"
    }))
    .unwrap();
    crate::aging::input::save_review_with_evidence(&c, &review, &ev).unwrap();
    let rev = revision(&c).unwrap();
    // 相同决定与相同证据重复保存：不改修订号。
    crate::aging::input::save_review_with_evidence(&c, &review, &ev).unwrap();
    assert_eq!(revision(&c).unwrap(), rev, "相同证据重复保存不应增加修订");
    let eff = crate::aging::input::effective_reviews(&c).unwrap();
    assert_eq!(eff.len(), 1);
    assert_eq!((eff[0].source_row, eff[0].target_row), (src_id, dst_id));
    // 重导后行号变化：证据仍可唯一定位到新行号。
    c.execute("UPDATE entries SET id=id+100 WHERE k='J'", []).unwrap();
    let eff = crate::aging::input::effective_reviews(&c).unwrap();
    assert_eq!(eff.len(), 1);
    assert_eq!((eff[0].source_row, eff[0].target_row), (src_id + 100, dst_id + 100));
    // 重导导致行号变化并重新定位后，再保存同一判断与证据仍应去重，不追加记录、不改修订号。
    let rev_after = revision(&c).unwrap();
    crate::aging::input::save_review_with_evidence(&c, &review, &ev).unwrap();
    assert_eq!(revision(&c).unwrap(), rev_after, "重导定位后重复保存不应新增修订");
    assert_eq!(crate::aging::input::reviews(&c).unwrap().len(), 1);
    // 重导后同一行号对应的票面已变：证据不匹配，转待核实且有提示，不沿用旧决定。
    c.execute("UPDATE entries SET day='2025-06-30' WHERE k='J' AND code='1122'", []).unwrap();
    let (eff, notes) = crate::aging::input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty(), "票面日期变化不得沿用原判断");
    assert!(notes.iter().any(|n| n.contains("无法唯一定位")), "{notes:?}");
    // 行号消失（重导另一批序时账）：同样转待核实，不报错。
    c.execute("DELETE FROM entries WHERE k='J' AND code='1221'", []).unwrap();
    let (eff, notes) = crate::aging::input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty());
    assert!(!notes.is_empty());
}

/// 身份按原始辅助组合区分：客户与供应商同名不合户；员工类维度能命中归并键；
/// 客户+项目组合不压成客户名；跨年滚算余额与序时发生按同一归并户归集。
#[test]
fn 辅助组合身份与跨年别名() {
    // 同名异类：客户:甲 与 供应商:甲 各自成户。
    let mut c = fresh();
    save(&mut c, vec![sheet(
        "辅助余额",
        "期间,科目编码,科目名称,客户,供应商,期初余额,借方发生额,贷方发生额,期末余额\n\
         202501,1122,应收账款,甲,,60,,,60\n\
         202501,1122,应收账款,,甲,40,,,40",
    )]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "客户:甲"), 60_0000);
    assert_eq!(part_of(&open, "1122", "供应商:甲"), 40_0000);
    assert_eq!(part_of(&open, "1122", "甲"), 0, "同名异类不得合并为一个甲");
    // 员工维度：不再落入 # 键，能命中“年度:维度原貌”的归并。
    let mut e = fresh();
    save(&mut e, vec![sheet(
        "辅助余额",
        "期间,科目编码,科目名称,员工,期初余额,借方发生额,贷方发生额,期末余额\n\
         202501,1221,其他应收款,张三,70,,,70",
    )]);
    let id = party_of("员工:张三", "", "", 2025).unwrap();
    assert_eq!(id.key, "2025:员工:张三");
    let mut al = std::collections::HashMap::new();
    al.insert("2025:员工:张三".to_owned(), ("P1".to_owned(), "张三统一".to_owned()));
    let open = day_open(&e, "2025-01-01", &al).unwrap();
    assert_eq!(part_of(&open, "1221", "张三统一"), 70_0000);
    // 没有原表小计依据，三行都保留金额，唯一客商统一核销，等额巧合仍须核实。
    let mut m = fresh();
    save(&mut m, vec![sheet(
        "辅助余额",
        "期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n\
         202501,1122,应收账款,甲,,60,,,60\n\
         202501,1122,应收账款,甲,A/B,40,,,40\n\
         202501,1122,应收账款,甲,A/C,20,,,20",
    )]);
    let open = day_open(&m, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "甲"), 120_0000);
    assert_eq!(open.parts.len(), 1);
    let ids = &open.identities[&("1122".into(), "甲".into())];
    assert!(ids.contains("项目:A/B") && ids.contains("项目:A/C") && ids.contains("2025:客户:甲"));
    let (_, mnotes) = day_open_notes(&m, "2025-01-01", &aliases).unwrap();
    assert!(
        mnotes.iter().any(|n| n.contains("无法唯一判定") && n.contains("辅助小计")),
        "等额疑似小计须明确提示：{mnotes:?}"
    );
    let mx = calculate(&m, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(mx["preview"], json!(true), "无法唯一判定小计须核查预览，不得直接正式导出");
    // 跨年：H 行是 2024 键、J 行是 2025 键；只在 2024 年登记归并，两侧仍同户。
    let mut y = fresh();
    save(&mut y, vec![
        aux("202412,1122,应收账款,甲,100,,,100"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-05,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let mut aliases2 = std::collections::HashMap::new();
    aliases2.insert("2024:客户:甲".to_owned(), ("P2".to_owned(), "甲公司".to_owned()));
    let open = day_open(&y, "2025-01-01", &aliases2).unwrap();
    assert_eq!(part_of(&open, "1122", "甲公司"), 100_0000);
    // 真实 build 只认账套已确认的有效归并（config 财务分析），因此把同一条归并登记进账套。
    crate::db::put(
        &y,
        "财务分析",
        &json!({"aliases": [{"year": 2024, "type": "客户", "name": "甲", "id": "P2", "label": "甲公司"}]})
            .to_string(),
    )
    .unwrap();
    let input = build(&y, "2025-01-01", "2025-01-31", &[365, 730, 1095, 1460, 1825], false, &[], &[]).unwrap();
    assert!(input.opening.iter().all(|r| r.unit == "甲公司"), "{:?}", input.opening);
    assert!(input.journal.iter().all(|r| r.unit == "甲公司"), "{:?}", input.journal);
    assert_eq!(input.journal.len(), 1);
}

/// 年表/缺月日初不能静默当零：取不到余额依据的科目列入缺口并注明原因。
#[test]
fn 缺月与年表日初列缺口() {
    let aliases = std::collections::HashMap::new();
    // 仅导入 2025 年年度表（p=202512, firstp=202501），月中起算不能算出时点余额。
    let mut c = fresh();
    save(&mut c, vec![balance("2025,1122,应收账款,100,,,100")]);
    let (open, _) = day_open_notes(&c, "2025-03-15", &aliases).unwrap();
    assert!(open.parts.is_empty(), "{:?}", open.parts);
    assert!(open.gaps.iter().any(|(code, g)| code == "1122" && *g == 0), "{:?}", open.gaps);
    let pv = preview_json(&c, "2025-03-15").unwrap();
    let gap = pv["gaps"].as_array().unwrap().iter().find(|g| g["code"] == "1122").expect("应列缺口");
    assert_eq!(gap["gap"], "0.0000");
    assert!(gap["note"].as_str().unwrap().contains("缺日初余额依据"), "{gap}");
    // 只有 1 月表、缺 2 月表，取 3 月 1 日同样列缺口而非零。
    let mut d = fresh();
    save(&mut d, vec![aux("202501,1122,应收账款,甲,100,,,100")]);
    let (open, _) = day_open_notes(&d, "2025-03-01", &aliases).unwrap();
    assert!(open.parts.is_empty(), "{:?}", open.parts);
    assert!(open.gaps.iter().any(|(code, _)| code == "1122"), "{:?}", open.gaps);
}

/// 父级控制数按层级一次核对：B 仅有一级 1122=100，H 为两个末级叶 60+40，
/// 合计本已核平，不得逐叶对父级控制数重复比对制造假缺口。
#[test]
fn 父级控制数只核对一次() {
    let mut c = fresh();
    save(&mut c, vec![
        balance("202501,1122,应收账款,100,,,100"),
        aux(concat!(
            "202501,112201,应收账款—A,甲,60,,,60\n",
            "202501,112202,应收账款—B,乙,40,,,40"
        )),
    ]);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "112201", "甲"), 60_0000);
    assert_eq!(part_of(&open, "112202", "乙"), 40_0000);
    assert!(open.gaps.is_empty(), "父级控制数已与两个叶级分户合计核平：{:?}", open.gaps);
}

/// 辅助口径：row_role IS NULL 的辅助小计行须排除；多组 scope_group 只取唯一完整组，
/// 非完整覆盖或无法判定的整组退出并列缺口，不混算重复加总。
#[test]
fn 辅助小计与多组覆盖口径() {
    let aliases = std::collections::HashMap::new();
    // 辅助小计：客户:甲 一行 100 是客户+项目两明细 60+40 的小计，原表角色已明确
    // 标为小计（不是只凭金额相等猜测），不得与明细同时计入。
    let mut c = fresh();
    save(&mut c, vec![sheet(
        "辅助余额",
        "期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n\
         202501,1122,应收账款,甲,A,60,,,60\n\
         202501,1122,应收账款,甲,B,40,,,40\n\
         202501,1122,应收账款,甲,,100,,,100",
    )]);
    c.execute(
        "UPDATE entries SET row_role='辅助小计' WHERE k='H' AND dims='客户:甲'",
        [],
    )
    .unwrap();
    let (open, notes) = day_open_notes(&c, "2025-01-01", &aliases).unwrap();
    assert_eq!(open.parts.len(), 1);
    assert_eq!(part_of(&open, "1122", "甲"), 100_0000);
    let ids = &open.identities[&("1122".into(), "甲".into())];
    assert!(ids.contains("项目:A") && ids.contains("项目:B"));
    assert!(!ids.split(" | ").any(|id| id == "2025:客户:甲"));
    assert_eq!(part_of(&open, "1122", "客户:甲"), 0, "原表标为小计的行不得纳入分户");
    assert_eq!(open.parts.values().sum::<i64>(), 100_0000);
    assert!(!notes.iter().any(|n| n.contains("无法唯一判定")), "{notes:?}");

    // 多组 scope_group：一组完整、一组部分，只取完整组。
    let mut g = fresh();
    save(&mut g, vec![aux(concat!(
        "202501,1122,应收账款,甲,60,,,60\n",
        "202501,1122,应收账款,乙,40,,,40\n",
        "202501,1122,应收账款,丙,70,,,70"
    ))]);
    g.execute(
        "UPDATE entries SET row_role='辅助明细',
         scope_group=CASE WHEN dims='客户:丙' THEN '客户+项目' ELSE '客户' END,
         coverage=CASE WHEN dims='客户:丙' THEN '部分' ELSE '完整' END
         WHERE k='H' AND code='1122'",
        [],
    )
    .unwrap();
    let open = day_open(&g, "2025-01-01", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "甲"), 60_0000);
    assert_eq!(part_of(&open, "1122", "乙"), 40_0000);
    assert_eq!(part_of(&open, "1122", "丙"), 0, "部分覆盖组不得混入");
    // 两组都标完整则无法判定，整组退出并明确列缺口。
    g.execute(
        "UPDATE entries SET coverage='完整' WHERE k='H' AND code='1122' AND scope_group='客户+项目'",
        [],
    )
    .unwrap();
    let (open, notes) = day_open_notes(&g, "2025-01-01", &aliases).unwrap();
    assert!(open.parts.is_empty(), "多组均完整时整组退出：{:?}", open.parts);
    assert!(open.gaps.iter().any(|(code, _)| code == "1122"), "{:?}", open.gaps);
    assert!(notes.iter().any(|n| n.contains("多组")), "{notes:?}");
    // 唯一一组但覆盖不完整：同样退出并列缺口，不当作完整口径。
    g.execute("UPDATE entries SET scope_group='客户', coverage='部分' WHERE k='H'", []).unwrap();
    let open = day_open(&g, "2025-01-01", &aliases).unwrap();
    assert!(open.parts.is_empty());
    assert!(open.gaps.iter().any(|(code, _)| code == "1122"), "{:?}", open.gaps);
}

/// 无已存规则不得录入期初分配；换起算日或同列数换档界后，显式重填同额分配
/// 必须登记新条件（递增修订并更新适用条件），不能因金额列表相同跳过。
#[test]
fn 无设置分配与换条件重填登记() {
    let mut c = fresh();
    save(&mut c, vec![aux("202501,1122,应收账款,甲,100,,,100")]);
    let alloc = json!([{
        "code": "1122", "unit": "甲", "direction": "debit",
        "buckets": [60_0000, 40_0000, 0, 0, 0, 0], "source": "手工",
        "file": "", "sheet": "", "row": 0
    }]);
    let err = save_allocations(&c, &alloc).unwrap_err();
    assert!(err.to_string().contains("计算规则"), "{err}");
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [365, 730, 1095, 1460, 1825]
    }))
    .unwrap();
    save_allocations(&c, &alloc).unwrap();
    let rev1 = revision(&c).unwrap();
    assert_eq!(allocation_check(&c).unwrap().0.len(), 1);
    // 同列数但换档界：旧分配不套用；显式重填同额后应登记新档界。
    save_settings(&c, &json!({
        "startDate": "2025-01-01", "cutoffDate": "2025-12-31",
        "limitsDays": [100, 200, 300, 400, 500]
    }))
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|n| n.contains("档位")), "{notes:?}");
    let rev2 = revision(&c).unwrap();
    save_allocations(&c, &alloc).unwrap();
    assert!(revision(&c).unwrap() > rev2, "换档界后显式重填应登记新条件");
    assert_eq!(allocation_check(&c).unwrap().0.len(), 1);
    // 换起算日：旧分配不套用；显式重填同额后应登记新起算日。
    save_settings(&c, &json!({
        "startDate": "2025-02-01", "cutoffDate": "2025-12-31",
        "limitsDays": [100, 200, 300, 400, 500]
    }))
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty());
    assert!(notes.iter().any(|n| n.contains("起算日")), "{notes:?}");
    let rev3 = revision(&c).unwrap();
    save_allocations(&c, &alloc).unwrap();
    assert!(revision(&c).unwrap() > rev3, "换起算日后显式重填应登记新条件");
    assert_eq!(allocation_check(&c).unwrap().0.len(), 1);
    let (_, metas) = crate::aging::input::allocations_raw(&c).unwrap();
    assert_eq!(metas[0].start_date, "2025-02-01");
    assert!(rev1 > 0);
}

/// 月中新户仅有起算日前序时发生、无既有辅助余额时明确提示并列入缺口；
/// 12 月 31 日核对优先取本年 12 月期末，不被下一年年初数掩盖。
#[test]
fn 月中新户与年末日末核对() {
    let aliases = std::collections::HashMap::new();
    let mut c = fresh();
    save(&mut c, vec![
        aux("202501,1122,应收账款,甲,60,,,60"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,50,,乙\n",
            "202501,2025-01-05,记,1,6001,主营业务收入,销售,,50,"
        )),
    ]);
    let (open, notes) = day_open_notes(&c, "2025-01-15", &aliases).unwrap();
    assert_eq!(part_of(&open, "1122", "甲"), 60_0000);
    assert_eq!(part_of(&open, "1122", "乙"), 0, "无余额依据不得静默计入");
    assert!(open.gaps.iter().any(|(code, _)| code == "1122"), "{:?}", open.gaps);
    assert!(
        notes.iter().any(|n| n.contains("1122 乙") && n.contains("期初无法确定")),
        "{notes:?}"
    );

    let mut y = fresh();
    save(&mut y, vec![balance(concat!(
        "2025,1122,应收账款,100,0,0,100\n",
        "2026,1122,应收账款,200,0,0,200"
    ))]);
    let close = day_close(&y, "2025-12-31", &aliases).unwrap();
    assert_eq!(close.controls.get("1122"), Some(&(100_0000, 0)), "年末核对取本年期末");
    let next = day_open(&y, "2026-01-01", &aliases).unwrap();
    assert_eq!(next.controls.get("1122"), Some(&(200_0000, 0)));
}

/// 负数余额取负不得在 i64 内溢出：按 i128 计算后明确报超限。
#[test]
fn 负数余额取负溢出明确报错() {
    let mut c = fresh();
    c.execute(
        "INSERT INTO entries(k,p,firstp,cover,code,name,opening,dims)
         VALUES('H',202501,202501,202501,'1122','应收账款',-9223372036854775808,'客户:甲')",
        [],
    )
    .unwrap();
    let err = match build(
        &c,
        "2025-01-01",
        "2025-12-31",
        &[365, 730, 1095, 1460, 1825],
        false,
        &[],
        &[],
    ) {
        Ok(_) => panic!("负数余额取负超限应报错"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("上限"), "{err}");
}

/// 年表配完整序时账可滚至月中，单月表与全年累计表同时存在不重复计；缺序时账或期末不符
/// 明确列缺口不补零；覆盖闰日与跨年最早日。批次结果与 Python 原算法实测一致。
#[test]
fn 年表滚算与累计不重复及缺口预览() {
    let aliases = std::collections::HashMap::new();
    let mut c = fresh();
    save(&mut c, vec![
        balance(concat!(
            "2025,1122,应收账款,100,,,110\n",
            "202503,1122,应收账款,120,,,110"
        )),
        journal(concat!(
            "202501,2025-01-10,记,1,1001,银行存款,收款,20,,\n",
            "202501,2025-01-10,记,1,1122,应收账款,收款,,20,\n",
            "202502,2025-02-10,记,2,1122,应收账款,赊销,40,,\n",
            "202502,2025-02-10,记,2,6001,主营业务收入,销售,,40,\n",
            "202503,2025-03-05,记,3,1001,银行存款,收款,10,,\n",
            "202503,2025-03-05,记,3,1122,应收账款,收款,,10,"
        )),
    ]);
    // 3/15：当月表期初 120 加 3/5 贷方 10 = 110；不叠加年表期初或期末。
    let (open, notes) = day_open_notes(&c, "2025-03-15", &aliases).unwrap();
    assert_eq!(open.controls.get("1122"), Some(&(1_100_000, 0)), "{notes:?}");
    assert_eq!(part_of(&open, "1122", "无辅助 · 应收账款"), 1_100_000);
    // 仅序时账出现的对方科目（1001 等）无余额表依据时仍如实列出缺口，1122 不得有缺口。
    assert!(
        !open.gaps.iter().any(|(c, _)| c == "1122"),
        "{:?} notes={notes:?}",
        open.gaps
    );
    let (o31, _) = day_open_notes(&c, "2025-03-01", &aliases).unwrap();
    assert_eq!(o31.controls.get("1122"), Some(&(1_200_000, 0)), "月初取当月期初列");
    // 2/15 无当月表，用年表期初 100 + 完整序时账滚算：100 - 20 + 40 = 120。
    let (o215, _) = day_open_notes(&c, "2025-02-15", &aliases).unwrap();
    assert_eq!(o215.controls.get("1122"), Some(&(1_200_000, 0)));
    let (o4, _) = day_open_notes(&c, "2025-04-01", &aliases).unwrap();
    assert_eq!(o4.controls.get("1122"), Some(&(1_100_000, 0)), "4/1 取 3 月期末");
    let (ony, _) = day_open_notes(&c, "2026-01-01", &aliases).unwrap();
    assert_eq!(ony.controls.get("1122"), Some(&(1_100_000, 0)), "次年年初取年表期末");
    // 批次：100 期初于 1/1，1/10 贷 20、2/10 借 40、3/5 贷 10，截止 3/15 剩期初 70（73 天）
    // 与 2/10 新增 40（33 天），与 Python FIFO 实测（方案见 work 对照脚本）一致。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-03-15"})).unwrap();
    let r = x["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "1122")
        .unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 1_100_000);
    assert_eq!(r["buckets"], json!([1_100_000, 0, 0, 0, 0, 0]));
    let es = r["entries"].as_array().unwrap();
    assert_eq!(es.len(), 2, "{es:?}");
    assert_eq!(
        (
            es[0]["amount"].as_i64().unwrap(),
            es[0]["days"].as_i64().unwrap(),
            es[0]["bucket"].as_i64().unwrap()
        ),
        (700_000, 73, 0)
    );
    assert_eq!(
        (
            es[1]["amount"].as_i64().unwrap(),
            es[1]["days"].as_i64().unwrap(),
            es[1]["bucket"].as_i64().unwrap()
        ),
        (400_000, 33, 0)
    );

    // 只有年表（无单月表）同样可滚到月中。
    let mut y = fresh();
    save(&mut y, vec![
        balance("2025,1122,应收账款,100,,,110"),
        journal(concat!(
            "202501,2025-01-10,记,1,1001,银行存款,收款,20,,\n",
            "202501,2025-01-10,记,1,1122,应收账款,收款,,20,\n",
            "202502,2025-02-10,记,2,1122,应收账款,赊销,40,,\n",
            "202502,2025-02-10,记,2,6001,主营业务收入,销售,,40,\n",
            "202503,2025-03-05,记,3,1001,银行存款,收款,10,,\n",
            "202503,2025-03-05,记,3,1122,应收账款,收款,,10,"
        )),
    ]);
    let (oy, ny) = day_open_notes(&y, "2025-03-15", &aliases).unwrap();
    assert_eq!(oy.controls.get("1122"), Some(&(1_100_000, 0)), "{ny:?}");
    assert_eq!(part_of(&oy, "1122", "无辅助 · 应收账款"), 1_100_000);
    assert!(!oy.gaps.iter().any(|(c, _)| c == "1122"), "{:?} notes={ny:?}", oy.gaps);

    // 序时账与年表期末不符：不采用、不补零，预览明确列缺口与原因。
    let mut b = fresh();
    save(&mut b, vec![
        balance("2025,1122,应收账款,100,,,110"),
        journal(concat!(
            "202501,2025-01-10,记,1,1001,银行存款,收款,20,,\n",
            "202501,2025-01-10,记,1,1122,应收账款,收款,,20,"
        )),
    ]);
    let (ob, nb) = day_open_notes(&b, "2025-03-15", &aliases).unwrap();
    assert!(ob.parts.is_empty(), "{:?}", ob.parts);
    assert!(ob.gaps.iter().any(|(c, g)| c == "1122" && *g == 0), "{:?}", ob.gaps);
    assert!(
        nb.iter().any(|n| n.contains("滚算") && n.contains("不符")),
        "{nb:?}"
    );
    let pv = preview_json(&b, "2025-03-15").unwrap();
    let gap = pv["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["code"] == "1122")
        .expect("应列缺口");
    assert_eq!(gap["gap"], "0.0000");
    assert!(gap["note"].as_str().unwrap().contains("缺日初余额依据"));
    assert!(pv["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n.as_str().unwrap_or("").contains("滚算")));

    // 闰年 2/29 计入 3/1 日初；2/29 当日零时不含当天发生。
    let mut l = fresh();
    save(&mut l, vec![
        balance("2024,1122,应收账款,100,,,100"),
        journal(concat!(
            "202402,2024-02-29,记,1,1122,应收账款,赊销,10,,\n",
            "202402,2024-02-29,记,1,6001,主营业务收入,销售,,10,\n",
            "202403,2024-03-05,记,2,1001,银行存款,收款,10,,\n",
            "202403,2024-03-05,记,2,1122,应收账款,收款,,10,"
        )),
    ]);
    let (om, _) = day_open_notes(&l, "2024-03-01", &aliases).unwrap();
    assert_eq!(om.controls.get("1122"), Some(&(1_100_000, 0)), "2/29 发生计入 3/1 日初");
    let (oe, _) = day_open_notes(&l, "2024-02-29", &aliases).unwrap();
    assert_eq!(oe.controls.get("1122"), Some(&(1_000_000, 0)));
    // 跨年最早日直接取上年 12 月期末（次年期初时点），不要求再有当年余额表。
    let mut xb = fresh();
    save(&mut xb, vec![balance("2023,1122,应收账款,80,,,100")]);
    let (ox, _) = day_open_notes(&xb, "2024-01-01", &aliases).unwrap();
    assert_eq!(ox.controls.get("1122"), Some(&(1_000_000, 0)));
}

/// 辅助分户与科目控制数不平列明确缺口；归并显示名撞名不得按名称合并，告警可预览；
/// 无效归并规则在预览中明确提示且不套用。
#[test]
fn 辅助不平与归并撞名警告预览() {
    let aliases = std::collections::HashMap::new();
    let mut m = fresh();
    save(&mut m, vec![
        balance("202501,1122,应收账款,100,,,100"),
        aux(concat!(
            "202501,1122,应收账款,甲,60,,,60\n",
            "202501,1122,应收账款,乙,30,,,30"
        )),
    ]);
    let (open, _) = day_open_notes(&m, "2025-01-01", &aliases).unwrap();
    assert_eq!(open.controls.get("1122"), Some(&(1_000_000, 0)));
    assert_eq!(part_of(&open, "1122", "甲"), 600_000);
    assert_eq!(part_of(&open, "1122", "乙"), 300_000);
    let g = open.gaps.iter().find(|(c, _)| c == "1122").cloned().expect("应列不平缺口");
    assert_eq!(g.1, -100_000, "控制数 100 - 分户合计 90");
    let pv = preview_json(&m, "2025-01-01").unwrap();
    let pg = pv["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["code"] == "1122")
        .expect("预览应列缺口");
    assert_eq!(pg["gap"], "-10.0000");

    let mut d = fresh();
    save(&mut d, vec![aux(concat!(
        "202501,1122,应收账款,甲,60,,,60\n",
        "202501,1122,应收账款,乙,40,,,40\n",
        "202501,1122,应收账款,丙,10,,,10"
    ))]);
    // 乙归并后显示名撞上另一真实户“甲”：不得按显示名合并，分别按原始维度列示并告警。
    crate::db::put(
        &d,
        "财务分析",
        &json!({"aliases": [{"year": 2025, "type": "客户", "name": "乙", "id": "P1", "label": "甲"}]})
            .to_string(),
    )
    .unwrap();
    let pv = preview_json(&d, "2025-01-01").unwrap();
    let parts = pv["parts"].as_array().unwrap();
    let net = |unit: &str| -> i64 {
        parts
            .iter()
            .find(|p| p["unit"] == unit)
            .map(|p| crate::aging::money::parse(p["net"].as_str().unwrap()).unwrap())
            .unwrap_or(0)
    };
    assert_eq!(net("客户:甲"), 600_000);
    assert_eq!(net("客户:乙"), 400_000);
    assert_eq!(net("丙"), 100_000);
    assert_eq!(net("甲"), 0, "撞名不得合并成 100 元");
    assert!(pv["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n.as_str().unwrap_or("").contains("归并显示名“甲”")
            && n.as_str().unwrap().contains("未按名称合并")));

    // 无效归并（对象不存在）不套用，预览明确提示。
    crate::db::put(
        &d,
        "财务分析",
        &json!({"aliases": [{"year": 2025, "type": "客户", "name": "不存在", "id": "P9", "label": "X"}]})
            .to_string(),
    )
    .unwrap();
    let pv = preview_json(&d, "2025-01-01").unwrap();
    assert!(pv["notes"][0].as_str().unwrap_or("").contains("无效或相互冲突"));
    let parts = pv["parts"].as_array().unwrap();
    let net = |unit: &str| -> i64 {
        parts
            .iter()
            .find(|p| p["unit"] == unit)
            .map(|p| crate::aging::money::parse(p["net"].as_str().unwrap()).unwrap())
            .unwrap_or(0)
    };
    assert_eq!(net("甲"), 600_000);
    assert_eq!(net("乙"), 400_000);
    assert_eq!(net("丙"), 100_000);
}

/// 空证据旧核实记录：重导后不能凭旧行号沿用，也不能把旧行号当前指向的新分录
/// 改绑成证据；结果标为核查预览并提示重新核实，只允许明确退回待核实。
#[test]
fn 空证据旧核实不沿用不改绑() {
    let mut c = fresh();
    save(&mut c, vec![journal(concat!(
        "202505,2025-05-31,记,1,1122,应收账款,转出,,100,甲\n",
        "202505,2025-05-31,记,2,1221,其他应收款,转入,100,,乙"
    ))]);
    let src_id: i64 = c
        .query_row("SELECT id FROM entries WHERE k='J' AND code='1122'", [], |r| r.get(0))
        .unwrap();
    let dst_id: i64 = c
        .query_row("SELECT id FROM entries WHERE k='J' AND code='1221'", [], |r| r.get(0))
        .unwrap();
    let legacy: crate::aging::input::Review = serde_json::from_value(json!({
        "id": "往来:空证据", "kind": "转户确认", "sourceRow": src_id, "targetRow": dst_id,
        "amount": "100.0000", "basis": "早期口头确认", "decision": "承接原款"
    }))
    .unwrap();
    crate::aging::input::save_review(&c, &legacy).unwrap();
    // 重导后同一批行号仍在，但内容换成完全不同的凭证、日期、金额。
    c.execute(
        "UPDATE entries SET day='2025-06-30', no='9', memo='借款', dr=3000000, cr=0 WHERE k='J' AND id=?",
        [src_id],
    )
    .unwrap();
    c.execute(
        "UPDATE entries SET day='2025-06-30', no='9', memo='借款', dr=0, cr=3000000 WHERE k='J' AND id=?",
        [dst_id],
    )
    .unwrap();
    let before_rev = revision(&c).unwrap();
    let (eff, notes) = crate::aging::input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty(), "空证据旧决定不得按旧行号继续生效：{eff:?}");
    assert!(
        notes.iter().any(|n| n.contains("缺少原始票面证据") && n.contains("重新核实")),
        "{notes:?}"
    );
    let rv = query(&c, &json!({"view": "reviews"})).unwrap();
    let rec = &rv["records"].as_array().unwrap()[0];
    assert_eq!(rec["status"], "需重新核实");
    assert_eq!(rec["needsReverify"], json!(true));
    // 不能把旧行号现在指向的新分录包装成新证据改判。
    let err = crate::aging::save_review(
        &c,
        &json!({"id": "往来:空证据", "decision": "按新款计龄", "basis": "重新认定"}),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("原始票面证据") && err.to_string().contains("重新核实"),
        "{err}"
    );
    assert_eq!(revision(&c).unwrap(), before_rev, "拒绝改判不得新增记录或清结果");
    assert_eq!(crate::aging::input::reviews(&c).unwrap().len(), 1);
    // 计算结果标为核查预览并带出重新核实提示，不自动承接旧决定。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31"})).unwrap();
    assert_eq!(x["preview"], json!(true), "旧决定失效须阻断正式结果");
    assert!(
        x["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("缺少原始票面证据")),
        "{}",
        x["warnings"]
    );
    // 空证据记录只允许明确退回待核实，不能凭旧行号改判生效。
    let back = crate::aging::save_review(
        &c,
        &json!({"id": "往来:空证据", "decision": "退回待核实", "basis": "旧证据缺失，退回重新核实"}),
    )
    .unwrap();
    assert_eq!(back["saved"], json!(true));
    let (eff, _) = crate::aging::input::effective_reviews_checked(&c).unwrap();
    assert!(eff.is_empty());
}

/// 独立日末取数：月末优先原表期末列且不重复加计截止日当天发生；原表期末与
/// 序时账不一致时列入原账勾稽并阻断正式导出；一致或缺辅助依据时不误报缺口。
#[test]
fn 独立日末控制不双记末日且原表序时不一致阻断() {
    let aliases = std::collections::HashMap::new();
    // 1. 月末原表期末 150 已含 1/31 当天发生 30，日末控制数不得再重复加计成 180。
    let mut a = fresh();
    save(&mut a, vec![
        balance("202501,1122,应收账款,100,50,0,150"),
        aux("202501,1122,应收账款,甲,100,,,150"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-05,记,1,6001,主营业务收入,销售,,20,\n",
            "202501,2025-01-31,记,2,1122,应收账款,赊销,30,,甲\n",
            "202501,2025-01-31,记,2,6001,主营业务收入,销售,,30,"
        )),
    ]);
    let close = day_close(&a, "2025-01-31", &aliases).unwrap();
    assert_eq!(
        close.controls.get("1122"),
        Some(&(1_500_000, 0)),
        "原表期末 150 含 1/31 发生，不得重复加计成 180"
    );
    assert_eq!(part_of(&close, "1122", "甲"), 1_500_000);
    // 2. 原表期末 130 与序时滚算 120 相差 10：独立勾稽列出差额并阻断正式导出。
    let mut b = fresh();
    save(&mut b, vec![
        balance("202501,1122,应收账款,100,20,0,130"),
        aux("202501,1122,应收账款,甲,100,,,130"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-07,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let x = calculate(&b, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let r = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == "甲").unwrap();
    assert_eq!(r["closing"].as_i64().unwrap(), 1_200_000, "账龄实际 = 期初 100 + 序时 20");
    assert_eq!(x["preview"], json!(true), "原表期末与账龄不一致必须为核查预览");
    assert_eq!(x["exportable"], json!(false));
    let sc = x["reconcile"]["subjectCutoff"].as_array().unwrap();
    let row = sc.iter().find(|r| r["code"] == "1122").expect("应有截止日科目对照");
    assert_eq!(row["control"], "130.0000");
    assert_eq!(row["parts"], "120.0000");
    assert_eq!(row["gap"], "-10.0000");
    let pc = x["reconcile"]["partyCutoff"].as_array().unwrap();
    let prow = pc.iter().find(|r| r["unit"] == "甲").expect("应有截止日分户缺口");
    assert_eq!(
        (
            prow["eod"].as_str().unwrap(),
            prow["aged"].as_str().unwrap(),
            prow["gap"].as_str().unwrap()
        ),
        ("130.0000", "120.0000", "-10.0000")
    );
    assert!(x["reconcile"]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n.as_str().unwrap_or("").contains("截止日")));
    let saved = publish(&mut b, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(saved["saved"], json!(true));
    let st = query(&b, &json!({"view": "status"})).unwrap();
    assert_eq!(st["preview"], json!(true));
    assert_eq!(st["exportable"], json!(false), "不一致结果不得正式导出");
    // 3. 原表期末与序时一致（120）：不误报缺口，可正式导出。
    let mut c = fresh();
    save(&mut c, vec![
        balance("202501,1122,应收账款,100,20,0,120"),
        aux("202501,1122,应收账款,甲,100,,,120"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-07,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let ok = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(ok["preview"], json!(false), "{}", ok["reconcile"]);
    assert_eq!(ok["exportable"], json!(true));
    assert!(
        ok["reconcile"]["partyCutoff"].as_array().unwrap().is_empty(),
        "{}",
        ok["reconcile"]
    );
    let sc = ok["reconcile"]["subjectCutoff"].as_array().unwrap();
    let row = sc.iter().find(|r| r["code"] == "1122").unwrap();
    assert_eq!(row["gap"], "0.0000");
    // 4. 只有科目控制行（无辅助分户表）：按未填明细分户取数，日末 120 与账龄一致，不误报分户缺口。
    let mut d = fresh();
    save(&mut d, vec![
        balance("202501,1122,应收账款,100,20,0,120"),
        journal(concat!(
            "202501,2025-01-05,记,1,1122,应收账款,赊销,20,,甲\n",
            "202501,2025-01-07,记,1,6001,主营业务收入,销售,,20,"
        )),
    ]);
    let dcalc = calculate(&d, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert_eq!(dcalc["preview"], json!(false), "{}", dcalc["reconcile"]);
    assert!(
        dcalc["reconcile"]["partyCutoff"].as_array().unwrap().is_empty(),
        "{}",
        dcalc["reconcile"]
    );
}

/// 第一阶段：同一大类下多个无辅助独立末级分支，期初、序时与结果均按原科目稳定区分，
/// 不得合并成同一未填明细户，也不得跨来源串户；原码仍可在明细层追溯。
#[test]
fn 匿名无辅助多末级分支按原科目区分且不串来源() {
    let c = fresh();
    // 父级控制 150，两个无辅助独立末级各 100、50；序时分别发生 20、-10。
    ins_b(&c, 202501, "1122", "应收账款", 1_500_000, 0, 0, 1_500_000);
    ins_b(&c, 202501, "112201", "应收账款—甲部", 1_000_000, 0, 0, 1_000_000);
    ins_b(&c, 202501, "112202", "应收账款—乙部", 500_000, 0, 0, 500_000);
    ins_j(&c, 202501, "2025-01-10", "记", "1", "112201", "应收账款—甲部", "赊销", 200_000, 0, "");
    ins_j(&c, 202501, "2025-01-10", "记", "1", "6001", "主营业务收入", "销售", 0, 200_000, "");
    ins_j(&c, 202501, "2025-01-15", "记", "2", "112202", "应收账款—乙部", "收款", 0, 100_000, "");
    ins_j(&c, 202501, "2025-01-15", "记", "2", "1001", "银行存款", "收款", 100_000, 0, "");

    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    let a = "无辅助 · 应收账款—甲部";
    let b = "无辅助 · 应收账款—乙部";
    assert_eq!(open.parts.len(), 2, "两个独立末级不得合并：{:?}", open.parts);
    assert_eq!(part_of(&open, "112201", a), 1_000_000);
    assert_eq!(part_of(&open, "112202", b), 500_000);
    assert_eq!(part_of(&open, "1122", crate::aging::classify::BLANK_DETAIL), 0);
    assert!(open.gaps.is_empty(), "父级控制与两个末级分户合计核平：{:?}", open.gaps);

    let input = build(
        &c,
        "2025-01-01",
        "2025-01-31",
        &[365, 730, 1095, 1460, 1825],
        false,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(input.opening.len(), 2, "期初聚合按新分户保留两条：{:?}", input.opening);
    assert!(input.opening.iter().any(|r| r.code == "1122" && r.unit == a && r.debit == 1_000_000));
    assert!(input.opening.iter().any(|r| r.code == "1122" && r.unit == b && r.debit == 500_000));
    assert_eq!(input.journal.len(), 2, "{:?}", input.journal);
    assert!(input.journal.iter().any(|r| r.unit == a && r.debit == 200_000 && r.credit == 0));
    assert!(input.journal.iter().any(|r| r.unit == b && r.credit == 100_000 && r.debit == 0));

    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let rows = x["results"].as_array().unwrap();
    let ra = rows.iter().find(|r| r["unit"] == a).expect("甲部应独立成户");
    let rb = rows.iter().find(|r| r["unit"] == b).expect("乙部应独立成户");
    assert_eq!(ra["closing"].as_i64().unwrap(), 1_200_000);
    assert_eq!(rb["closing"].as_i64().unwrap(), 400_000);
    assert!(rows.iter().all(|r| r["unit"] != crate::aging::classify::BLANK_DETAIL));
    assert!(!rows.iter().any(|r| r["closing"].as_i64().unwrap() == 1_600_000), "不得合并串户");
}

/// 第一阶段：无辅助重名末级以编码区分；真实客商恰好重名时也不得与匿名标识混用。
#[test]
fn 匿名重名带编码且真实客商不被占位标识冒充() {
    let c = fresh();
    ins_b(&c, 202501, "112205", "应收账款—同名", 100_000, 0, 0, 100_000);
    ins_b(&c, 202501, "112206", "应收账款—同名", 200_000, 0, 0, 200_000);
    ins_b(&c, 202501, "112207", "应收账款—丙户", 50_000, 0, 0, 50_000);
    let forged = "无辅助 · 应收账款—同名（112206）";
    ins_h(&c, 202501, "112207", "应收账款—丙户", &format!("客户:{forged}"), 50_000, 0, 0, 50_000);

    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    let u1 = "无辅助 · 应收账款—同名（112205）";
    let u2 = "无辅助 · 应收账款—同名（112206）";
    assert_eq!(part_of(&open, "112205", u1), 100_000);
    assert_eq!(part_of(&open, "112206", u2), 200_000);
    let real: Vec<&String> = open
        .parts
        .iter()
        .filter(|((code, _), _)| code == "112207")
        .map(|((_, unit), _)| unit)
        .collect();
    assert_eq!(real.len(), 1);
    let real_unit = real[0];
    assert_ne!(real_unit, forged, "真实客商名不得与匿名标识相同");
    assert!(
        !crate::aging::classify::is_anonymous_unit(real_unit),
        "真实客商不得被当成匿名占位户：{real_unit}"
    );
    assert_eq!(part_of(&open, "112207", real_unit), 50_000);
}

/// 第一阶段：跨年老款承接、期间新增、已清零分支历史、反方向余额各归各户，互不干扰不串来源。
#[test]
fn 匿名分支跨年老款新增已清与反向互不干扰() {
    let c = fresh();
    // 2024 年 12 月月末：甲部 500、乙部 100；丙部 2025 年新增，反向部为应收贷余。
    ins_b(&c, 202412, "112201", "应收账款—甲部", 500_000, 0, 0, 500_000);
    ins_b(&c, 202412, "112202", "应收账款—乙部", 100_000, 0, 0, 100_000);
    ins_b(&c, 202501, "112201", "应收账款—甲部", 500_000, 0, 200_000, 300_000);
    ins_b(&c, 202501, "112202", "应收账款—乙部", 100_000, 0, 100_000, 0);
    ins_b(&c, 202501, "112203", "应收账款—丙部", 0, 80_000, 0, 80_000);
    ins_b(&c, 202501, "112204", "应收账款—反向", -70_000, 20_000, 0, -50_000);
    ins_j(&c, 202501, "2025-01-20", "记", "3", "112201", "应收账款—甲部", "回款", 0, 200_000, "");
    ins_j(&c, 202501, "2025-01-20", "记", "3", "1001", "银行存款", "回款", 200_000, 0, "");
    ins_j(&c, 202501, "2025-01-21", "记", "4", "112202", "应收账款—乙部", "回款", 0, 100_000, "");
    ins_j(&c, 202501, "2025-01-21", "记", "4", "1001", "银行存款", "回款", 100_000, 0, "");
    ins_j(&c, 202501, "2025-01-22", "记", "5", "112203", "应收账款—丙部", "赊销", 80_000, 0, "");
    ins_j(&c, 202501, "2025-01-22", "记", "5", "6001", "主营业务收入", "销售", 0, 80_000, "");
    ins_j(&c, 202501, "2025-01-23", "记", "6", "112204", "应收账款—反向", "冲回", 20_000, 0, "");
    ins_j(&c, 202501, "2025-01-23", "记", "6", "6001", "主营业务收入", "红冲", 0, 20_000, "");

    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    let a = "无辅助 · 应收账款—甲部";
    let b = "无辅助 · 应收账款—乙部";
    assert_eq!(part_of(&open, "112201", a), 500_000);
    assert_eq!(part_of(&open, "112202", b), 100_000);
    assert_eq!(part_of(&open, "112203", "无辅助 · 应收账款—丙部"), 0);
    assert_eq!(open.parts.len(), 3, "起算日含跨年老款与已存在的反向户，不含期间新增户：{:?}", open.parts);
    assert_eq!(part_of(&open, "112204", "无辅助 · 应收账款—反向"), -70_000);

    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let rows = x["results"].as_array().unwrap();
    let ra = rows.iter().find(|r| r["unit"] == a).expect("甲部结果");
    let rc = rows.iter().find(|r| r["unit"] == "无辅助 · 应收账款—丙部").expect("丙部新增结果");
    let rd = rows.iter().find(|r| r["unit"] == "无辅助 · 应收账款—反向").expect("反向部结果");
    assert_eq!(ra["closing"].as_i64().unwrap(), 300_000);
    assert_eq!(rc["closing"].as_i64().unwrap(), 80_000);
    assert_eq!(rd["closing"].as_i64().unwrap(), 50_000, "贷余反向后重分类为预收 50");
    assert_eq!(rd["code"], "2203");
    assert!(!rows.iter().any(|r| r["unit"] == b && r["closing"].as_i64().unwrap() != 0), "已清分支不得留余额");
    let cid: i64 = c
        .query_row("SELECT id FROM entries WHERE k='J' AND code='112203'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rc["entries"][0]["source_id"], cid.to_string(), "丙部来源不得串到其他分支");
    assert_ne!(ra["entries"][0]["source_id"], cid.to_string());
    assert!(rows.iter().all(|r| r["unit"] != crate::aging::classify::BLANK_DETAIL));
}

/// 第一阶段：无辅助重名非标科目按确认范围归集，重名带编码；未确认范围不得纳入。
#[test]
fn 匿名非标编码按范围归集且重名带编码() {
    let c = fresh();
    ins_b(&c, 202501, "140101", "备用金", 70_000, 0, 0, 70_000);
    ins_b(&c, 202501, "140102", "备用金", 30_000, 0, 0, 30_000);
    let aliases = std::collections::HashMap::new();
    let scope = vec![classify::ScopeItem { level: "1401".into(), category: "其他应收款".into() }];
    let (rows, open) = opening_rows_and_open(&c, "2025-01-01", false, &scope, &aliases).unwrap();
    let u1 = "无辅助 · 备用金（140101）";
    let u2 = "无辅助 · 备用金（140102）";
    assert!(rows.iter().any(|r| r.code == "1221" && r.unit == u1 && r.debit == 70_000));
    assert!(rows.iter().any(|r| r.code == "1221" && r.unit == u2 && r.debit == 30_000));
    assert_eq!(rows.len(), 2);
    assert!(open.parts.contains_key(&("140101".into(), u1.into())));
    assert!(open.parts.contains_key(&("140102".into(), u2.into())));
    let (none, _) = opening_rows_and_open(&c, "2025-01-01", false, &[], &aliases).unwrap();
    assert!(none.is_empty(), "未声明的非标科目不得纳入：{none:?}");
}

/// 第一阶段：无辅助分支不被当成真实客商做自动转户/暂估承接/跨类对抵；票据互转仍按匿名限制拒绝。
#[test]
fn 匿名分支保留转户暂估对抵与票据限制() {
    let c = fresh();
    // 同一摘要“往来转户”、同日同凭证同额，两个无辅助末级（重名带编码）也不得配成转户。
    ins_b(&c, 202501, "112201", "应收账款—周转户", 200_000, 0, 0, 200_000);
    ins_b(&c, 202501, "112202", "应收账款—周转户", 100_000, 0, 0, 100_000);
    ins_j(&c, 202501, "2025-01-10", "记", "1", "112201", "应收账款—周转户", "往来转户", 0, 100_000, "");
    ins_j(&c, 202501, "2025-01-10", "记", "1", "112202", "应收账款—周转户", "往来转户", 100_000, 0, "");
    // 跨类同名无辅助分支：应收与预收不得自动对抵。
    ins_b(&c, 202501, "112203", "关联单位", 200_000, 0, 0, 200_000);
    ins_b(&c, 202501, "220301", "关联单位", -200_000, 0, 0, -200_000);
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert!(
        x["pending"].as_array().unwrap().is_empty(),
        "匿名分支不得自动转户或生成转户候选：{}",
        x["pending"]
    );
    assert!(
        x["records"].as_array().unwrap().iter().all(|r| r["status"] != "已承接"),
        "匿名分支不得自动承接：{}",
        x["records"]
    );
    let a = "无辅助 · 应收账款—周转户（112201）";
    let b = "无辅助 · 应收账款—周转户（112202）";
    let rows = x["results"].as_array().unwrap();
    let ra = rows.iter().find(|r| r["unit"] == a).expect("周转户甲匿名结果");
    let rb = rows.iter().find(|r| r["unit"] == b).expect("周转户乙匿名结果");
    assert_eq!(ra["closing"].as_i64().unwrap(), 100_000);
    assert_eq!(rb["closing"].as_i64().unwrap(), 200_000);
    let eb = rb["entries"].as_array().unwrap();
    assert_eq!(eb.len(), 2, "乙户只应有自己的期初层和本期借方：{rb}");
    assert_eq!(eb[0]["source"], "期初余额");
    assert_eq!(eb[0]["amount"].as_i64().unwrap(), 100_000);
    assert_eq!(
        eb[1]["source_date"], "2025-01-10",
        "匿名分支不得借用另一原科目期初批次作转户：{rb}"
    );
    let ra = rows.iter().find(|r| r["unit"] == "无辅助 · 关联单位（112203）").expect("应收匿名户");
    let rl = rows.iter().find(|r| r["unit"] == "无辅助 · 关联单位（220301）").expect("预收匿名户");
    assert_eq!(ra["closing"].as_i64().unwrap(), 200_000);
    assert_eq!(rl["closing"].as_i64().unwrap(), 200_000);
    assert!(
        x["offsets"].as_array().unwrap().iter().all(|o| o["offset"].as_i64().unwrap_or(0) == 0),
        "匿名分支不得跨类对抵：{}",
        x["offsets"]
    );

    // 票据开关打开时，匿名 1122/1121 分录仍按缺少结算客户拒绝。
    let err = calculate(
        &c,
        &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31", "includeBills": true}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("缺少结算客户"), "{err}");
}

/// 第一阶段：旧“（未填明细）”期初分配在多匿名分支下不自动分摊、不归零，也不套用到任一分支。
#[test]
fn 旧匿名单户分配不自动分摊到多分支() {
    let mut c = fresh();
    ins_b(&c, 202501, "112201", "应收账款—甲部", 100_000, 0, 0, 100_000);
    ins_b(&c, 202501, "112202", "应收账款—乙部", 200_000, 0, 0, 200_000);
    save_settings(
        &c,
        &json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31", "limitsDays": [365, 730, 1095, 1460, 1825]}),
    )
    .unwrap();
    crate::aging::input::save_allocations(
        &c,
        &[crate::aging::input::Allocation {
            code: "1122".into(),
            unit: "（未填明细）".into(),
            direction: "debit".into(),
            buckets: vec![300_000, 0, 0, 0, 0, 0],
            source: "手工".into(),
            file: String::new(),
            sheet: String::new(),
            row: 0,
            party_key: String::new(),
            confirmed: false,
        }],
    )
    .unwrap();
    let a = "无辅助 · 应收账款—甲部";
    let b = "无辅助 · 应收账款—乙部";
    let (kept, alloc_notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty(), "旧匿名单户分配不得套用到任一匿名分支：{kept:?}");
    assert!(
        alloc_notes.iter().any(|n| n.contains("（未填明细）") && n.contains("无对应分户")),
        "旧匿名分配未套用须提示：{alloc_notes:?}"
    );
    let input = build(
        &c,
        "2025-01-01",
        "2025-12-31",
        &[365, 730, 1095, 1460, 1825],
        false,
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(input.opening.len(), 2, "旧匿名分配不得把两户合并：{:?}", input.opening);
    let ra = input.opening.iter().find(|r| r.unit == a).unwrap();
    let rb = input.opening.iter().find(|r| r.unit == b).unwrap();
    assert_eq!((ra.debit, ra.credit), (100_000, 0));
    assert_eq!((rb.debit, rb.credit), (200_000, 0));
    assert!(ra.buckets.is_empty() && rb.buckets.is_empty(), "旧匿名分配不得自动分摊或归零");
    assert!(input.day_open.parts.contains_key(&("112201".into(), a.into())));
    assert!(input.day_open.parts.contains_key(&("112202".into(), b.into())));
}

/// 第一阶段：匿名分支的期初视图、手工分档、计算、发布与查询使用同一稳定分户标识。
#[test]
fn 匿名分支期初选择计算查询一致() {
    let mut c = fresh();
    ins_b(&c, 202501, "112201", "应收账款—甲部", 1_000_000, 0, 0, 1_000_000);
    ins_b(&c, 202501, "112202", "应收账款—乙部", 500_000, 0, 0, 500_000);
    ins_j(&c, 202501, "2025-01-10", "记", "1", "112201", "应收账款—甲部", "赊销", 200_000, 0, "");
    ins_j(&c, 202501, "2025-01-10", "记", "1", "6001", "主营业务收入", "销售", 0, 200_000, "");
    let a = "无辅助 · 应收账款—甲部";
    let b = "无辅助 · 应收账款—乙部";
    let o = query(&c, &json!({"view": "opening", "startDate": "2025-01-01"})).unwrap();
    let rows = o["rows"].as_array().unwrap();
    let ra = rows.iter().find(|r| r["party"] == a).expect("期初视图应有甲部匿名户");
    assert_eq!(ra["code"], "1122");
    assert_eq!(ra["balance"], "100.0000");
    assert_eq!(ra["leaves"][0]["code"], "112201", "期初视图仍可追溯原码：{ra}");
    let rb = rows.iter().find(|r| r["party"] == b).unwrap();
    assert_eq!(rb["balance"], "50.0000");
    assert_eq!(rb["leaves"][0]["code"], "112202");

    save_settings(
        &c,
        &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31",
            "limitsDays": [365, 730, 1095, 1460, 1825],
            "opening": [{"code": "1122", "party": a, "dir": "借", "balance": "100.0000",
                "bands": ["60.0000", "40.0000", "0.0000", "0.0000", "0.0000", "0.0000"]}]}),
    )
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 1, "匿名已知分户可按原科目保存分档：{notes:?}");
    let o = query(&c, &json!({"view": "opening", "startDate": "2025-01-01"})).unwrap();
    let ra = o["rows"].as_array().unwrap().iter().find(|r| r["party"] == a).unwrap();
    assert_eq!(ra["saved"], json!(true));
    assert_eq!(ra["bands"][0], "60.0000");
    assert_eq!(ra["bands"][1], "40.0000");

    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let rr = x["results"].as_array().unwrap().iter().find(|r| r["unit"] == a).unwrap();
    assert_eq!(rr["closing"].as_i64().unwrap(), 1_200_000);
    publish(&mut c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let p = query(&c, &json!({"view": "parties", "all": true})).unwrap();
    let prs = p["rows"].as_array().unwrap();
    assert!(prs.iter().any(|r| r["unit"] == a && r["closing"] == "120.0000"), "{p}");
    assert!(prs.iter().any(|r| r["unit"] == b && r["closing"] == "50.0000"), "{p}");
}

/// 第一阶段：无辅助科目的票据开关口径在预览、期初与结果三处一致，不串入普通往来。
#[test]
fn 匿名票据开关期初期间期末一致() {
    let c = fresh();
    ins_b(&c, 202501, "1121", "应收票据", 50_000, 0, 0, 50_000);
    ins_b(&c, 202501, "1122", "应收账款", 30_000, 0, 0, 30_000);
    let off = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    assert!(off["results"].as_array().unwrap().iter().all(|r| r["code"] != "1121"));
    assert!(off["results"].as_array().unwrap().iter().any(|r| r["unit"] == "无辅助 · 应收账款"));
    let on = calculate(
        &c,
        &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31", "includeBills": true}),
    )
    .unwrap();
    let bill = on["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == "1121")
        .expect("开启票据后匿名票据期初单列");
    assert_eq!(bill["unit"], "无辅助 · 应收票据");
    assert_eq!(bill["closing"].as_i64().unwrap(), 50_000);
    let pv_off = crate::aging::data::preview_json(&c, "2025-01-01").unwrap();
    assert!(pv_off["parts"].as_array().unwrap().iter().all(|p| p["code"] != "1121"));
    let pv_on = crate::aging::data::preview_json_scoped(&c, "2025-01-01", &[], true).unwrap();
    assert!(pv_on["parts"].as_array().unwrap().iter().any(|p| p["code"] == "1121"
        && p["unit"] == "无辅助 · 应收票据"));
    let input = build(
        &c,
        "2025-01-01",
        "2025-01-31",
        &[365, 730, 1095, 1460, 1825],
        true,
        &[],
        &[],
    )
    .unwrap();
    assert!(input.opening.iter().any(|r| r.code == "1121" && r.unit == "无辅助 · 应收票据"));
}

/// 第一阶段：匿名分支期初模板/导入、分档保存、来源查询与导出回读都按原码和原科目各自独立。
#[test]
fn 匿名分支模板导入来源导出一致() {
    use calamine::{open_workbook_auto, Reader};
    use rust_xlsxwriter::Workbook;
    let mut c = fresh();
    ins_b(&c, 202501, "1122", "应收账款", 1_500_000, 200_000, 0, 1_700_000);
    ins_b(&c, 202501, "112201", "应收账款—甲部", 1_000_000, 200_000, 0, 1_200_000);
    ins_b(&c, 202501, "112202", "应收账款—乙部", 500_000, 0, 0, 500_000);
    ins_j(&c, 202501, "2025-01-10", "记", "1", "112201", "应收账款—甲部", "赊销", 200_000, 0, "");
    ins_j(&c, 202501, "2025-01-10", "记", "1", "6001", "主营业务收入", "销售", 0, 200_000, "");
    let a = "无辅助 · 应收账款—甲部";
    let b = "无辅助 · 应收账款—乙部";
    save_settings(
        &c,
        &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31",
            "limitsDays": [365, 730, 1095, 1460, 1825]}),
    )
    .unwrap();
    let dir = std::env::temp_dir().join("阶段一匿名验收");
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    // 1. 期初模板：两条匿名分支按原码、原科目名各列一行，不带旧占位明细。
    let tpl = crate::aging::excel::template_bytes(&c, &json!({})).unwrap();
    let tpl_path = dir.join(format!("匿名模板-{stamp}.xlsx"));
    std::fs::write(&tpl_path, &tpl).unwrap();
    let mut wb = open_workbook_auto(&tpl_path).unwrap();
    let sheet_name = wb.sheet_names()[0].clone();
    let range = wb.worksheet_range(&sheet_name).unwrap();
    let rows: Vec<Vec<String>> = range
        .rows()
        .map(|r| r.iter().map(|v| v.to_string()).collect())
        .collect();
    assert_eq!(rows.len(), 3, "模板应带出两条匿名分支：{rows:?}");
    assert_eq!(rows[0][0], "起算日");
    let row_of = |party: &str| {
        rows.iter()
            .skip(1)
            .find(|r| r[3] == party)
            .unwrap_or_else(|| panic!("模板缺少匿名分户 {party}：{rows:?}"))
            .clone()
    };
    let ra = row_of(a);
    assert_eq!(ra[1], "1122");
    assert_eq!(ra[2], "应收账款");
    assert_eq!(ra[4], "借");
    assert_eq!(ra[5], "100");
    let rb = row_of(b);
    assert_eq!(rb[1], "1122");
    assert_eq!(rb[5], "50");
    assert!(rows.iter().skip(1).all(|r| r[3] != crate::aging::classify::BLANK_DETAIL));

    // 2. 按模板填分档生成导入文件：预览逐行识别原码与匿名户。
    let import_path = dir.join(format!("匿名导入-{stamp}.xlsx"));
    let mut out = Workbook::new();
    let ws = out.add_worksheet();
    ws.set_name("期初账龄表").unwrap();
    for (j, h) in rows[0].iter().enumerate() {
        ws.write_string(0, j as u16, h).unwrap();
    }
    let fill: [(&Vec<String>, [f64; 6]); 2] = [
        (&ra, [60.0, 40.0, 0.0, 0.0, 0.0, 0.0]),
        (&rb, [50.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ];
    for (i, (src, bands)) in fill.iter().enumerate() {
        let r = i as u32 + 1;
        ws.write_string(r, 0, "2025-01-01").unwrap();
        for j in 1..=4 {
            ws.write_string(r, j as u16, &src[j]).unwrap();
        }
        ws.write_number(r, 5, src[5].parse::<f64>().unwrap()).unwrap();
        for (j, v) in bands.iter().enumerate() {
            ws.write_number(r, (6 + j) as u16, *v).unwrap();
        }
    }
    out.save(&import_path).unwrap();
    let preview = crate::aging::excel::import_preview(&c, &json!({"preview": true}), &import_path).unwrap();
    assert_eq!(preview["issues"].as_array().unwrap().len(), 0);
    let prow = preview["rows"].as_array().unwrap();
    assert_eq!(prow.len(), 2);
    let pa = prow.iter().find(|r| r["party"] == a).expect("预览应有甲部");
    assert_eq!(pa["code"], "1122");
    assert_eq!(pa["balance"], "100.0000");
    assert_eq!(pa["source"], "期初导入");
    let pb = prow.iter().find(|r| r["party"] == b).expect("预览应有乙部");
    assert_eq!(pb["code"], "1122");
    assert_eq!(pb["balance"], "50.0000");

    // 3. 导入保存后分配与期初视图一致，手选分档不串户。
    save_settings(&c, &json!({"save": true, "opening": preview["rows"]})).unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 2, "两条匿名分支导入分档均应保留：{notes:?}");
    let raw = crate::aging::input::allocations_raw(&c).unwrap().0;
    let raw_a = raw.iter().find(|x| x.unit == a).expect("甲部分配");
    assert_eq!(raw_a.buckets, vec![600_000, 400_000, 0, 0, 0, 0]);
    assert!(raw.iter().any(|x| x.unit == b));
    let ov = query(&c, &json!({"view": "opening", "startDate": "2025-01-01"})).unwrap();
    let oa = ov["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["party"] == a)
        .unwrap();
    assert_eq!(oa["saved"], json!(true));
    assert_eq!(oa["bands"][0], "60.0000");
    assert_eq!(oa["leaves"][0]["code"], "112201");

    // 4. 计算、发布与来源查询：原凭证、金额只属于各自分支。
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let res = x["results"].as_array().unwrap();
    let ra_res = res.iter().find(|r| r["unit"] == a).expect("甲部结果");
    assert_eq!(ra_res["closing"].as_i64().unwrap(), 1_200_000);
    let rb_res = res.iter().find(|r| r["unit"] == b).expect("乙部结果");
    assert_eq!(rb_res["closing"].as_i64().unwrap(), 500_000);
    let done = publish(&mut c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let rid = done["resultId"].as_str().unwrap().to_owned();
    let sa = query(&c, &json!({"view": "sources", "party": a, "resultId": rid})).unwrap();
    let sra = sa["rows"].as_array().unwrap();
    assert!(
        sra.iter().any(|r| r["voucher"] == "记-1"
            && r["memo"] == "赊销"
            && r["amount"] == "20.0000"
            && r["unit"] == a),
        "甲部来源应含原凭证：{sa}"
    );
    let sb = query(&c, &json!({"view": "sources", "party": b, "resultId": rid})).unwrap();
    let srb = sb["rows"].as_array().unwrap();
    assert!(!srb.is_empty());
    assert!(srb.iter().all(|r| r["unit"] == b), "乙部来源不得串入甲部：{sb}");
    assert!(srb.iter().all(|r| r["voucher"] != "记-1"), "乙部不计甲部凭证：{sb}");

    // 5. 导出回读：结果页两户独立列示、余额准确；原账科目核对可追原码。
    let bytes = crate::aging::excel::export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
    crate::aging::excel::verify_workbook_bytes(&bytes).unwrap();
    let out_path = dir.join(format!("匿名导出-{stamp}.xlsx"));
    std::fs::write(&out_path, &bytes).unwrap();
    let mut ow = open_workbook_auto(&out_path).unwrap();
    assert!(ow.sheet_names().contains(&"账龄计算结果".to_string()));
    let rr_range = ow.worksheet_range("账龄计算结果").unwrap();
    let rr: Vec<Vec<String>> = rr_range
        .rows()
        .map(|r| r.iter().map(|v| v.to_string()).collect())
        .collect();
    let find_row = |party: &str| {
        rr.iter()
            .find(|r| r.get(3).map(String::as_str) == Some(party))
            .unwrap_or_else(|| panic!("导出结果缺少 {party}：{rr:?}"))
            .clone()
    };
    let ex_a = find_row(a);
    assert_eq!(ex_a[12], "120", "甲部期末=期初100+发生20：{ex_a:?}");
    let ex_b = find_row(b);
    assert_eq!(ex_b[12], "50", "乙部期末=期初50：{ex_b:?}");
    assert!(rr.iter().skip(1).all(|r| r.get(3).map(String::as_str) != Some(crate::aging::classify::BLANK_DETAIL)));
    assert!(ow.sheet_names().contains(&"原账科目核对".to_string()));
    let cr_range = ow.worksheet_range("原账科目核对").unwrap();
    let cr: Vec<Vec<String>> = cr_range
        .rows()
        .map(|r| r.iter().map(|v| v.to_string()).collect())
        .collect();
    for raw_code in ["112201", "112202"] {
        assert!(
            cr.iter().skip(1).any(|r| r[0] == raw_code && r[1] == "1122"),
            "原账科目核对应列原码 {raw_code}：{cr:?}"
        );
    }
}

/// 空维度占位（U+E0002）不冒充客商：H 占位与 J 空维度归同一原科目匿名户，
/// 多段仅占位按无辅助处理，真实其他辅助保留；匿名牌据仍按缺少结算客户拒绝。
#[test]
fn 空维度占位不冒充客商且H占位与J空维度同户() {
    let mark = crate::importer::dims::missing("客户", None);
    let pair = ["C01".to_string(), "占位名".to_string()];
    let mark2 = crate::importer::dims::missing("供应商", Some(&pair));
    let both = format!("{mark2}；{mark}");
    assert!(party_of(&mark, "", "", 2025).is_none(), "单段空列占位不得冒充客商");
    assert!(party_of(&both, "", "", 2025).is_none(), "多段仅占位不得冒充客商");
    assert_eq!(
        party_of(&mark, "丙", "", 2025).unwrap().raw,
        "丙",
        "占位与空维度同样回退客商列"
    );
    let mixed = format!("客户:甲；{mark}");
    let id = party_of(&mixed, "", "", 2025).unwrap();
    assert_eq!(id.raw, "甲");
    assert_eq!(id.key, "2025:客户:甲");
    let other = format!("项目:工程A；{mark}");
    let p = party_of(&other, "", "", 2025).unwrap();
    assert_eq!(p.raw, "项目:工程A");
    assert_eq!(p.unit, "项目:工程A");

    let c = fresh();
    ins_b(&c, 202501, "1122", "应收账款", 100_000, 0, 0, 100_000);
    ins_h(&c, 202501, "1122", "应收账款", &mark, 60_000, 0, 0, 60_000);
    ins_h(&c, 202501, "112201", "应收账款—甲部", &mark, 40_000, 0, 0, 40_000);
    ins_j(&c, 202501, "2025-01-10", "记", "1", "1122", "应收账款", "赊销", 20_000, 0, "");
    ins_j(&c, 202501, "2025-01-10", "记", "1", "6001", "主营业务收入", "销售", 0, 20_000, "");
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    let a = "无辅助 · 应收账款（1122）";
    let b = "无辅助 · 应收账款—甲部（112201）";
    assert_eq!(part_of(&open, "1122", a), 60_000);
    assert_eq!(part_of(&open, "112201", b), 40_000);
    assert!(
        open.parts.keys().all(|(_, u)| !u.contains("客户（空）")),
        "占位不得成为伪客商户：{:?}",
        open.parts
    );
    assert!(
        open.identities
            .get(&("1122".to_string(), a.to_string()))
            .is_some_and(|k| k.contains("1122")),
        "匿名户应有原码身份：{:?}",
        open.identities
    );
    let input = build(
        &c,
        "2025-01-01",
        "2025-01-31",
        &[365, 730, 1095, 1460, 1825],
        false,
        &[],
        &[],
    )
    .unwrap();
    assert!(input.journal.iter().any(|r| r.code == "1122" && r.unit == a));
    let x = calculate(&c, &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"})).unwrap();
    let rows = x["results"].as_array().unwrap();
    let ra = rows.iter().find(|r| r["unit"] == a).expect("匿名科目户");
    assert_eq!(ra["closing"].as_i64().unwrap(), 80_000);
    assert_eq!(rows.iter().filter(|r| r["unit"] == a).count(), 1, "H 占位与 J 空维度应同户");

    // 占位序时行在票据开关打开时仍按匿名缺少结算客户拒绝，不得放行。
    let c2 = fresh();
    ins_b(&c2, 202501, "1121", "应收票据", 100_000, 0, 0, 100_000);
    ins_j(&c2, 202501, "2025-01-05", "记", "1", "1121", "应收票据", "收票", 100_000, 0, &mark);
    let err = calculate(
        &c2,
        &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31", "includeBills": true}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("缺少结算客户"), "{err}");
}

/// 匿名统一为“无辅助 · 原名（原码）”：别名本身带括号也不撞码，新增同名码不改旧户；
/// 真实客商带“实名 · 无辅助 · …”等连续前缀时转义仍互不碰撞。
#[test]
fn 匿名稳定原码身份与转义真实名不碰撞() {
    let c = fresh();
    ins_b(&c, 202501, "112205", "应收账款—同名（112206）", 10_000, 0, 0, 10_000);
    ins_b(&c, 202501, "112207", "应收账款—同名", 20_000, 0, 0, 20_000);
    ins_b(&c, 202501, "112208", "应收账款—同名", 30_000, 0, 0, 30_000);
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    let a = "无辅助 · 应收账款—同名（112206）（112205）";
    let b = "无辅助 · 应收账款—同名（112207）";
    let d = "无辅助 · 应收账款—同名（112208）";
    assert_eq!(part_of(&open, "112205", a), 10_000);
    assert_eq!(part_of(&open, "112207", b), 20_000);
    assert_eq!(part_of(&open, "112208", d), 30_000);
    assert_eq!(open.parts.len(), 3, "不同原码不得撞名合并：{:?}", open.parts);

    let c2 = fresh();
    ins_h(&c2, 202501, "1122", "应收账款", "客户:无辅助 · 甲", 10_000, 0, 0, 10_000);
    ins_h(&c2, 202501, "1122", "应收账款", "客户:实名 · 无辅助 · 甲", 20_000, 0, 0, 20_000);
    let open2 = day_open(&c2, "2025-01-01", &aliases).unwrap();
    let u1 = "实名 · 无辅助 · 甲";
    let u2 = "实名 · 实名 · 无辅助 · 甲";
    assert_eq!(part_of(&open2, "1122", u1), 10_000);
    assert_eq!(part_of(&open2, "1122", u2), 20_000);
    assert!(!crate::aging::classify::is_anonymous_unit(u1));
    assert!(!crate::aging::classify::is_anonymous_unit(u2));
}

/// 匿名按原码身份核验手动期初与模板/来源；错误原码键拒绝，旧无歧义配置兼容并规范化，
/// 旧多匿名同名配置不得自动套用。
#[test]
fn 匿名原码身份核验期初分配与旧配置兼容() {
    let mut c = fresh();
    ins_b(&c, 202501, "112202", "应收账款—同名", 20_000, 0, 0, 20_000);
    ins_b(&c, 202501, "112203", "应收账款—同名", 30_000, 0, 0, 30_000);
    ins_b(&c, 202501, "112204", "应收账款—独户", 40_000, 0, 0, 40_000);
    save_settings(
        &c,
        &json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31", "limitsDays": [365, 730, 1095, 1460, 1825]}),
    )
    .unwrap();
    let aliases = std::collections::HashMap::new();
    let open = day_open(&c, "2025-01-01", &aliases).unwrap();
    let u2 = "无辅助 · 应收账款—同名（112202）";
    let u3 = "无辅助 · 应收账款—同名（112203）";
    let u4 = "无辅助 · 应收账款—独户（112204）";
    let k2 = open
        .identities
        .get(&("112202".to_string(), u2.to_string()))
        .cloned()
        .expect("匿名户应有稳定原码身份");
    let k3 = open
        .identities
        .get(&("112203".to_string(), u3.to_string()))
        .cloned()
        .expect("匿名户应有稳定原码身份");
    assert!(k2.contains("112202") && k3.contains("112203") && k2 != k3);

    let alloc = |unit: &str, buckets: Vec<i64>, key: &str| {
        crate::aging::input::Allocation {
            code: "1122".into(),
            unit: unit.into(),
            direction: "debit".into(),
            buckets,
            source: "手工".into(),
            file: String::new(),
            sheet: String::new(),
            row: 0,
            party_key: key.into(),
            confirmed: false,
        }
    };
    // 显示名正确但原码键指向别户：拒绝，不得凭显示名套用。
    crate::aging::input::save_allocations(&c, &[alloc(u2, vec![20_000, 0, 0, 0, 0, 0], &k3)])
        .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty(), "原码身份不一致不得套用：{kept:?} {notes:?}");
    assert!(notes.iter().any(|n| n.contains("不一致") || n.contains("拒绝")), "{notes:?}");

    // 正确原码键保留；旧无歧义匿名单位兼容并规范化为新标识。
    crate::aging::input::save_allocations(&c, &[alloc(u2, vec![20_000, 0, 0, 0, 0, 0], &k2)])
        .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 1, "{notes:?}");
    assert_eq!(kept[0].unit, u2);
    crate::aging::input::save_allocations(
        &c,
        &[alloc("无辅助 · 应收账款—独户", vec![40_000, 0, 0, 0, 0, 0], "")],
    )
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert_eq!(kept.len(), 1, "旧无歧义匿名配置应兼容：{notes:?}");
    assert_eq!(kept[0].unit, u4, "兼容后按新原码标识套用");
    let input = build(
        &c,
        "2025-01-01",
        "2025-12-31",
        &[365, 730, 1095, 1460, 1825],
        false,
        &[],
        &kept,
    )
    .unwrap();
    let row = input.opening.iter().find(|r| r.unit == u4).expect("独户期初");
    assert_eq!(row.buckets[0], 40_000);

    // 旧同名多匿名户不得自动套用到任一户。
    crate::aging::input::save_allocations(
        &c,
        &[alloc("无辅助 · 应收账款—同名", vec![20_000, 0, 0, 0, 0, 0], "")],
    )
    .unwrap();
    let (kept, notes) = allocation_check(&c).unwrap();
    assert!(kept.is_empty(), "旧同名多匿名户不得自动套用：{kept:?} {notes:?}");
}

fn 核对行<'a>(r: &'a Value, key: &str, code: &str) -> &'a Value {
    r[key].as_array().unwrap().iter().find(|x| x["raw"] == code).unwrap()
}

#[test]
fn 工作包一_无辅助多末级与已清分支独立核对() {
    let c = fresh();
    for (code, op, cl) in [
        ("2202", -90_0000, -60_0000),
        ("220201", -60_0000, -60_0000),
        ("220202", -30_0000, 0),
    ] {
        ins_b(&c, 202501, code, "应付账款", op, cl - op, 0, cl);
    }
    ins_j(&c, 202501, "2025-01-31", "记", "1", "220202", "应付账款", "清偿", 30_0000, 0, "");
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31"})).unwrap();
    let r = &x["reconcile"];
    assert_eq!(核对行(r, "subjectStart", "220201")["parts"], "-60.0000");
    assert_eq!(核对行(r, "subjectCutoff", "220202")["parts"], "0.0000");
    assert_eq!(核对行(r, "subjectCutoff", "2202")["parts"], "-60.0000");
    assert_eq!(r["blockers"], json!([]));
    assert_eq!(x["preview"], false);
}

#[test]
fn 工作包一_同户两末级各差一分不能互相掩盖() {
    let c = fresh();
    ins_b(&c, 202501, "1122", "应收账款", 30_0000, 0, 0, 30_0000);
    for (code, op, cl) in [("112201", 10_0000, 10_0100), ("112202", 20_0000, 19_9900)] {
        ins_b(&c, 202501, code, "应收账款", op, 0, 0, cl);
        ins_h(&c, 202501, code, "应收账款", "客户:甲", op, 0, 0, cl);
    }
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31"})).unwrap();
    let r = &x["reconcile"];
    for (code, gap) in [("112201", "-0.0100"), ("112202", "0.0100"), ("1122", "0.0000")] {
        assert_eq!(核对行(r, "subjectCutoff", code)["gap"], gap);
    }
    assert!(r["blockers"].to_string().contains("科目控制数缺口"));
    assert_eq!(x["preview"], true);
    assert_eq!(x["exportable"], false);
}

#[test]
fn 工作包一_父级滚算包含本级和多级子账各一次() {
    let c = fresh();
    for code in ["1122", "112201", "11220101"] {
        ins_b(&c, 202511, code, "应收账款", 50_0000, 0, 0, 50_0000);
    }
    for (code, dr, cr) in [("1122", 3_0000, 0), ("112201", 0, 5_0000), ("11220101", 7_0000, 0)] {
        ins_j(&c, 202512, "2025-12-31", "记", "1", code, "应收账款", "往来", dr, cr, "");
    }
    let x = calculate(&c, &json!({"startDate":"2025-11-01","cutoffDate":"2025-12-31"})).unwrap();
    let r = &x["reconcile"];
    for (code, amount) in [("1122","55.0000"), ("112201","52.0000"), ("11220101","57.0000")] {
        let row = 核对行(r, "subjectCutoff", code);
        assert_eq!(row["control"], amount);
        assert_eq!(row["parts"], amount);
        assert_eq!(row["basis"], "滚算");
    }
    assert_eq!(r["blockers"], json!([]));
}

#[test]
fn 工作包一_查询汇总只取不重叠顶层() {
    let mut c = fresh();
    for (code, v) in [("1122",30_0000), ("112201",10_0000), ("112202",20_0000)] {
        ins_b(&c, 202501, code, "应收账款", v, 0, 0, v);
    }
    let x = publish(&mut c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31"})).unwrap();
    let r = query(&c, &json!({"view":"reconcile","resultId":x["resultId"]})).unwrap();
    assert_eq!(r["rows"][0]["control"], "30.0000");
    assert_eq!(r["rows"][0]["controlGap"], "0.0000");
}

#[test]
fn 工作包一_范围外缺口和关闭票据不阻断() {
    let c = fresh();
    ins_b(&c, 202501, "1122", "应收账款", 10_0000, 0, 0, 10_0000);
    for (code, name) in [("100207","银行存款"), ("112101","应收票据")] {
        ins_b(&c, 202502, code, name, 1_0000, 0, 0, 1_0000);
        ins_h(&c, 202502, code, name, "客户:甲", 1_0000, 0, 0, 1_0000);
    }
    let run = |bills| calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31","includeBills":bills})).unwrap();
    let x = run(false);
    assert_eq!(x["reconcile"]["startGaps"], json!([]));
    assert_eq!(x["reconcile"]["blockers"], json!([]));
    assert_eq!(x["exportable"], true);
    let y = run(true);
    assert!(y["reconcile"]["startGaps"].to_string().contains("112101"));
    assert!(!y["reconcile"]["blockers"].to_string().contains("100207"));
    assert_eq!(y["preview"], true);
}

#[test]
fn 工作包一_跨年相反余额缺行与明确为零分别披露() {
    let c = fresh();
    for p in [202512, 202601] {
        ins_b(&c, p, "1122", "应收账款", 0, 0, 0, 0);
    }
    for (unit, v) in [("客户:甲", 20_0000), ("客户:乙", -20_0000)] {
        ins_h(&c, 202512, "112201", "应收账款", unit, v, 0, 0, v);
    }
    ins_h(&c, 202601, "112201", "应收账款", "客户:乙", 0, 0, 0, 0);
    let x = calculate(&c, &json!({"startDate":"2025-12-01","cutoffDate":"2026-01-31"})).unwrap();
    let r = &x["reconcile"];
    let rows = r["yearBridges"].as_array().expect("须列跨年分户依据");
    assert_eq!(rows.len(), 2);
    let a = rows.iter().find(|v| v["unit"] == "甲").unwrap();
    let b = rows.iter().find(|v| v["unit"] == "乙").unwrap();
    assert_eq!(a["previous"], "20.0000");
    assert_eq!(a["status"], "缺行");
    assert!(a["opening"].is_null() && a["gap"].is_null());
    assert_eq!(b["previous"], "-20.0000");
    assert_eq!(b["opening"], "0.0000");
    assert_eq!(b["gap"], "20.0000");
    assert_eq!(b["status"], "明确为零");
    assert!(r["blockers"].to_string().contains("跨年"));
    assert_eq!(x["preview"], true);
    assert_eq!(x["exportable"], false);
    assert_eq!(r["accounts"].as_array().unwrap().len(), 2);
}

#[test]
fn 工作包一_跨年同码改名与覆盖不全不冒充已衔接() {
    let c = fresh();
    for (code, old, new) in [
        ("112201", "客户:A1 甲", "客户:A1 乙"),
        ("112202", "客户:丙", "客户:丙"),
        ("112203", "客户:丁", "客户:丁"),
    ] {
        for (p, unit) in [(202512, old), (202601, new)] {
            ins_b(&c, p, code, "应收账款", 1_0000, 0, 0, 1_0000);
            ins_h(&c, p, code, "应收账款", unit, 1_0000, 0, 0, 1_0000);
        }
    }
    c.execute("UPDATE entries SET coverage='部分' WHERE code='112202' AND k='H' AND p=202601", []).unwrap();
    let x = calculate(&c, &json!({"startDate":"2025-12-01","cutoffDate":"2026-01-31"})).unwrap();
    let r = &x["reconcile"];
    assert_eq!(核对行(r, "yearBridges", "112201")["status"], "身份变化");
    let partial = 核对行(r, "yearBridges", "112202");
    assert_eq!(partial["status"], "覆盖不全");
    assert!(partial["gap"].is_null());
    assert!(!r["yearBridges"].to_string().contains("112203"));
    assert_eq!(x["exportable"], false);
}

#[test]
fn 工作包一_损益名称含往来字样不纳入且同因缺口归并() {
    let c = fresh();
    ins_b(&c, 202502, "699901", "信用减值损失—应收账款减值损失", 0, 0, 0, 0);
    ins_b(&c, 202501, "1122", "应收账款", 0, 0, 0, 0);
    for unit in ["客户:甲", "客户:乙", "客户:丙"] {
        ins_h(&c, 202502, "1122", "应收账款", unit, 1_0000, 0, 0, 1_0000);
    }
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31"})).unwrap();
    let r = &x["reconcile"];
    assert!(!r.to_string().contains("699901"));
    assert_eq!(r["startGaps"].as_array().unwrap().len(), 1);
    assert_eq!(r["startDetails"].as_array().unwrap().len(), 3);
    assert_eq!(r["blockers"].as_array().unwrap().iter()
        .filter(|x| x.as_str().unwrap().contains("起算日")).count(), 1);
    assert_eq!(x["preview"], true);
}

#[test]
fn 工作包一_完整月末父级直记不误报也不掩盖真差额() {
    let c = fresh();
    ins_b(&c, 202501, "1122", "应收账款", 10_0000, 5_0000, 0, 15_0000);
    ins_b(&c, 202501, "112201", "应收账款甲", 10_0000, 0, 0, 10_0000);
    ins_j(&c, 202501, "2025-01-03", "记", "1", "1122", "应收账款", "直记", 5_0000, 0, "");
    let run = || calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31"})).unwrap();
    let x = run();
    assert_eq!(x["reconcile"]["blockers"], json!([]));
    assert_eq!(核对行(&x["reconcile"], "subjectCutoff", "1122")["basis"], "原表");
    c.execute("UPDATE entries SET closing=150100 WHERE k='B' AND code='1122'", []).unwrap();
    let y = run();
    assert_eq!(核对行(&y["reconcile"], "subjectCutoff", "1122")["gap"], "-0.0100");
    assert_eq!(y["exportable"], false);
}

#[test]
fn 工作包一_范围外归并冲突不影响正常分户() {
    let mut c = fresh();
    save(&mut c, vec![
        balance("202501,1122,应收账款,10,0,0,10"),
        aux("202501,1122,应收账款,甲,10,,,10\n202501,1002,银行存款,乙,20,,,20\n202501,1002,银行存款,丙,30,,,30"),
    ]);
    crate::db::put(&c, "财务分析", &json!({"aliases":[
        {"year":2025,"type":"客户","name":"乙","id":"P1","label":"丙"}
    ]}).to_string()).unwrap();
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31"})).unwrap();
    assert_eq!(x["reconcile"]["blockers"], json!([]));
    assert_eq!(x["exportable"], true);
}

#[test]
fn 工作包一_次年新增零户只列明细不计入断档() {
    let c = fresh();
    for p in [202512, 202601] {
        ins_b(&c, p, "1122", "应收账款", 10_0000, 0, 0, 10_0000);
        ins_h(&c, p, "1122", "应收账款", "客户:甲", 10_0000, 0, 0, 10_0000);
    }
    ins_h(&c, 202601, "1122", "应收账款", "客户:乙", 0, 0, 0, 0);
    let x = calculate(&c, &json!({"startDate":"2025-12-01","cutoffDate":"2026-01-31"})).unwrap();
    let r = &x["reconcile"];
    assert_eq!(r["yearBridges"], json!([]));
    let info = &r["yearObservations"][0];
    assert_eq!(info["unit"], "乙");
    assert!(info["previous"].is_null() && info["gap"].is_null());
    assert_eq!(info["opening"], "0.0000");
    assert_eq!(info["blocking"], false);
    assert!(!r["blockers"].to_string().contains("跨年"));
}

#[test]
fn 并列客商跨部门项目统一核销并保留原维度() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("辅助余额", concat!(
            "期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n",
            "202501,1122,应收账款,甲,一标,60,,,60\n",
            "202501,1122,应收账款,甲,二标,40,,,40"
        )),
        sheet("序时账", concat!(
            "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,部门\n",
            "202502,2025-02-01,记,1,1122,应收账款,收款,,80,甲,财务部\n",
            "202503,2025-03-01,记,2,1122,应收账款,销售,10,,甲,业务部"
        )),
    ]);
    let open = day_open(&c, "2025-01-01", &Default::default()).unwrap();
    assert_eq!(part_of(&open, "1122", "甲"), 100_0000, "{:?}", open.parts);
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-12-31"})).unwrap();
    assert_eq!(x["results"].as_array().unwrap().len(), 1);
    let r = &x["results"][0];
    assert_eq!(r["unit"], "甲");
    assert_eq!(r["closing"], 30_0000);
    assert_eq!(r["entries"][0]["amount"], 20_0000);
    let src = query(&c, &json!({"view":"sources","source":"trial","trial":x,"party":"甲"})).unwrap();
    assert!(src["rows"].to_string().contains("部门:业务部"));
    assert_eq!(party_of("客户:甲；独立结算项目:一标", "甲", "甲", 2025).unwrap().unit, "客户:甲；独立结算项目:一标");
    assert_eq!(party_of("客户:甲；供应商:乙", "甲", "甲", 2025).unwrap().unit, "客户:甲；供应商:乙");
}

#[test]
fn 期初合并同一客商仍可追溯两个项目原户() {
    let mut c = fresh();
    save(&mut c, vec![sheet("辅助余额", concat!(
        "期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n",
        "202501,1122,应收账款,甲,一期,50,,,50\n",
        "202501,1122,应收账款,甲,二期,50,,,50"
    ))]);
    let o = day_open(&c,"2025-01-01",&Default::default()).unwrap();
    assert_eq!(part_of(&o,"1122","甲"),100_0000);
    let keys = &o.identities[&("1122".into(),"甲".into())];
    assert!(keys.contains("客户:甲；项目:一期") && keys.contains("客户:甲；项目:二期"),"{keys}");
}

#[test]
fn 同表同户多行逐笔合计且不同来源不叠加() {
    let c = fresh();
    for (src, line, amount) in [(1, 2, 37), (1, 3, 0), (1, 4, 37), (2, 2, 74)] {
        ins_h(&c, 202501, "1122", "应收账款", "客户:甲", amount, 0, 0, amount);
        c.execute("UPDATE entries SET src=?1,line=?2,row_role='辅助明细' WHERE id=last_insert_rowid()",
            [src, line]).unwrap();
    }
    ins_b(&c, 202501, "1122", "应收账款", 74, 0, 0, 74);
    let open = day_open(&c, "2025-01-01", &Default::default()).unwrap();
    assert_eq!(part_of(&open, "1122", "甲"), 74);
    assert!(open.gaps.is_empty());
    let close = day_open(&c, "2025-02-01", &Default::default()).unwrap();
    assert_eq!(part_of(&close, "1122", "甲"), 74);
}

#[test]
fn 五丙_m1_纯项目不得对抵或转户() {
    let c = fresh();
    ins_h(
        &c,
        202501,
        "1221",
        "其他应收款",
        "项目:工程A",
        100_0000,
        0,
        0,
        100_0000,
    );
    ins_h(
        &c,
        202501,
        "2241",
        "其他应付款",
        "项目:工程A",
        -20_0000,
        0,
        0,
        -20_0000,
    );
    ins_j(
        &c,
        202502,
        "2025-02-10",
        "记",
        "1",
        "1221",
        "其他应收款",
        "往来转户",
        0,
        40_0000,
        "项目:工程A",
    );
    ins_j(
        &c,
        202502,
        "2025-02-10",
        "记",
        "1",
        "1221",
        "其他应收款",
        "往来转户",
        40_0000,
        0,
        "部门:财务部",
    );
    let x = calculate(&c, &json!({"startDate":"2025-01-01","cutoffDate":"2025-02-28"})).unwrap();
    assert!(x["offsets"].as_array().unwrap().iter().all(|o| o["offset"] == 0));
    assert_eq!(x["pending"], json!([]));
    assert_eq!(x["records"], json!([]));
    assert_eq!(x["results"].as_array().unwrap().len(), 3);
}

#[test]
fn 五丙_m2_非标暂估简称() {
    for name in [
        "暂估应付",
        "暂估应收",
        "暂估应付款",
        "暂估应收款",
        "暂估其他应付",
        "暂估预收款",
        "暂估合同资产",
    ] {
        let c = fresh();
        ins_h(&c, 202501, "990101", name, "客户:甲", 30_0000, 0, 0, 30_0000);
        let x = calculate(
            &c,
            &json!({"startDate":"2025-01-01","cutoffDate":"2025-01-31",
            "subjectScope":[{"level":"9901","category":"其他应收款"}]}),
        )
        .unwrap();
        assert!(x.to_string().contains("属暂估往来"), "{name}");
        assert_eq!(
            classify::temporary_name(&format!("工程{name}明细"), "990101"),
            name
        );
    }
}

#[test]
fn 五丙_b1_辅助票号与月中滚算() {
    let c = fresh();
    for (number, amount) in [("甲一", 700000), ("甲二", 300000)] {
        ins_h(
            &c,
            202501,
            "112101",
            "应收票据商业承兑",
            &format!("客户:甲；票据号:{number}"),
            amount,
            0,
            0,
            amount,
        );
    }
    ins_j(
        &c,
        202501,
        "2025-01-05",
        "记",
        "1",
        "112101",
        "应收票据商业承兑",
        "兑付",
        0,
        100000,
        "客户:甲；票据号:甲二",
    );
    let input = build(&c, "2025-01-10", "2025-01-31", &[], true, &[], &[]).unwrap();
    let layers: Vec<_> = input
        .opening
        .iter()
        .map(|r| (r.unit.as_str(), r.bill.as_str(), r.debit))
        .collect();
    assert_eq!(layers, [("甲", "甲一", 700000), ("甲", "甲二", 200000)]);
}

#[test]
fn 五丙_b1_月中无号兑付不产生虚假负票() {
    let c = fresh();
    ins_h(
        &c,
        202501,
        "112101",
        "应收票据商业承兑",
        "客户:甲；票据号:A",
        700000,
        0,
        0,
        700000,
    );
    ins_j(
        &c,
        202501,
        "2025-01-05",
        "记",
        "1",
        "112101",
        "应收票据商业承兑",
        "兑付",
        0,
        100000,
        "客户:甲",
    );
    let input = build(&c, "2025-01-10", "2025-01-31", &[], true, &[], &[]).unwrap();
    assert_eq!(input.opening.len(), 1);
    assert_eq!(input.opening[0].bill, "A");
    assert_eq!(input.opening[0].debit, 600000);
}


#[test]
fn 五丙_b4_两原码指定档不互换() {
    let c = fresh();
    for (code, amount) in [("220201", -300000), ("220202", -700000)] {
        ins_h(&c, 202501, code, "应付账款暂估", "客户:甲", amount, 0, 0, amount);
    }
    let allocations: Vec<crate::aging::input::Allocation> = serde_json::from_value(json!([
        {"code":"220202","unit":"甲","direction":"credit","buckets":[700000,0],"source":"手工"},
        {"code":"220201","unit":"甲","direction":"credit","buckets":[0,300000],"source":"手工"}
    ])).unwrap();
    let x = build(&c, "2025-01-01", "2025-12-31", &[365], false, &[], &allocations).unwrap();
    assert_eq!(x.opening.len(), 2);
    assert_eq!(x.opening[0].original_code, "220201");
    assert_eq!(x.opening[0].buckets, [0, 300000]);
    assert_eq!(x.opening[1].original_code, "220202");
    assert_eq!(x.opening[1].buckets, [700000, 0]);
}
