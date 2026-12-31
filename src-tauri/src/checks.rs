use super::*;
#[path="核算验收.rs"]
mod scopes;
#[path = "任意调整期测试.rs"]
mod adjustments;
#[path = "business_tests.rs"]
mod business;
#[path = "余额推算测试.rs"]
mod rolling;
#[path = "年度取数测试.rs"]
mod 年度取数;
#[path = "账表衔接测试.rs"]
mod 衔接;
use db::{
    audit::{mark, sets},
    query::{query, Query},
};
use importer::{
    read::{read, Sheet},
    Batch,
};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
fn path(ext: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    PathBuf::from(format!(
        "target/实测-{}-{}-{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        ext
    ))
}
fn fresh() -> Connection {
    db::open(&path("auditbook")).unwrap()
}
fn sheet(file: &str, s: &str) -> Sheet {
    Sheet {
        file: file.into(),
        sheet: "表一".into(),
        format: "CSV".into(),
        merges: vec![],
        rows: s
            .lines()
            .map(|l| l.split(',').map(str::to_owned).collect())
            .collect(),
        ..Default::default()
    }
}
const J: &str =
    "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,状态,备用";
const B:&str="公司,账簿,期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,本年累计借方,本年累计贷方";
pub(crate) fn journal(p: i64, n: i64) -> Sheet {
    let day = format!("{}-{:02}-01", p / 100, (p % 100).min(12));
    sheet("序时账",&format!("{J}\n甲,主,{p},{day},记,0001,001,应收账款,收款,{n},,甲方,,5\n甲,主,{p},{day},记,0001,002,收入,销售,,{n},,,5"))
}
#[test]
#[ignore = "需要 Excel 生成的原生格式样本"]
fn 导入05_四种原生格式() {
    for ext in ["xls", "xlsb", "xlsm", "xlsx"] {
        let p = PathBuf::from(format!("target/原生格式样本/格式测试.{ext}"));
        let mut c = fresh();
        let input = read(&p).unwrap();
        let v = save(&mut c, input);
        assert_eq!(v["saved"][0][2], "2");
        let t = query(&c, &q("序时账")).unwrap();
        assert_eq!(t.dr, 1000000);
        assert_eq!(t.dr, t.cr);
        let row = t.read(&c, 0, 2).unwrap();
        assert_eq!(row[0][1], "000001");
        assert_eq!(row[1][2], "002");
        println!("{ext} 两行金额与凭证号、科目编码回读一致");
    }
}

#[test]
fn 性能06_快照固定与版本迁移() {
    let file = path("auditbook");
    let legacy = Connection::open(&file).unwrap();
    legacy.execute_batch("CREATE TABLE schema_version(id INTEGER PRIMARY KEY,version INTEGER);INSERT INTO schema_version VALUES(1,1);").unwrap();
    drop(legacy);
    let mut c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT version FROM schema_version"), 7);
    save(&mut c, vec![journal(202612, 100)]);
    let tbl = Arc::new(query(&c, &q("序时账")).unwrap());
    let sel = exporter::Selection::new(&c, tbl, &[], "全部筛选结果").unwrap();
    let snap =
        Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    snap.execute_batch("BEGIN;SELECT version FROM schema_version;")
        .unwrap();
    save(&mut c, vec![journal(202612, 200)]);
    drop(c);
    let p = path("xlsx");
    fs::write(&p, sel.render(&snap, false, |_| Ok(())).unwrap()).unwrap();
    assert_eq!(read(&p).unwrap()[0].rows[2][6], "100");
    drop(snap);
    let c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM entries"), 2000000);
}
#[test]
fn 导入07_只补新与更新逐月差异() {
    let mut c = fresh();
    save(&mut c, (1..=9).map(|m| journal(202600 + m, 10)).collect());
    let batch = preview(
        &mut c,
        (1..=12)
            .map(|m| journal(202600 + m, if m == 6 { 20 } else { 10 }))
            .collect(),
    );
    assert_eq!(batch.summary["overlap"].as_array().unwrap().len(), 9);
    assert_eq!(
        batch.summary["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x[1] == "202606")
            .unwrap()[2],
        "2"
    );
    assert_eq!(batch.summary["modes"]["补新"]["amounts"][0][2], "1200000");
    assert_eq!(batch.summary["modes"]["更新"]["amounts"][0][2], "1300000");
    batch.commit(&mut c, "补新").unwrap();
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM entries"), 1200000);
    save(&mut c, vec![journal(202606, 20)]);
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM entries"), 1300000);
}
#[test]
fn 导入08_累计覆盖和缺失月份() {
    let mut c = fresh();
    let make = |p, n| {
        sheet(
            "累计余额",
            &format!("期间,科目编码,年初余额,累计借方,累计贷方,期末余额\n{p},001,0,{n},0,{n}"),
        )
    };
    save(&mut c, vec![make(202609, 90)]);
    let b = preview(&mut c, vec![make(202612, 120)]);
    assert!(!b.summary["cumulative"].as_array().unwrap().is_empty());
    b.commit(&mut c, "更新").unwrap();
    let t = query(
        &c,
        &Query {
            from: 202610,
            to: 202612,
            ..q("余额")
        },
    )
    .unwrap();
    assert_eq!(t.rows[0][5], "90.00");
    assert_ne!(t.rows[0][6], "120.00");
    assert!(t.rows[0][13].contains("无法拆月"));
}
#[test]
fn 导入01_方向红字与合并续行() {
    use importer::parse::amount;
    assert_eq!(amount("1.23445").unwrap(), Some(12344));
    assert_eq!(amount("(1,000.00015)").unwrap(), Some(-10000002));
    assert!(amount("abc").is_err());
    let file = path("xlsx");
    let mut w = rust_xlsxwriter::Workbook::new();
    let s = w.add_worksheet();
    s.write_row(0, 0, ["凭证日期", "凭证号", "科目编码", "借贷方向", "金额"])
        .unwrap();
    for (j, v) in ["2026-02-01", "0002"].iter().enumerate() {
        s.merge_range(1, j as u16, 2, j as u16, v, &rust_xlsxwriter::Format::new())
            .unwrap();
    }
    s.write_row(1, 2, ["0001", "借", "-20"]).unwrap();
    s.write_row(2, 2, ["0002", "贷", "-20"]).unwrap();
    w.save(&file).unwrap();
    let mut c = fresh();
    save(&mut c, read(&file).unwrap());
    assert_eq!(scalar(&c, "SELECT count(DISTINCT v) FROM entries"), 1);
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM entries"), -200000);
}
#[test]
#[ignore = "实际写满分表并回读"]
fn 性能06_正式跨表边界() {
    let c = fresh();
    let mut t = db::query::Table::small("科目编码|借方金额");
    let n = exporter::CAP + 1;
    t.rows = (0..n)
        .map(|i| vec![format!("{i:010}"), "1.00".to_owned()])
        .collect();
    let sel = exporter::Selection::new(&c, Arc::new(t), &[], "整表").unwrap();
    let p = path("xlsx");
    let clock = Instant::now();
    fs::write(&p, sel.render(&c, false, |_| Ok(())).unwrap()).unwrap();
    println!(
        "写入 {n} 行 {:?} {} 字节 {}",
        clock.elapsed(),
        fs::metadata(&p).unwrap().len(),
        p.display()
    );
    let out = read(&p).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].rows.len(), 1048576);
    assert_eq!(out[1].rows.len(), 3);
    assert_eq!(out[0].rows[1][1], "1048574");
    assert_eq!(out[0].rows[1048575][0], "0001048573");
    assert_eq!(out[1].rows[2][0], "0001048574");
    assert_eq!(out[1].rows[1][1], "1");
    println!(
        "已回读表头、合计和交界，共 {:?} 峰值 MiB {:?}",
        clock.elapsed(),
        memory()
    );
}

fn bal(p: i64, n: i64) -> Sheet {
    sheet(
        "余额",
        &format!(
            "{B}\n甲,主,{p},001,应收账款,0,{n},0,{n},999,0\n甲,主,{p},002,收入,0,0,{n},-{n},0,999"
        ),
    )
}
fn preview(c: &mut Connection, s: Vec<Sheet>) -> Batch {
    let mut b = Batch::new(c, s).unwrap();
    b.preview(c).unwrap();
    b
}
fn save(c: &mut Connection, s: Vec<Sheet>) -> Value {
    preview(c, s).commit(c, "更新").unwrap()
}
fn q(page: &str) -> Query {
    Query {
        page: page.into(),
        ..Default::default()
    }
}
fn scalar(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}
#[test]
fn 导入01至03_模板直导试算与包内重导() {
    let mut c = fresh();
    let mut a = journal(202601, 10);
    a.rows.push(vec![]);
    a.rows.push(a.rows[0].clone());
    a.rows.push(vec!["合计".into()]);
    let pre = preview(&mut c, vec![a, bal(202601, 10)]);
    assert_eq!(pre.summary["direct"], false);
    assert_eq!(pre.summary["failed"], 0, "{}", pre.summary);
    pre.commit(&mut c, "更新").unwrap();
    let mut next = journal(202602, 20);
    next.sheet = "改名".into();
    for row in &mut next.rows {
        row.swap(9, 10)
    }
    let dual = preview(&mut c, vec![journal(202602, 20), bal(202602, 20)]);
    assert_eq!(dual.summary["direct"], true);
    assert!(dual.summary["failed"].as_i64().unwrap() > 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM stage WHERE k='B'"), 4);
    let valid = || {
        let mut valid = bal(202602, 20);
        valid.rows[1][9] = "30".into();
        valid.rows[2][10] = "30".into();
        valid
    };
    let b = preview(&mut c, vec![next, valid()]);
    assert_eq!(b.summary["direct"], true, "{}", b.summary);
    let bad = preview(&mut c, vec![journal(202602, 20), bal(202602, 21)]);
    assert_eq!(bad.summary["direct"], true);
    assert!(bad.summary["failed"].as_i64().unwrap() > 0);
    let mut unbalanced = journal(202602, 20);
    unbalanced.rows[2][5] = "0002".into();
    let d = preview(&mut c, vec![unbalanced, valid()]);
    assert_eq!(d.summary["failed"], 2, "{}", d.summary);
    let mut ambiguous = journal(202602, 20);
    ambiguous.rows[0][13] = "备选借方金额".into();
    let mut d = Batch::new(&c, vec![ambiguous]).unwrap();
    assert!(d.preview(&mut c).is_err());
    assert_eq!(query(&c, &q("序时账")).unwrap().len(), 2);
    let file = path("auditbook");
    db::pack(&c, &file).unwrap();
    drop(c);
    let mut copy = db::open(&file).unwrap();
    let (raw, mut card) = importer::raw(&copy, 1).unwrap();
    assert_eq!(raw.rows[1][13], "5");
    card.fields[9].clear();
    card.fields[13] = "借".into();
    let mut b = Batch::new(&copy, vec![raw]).unwrap();
    b.cards[0] = card;
    b.preview(&mut copy).unwrap();
    b.commit(&mut copy, "更新").unwrap();
    assert_eq!(
        scalar(&copy, "SELECT sum(dr) FROM entries WHERE k='J'"),
        100000
    );
    copy.execute("DELETE FROM templates", []).unwrap();
    assert_eq!(scalar(&copy, "SELECT count(*) FROM entries"), 4);
}
#[test]
fn 导入04及10_维度与一对多() {
    let mut c = fresh();
    let mut j = journal(202601, 100);
    j.rows[0][13] = "核算维度".into();
    j.rows[1][13] = "客户:甲方；部门:工程；项目:二期".into();
    j.rows[2][13] = "".into();
    let a=sheet("辅助明细",&format!("{J}\n甲,主,202601,2026-01-01,记,0001,001,应收账款,收款,60,,甲方,,\n甲,主,202601,2026-01-01,记,0001,001,应收账款,收款,40,,乙方,,"));
    save(&mut c, vec![j, a]);
    let t = query(
        &c,
        &Query {
            aux: "工程 二期 甲方".into(),
            ..q("序时账")
        },
    )
    .unwrap();
    assert_eq!((t.len(), t.dr), (1, 1000000));
    assert_eq!(t.read(&c, 0, 1).unwrap()[0][11], "甲方");
    let t = query(&c, &q("辅助明细")).unwrap();
    assert_eq!((t.len(), t.dr), (2, 1000000));
    assert_eq!(
        query(
            &c,
            &Query {
                aux: "乙方".into(),
                ..q("辅助明细")
            }
        )
        .unwrap()
        .dr,
        400000
    );
    assert_eq!(
        importer::parse::primary("1122", "应收账款", "部门:销售", "", 1),
        ("销售".into(), "".into())
    );
    assert_eq!(
        importer::parse::primary("1002010101", "", "部门:行政；开户行:甲行；账号:0001", "", 3).0,
        "甲行 0001"
    );
    assert_eq!(
        importer::parse::primary("2501", "", "贷款行:乙行；项目:工程", "", 2).0,
        "乙行"
    );
    assert_eq!(
        importer::parse::primary("1001", "", "", "", 0),
        Default::default()
    );
}
#[test]
fn 导入05_混合拦截及伪装格式() {
    let mut c = fresh();
    for j in [0, 1] {
        let mut s = journal(202601, 1);
        s.rows[2][j] = "其他".into();
        let mut b = Batch::new(&c, vec![s]).unwrap();
        assert!(format!("{:#}", b.preview(&mut c).unwrap_err()).contains("单体账套"));
    }
    for text in ["<table><tr><td>科目编码</td><td>期末余额</td></tr><tr><td>001</td><td>1</td></tr></table>","<Workbook><Row><Cell><Data>科目编码</Data></Cell><Cell><Data>期末余额</Data></Cell></Row><Row><Cell><Data>001</Data></Cell><Cell><Data>1</Data></Cell></Row></Workbook>","科目编码\t期末余额\n001\t1"]{let p=path("xls");fs::write(&p,text).unwrap();let mut batch=Batch::new(&c,read(&p).unwrap()).unwrap();batch.cards[0].period="202601".into();batch.preview(&mut c).unwrap();}
    let p = path("xls");
    fs::write(&p, "<html>bad</html>").unwrap();
    assert!(read(&p).err().unwrap().to_string().contains("另存"));
}
#[test]
fn 导入06_真实工作簿多级表头状态调汇() {
    let p = path("xlsx");
    let mut w = rust_xlsxwriter::Workbook::new();
    let s = w.add_worksheet();
    s.write_row(
        0,
        0,
        [
            "会计期间",
            "科目编码",
            "科目名称",
            "期初余额",
            "",
            "本期发生额",
            "",
            "期末余额",
            "",
        ],
    )
    .unwrap();
    s.write_row(
        1,
        0,
        ["", "", "", "借方", "贷方", "借方", "贷方", "借方", "贷方"],
    )
    .unwrap();
    for (i, row) in [
        ["202601", "00", "上级", "0", "0", "10", "10", "0", "0"],
        ["202601", "001", "应收", "0", "0", "10", "0", "10", "0"],
        ["202601", "002", "收入", "0", "0", "0", "10", "0", "10"],
    ]
    .into_iter()
    .enumerate()
    {
        s.write_row(2 + i as u32, 0, row).unwrap();
    }
    w.save(&p).unwrap();
    let mut j = journal(202601, 10);
    j.rows[0][13] = "原币借方".into();
    j.rows[1][13] = "0".into();
    for status in ["作废", "暂存", "未过账"] {
        let mut x = j.rows[1].clone();
        x[5] = status.into();
        x[12] = status.into();
        j.rows.push(x);
        let mut y = j.rows[2].clone();
        y[5] = status.into();
        j.rows.push(y);
    }
    let mut s = read(&p).unwrap();
    s.push(j);
    let mut c = fresh();
    let v = save(&mut c, s);
    assert_eq!(v["excluded"].as_array().unwrap().len(), 3);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='凭证借贷' AND status='有差异'"
        ),
        3
    );
    let (raw, card) = importer::raw(&c, 2).unwrap();
    assert_eq!(card.status_conflicts, vec![4, 5, 6, 7, 8, 9]);
    assert_eq!(raw.rows.len(), 9);
    let t = query(&c, &q("序时账")).unwrap();
    assert_eq!((t.len(), t.dr, t.cr), (5, 100000, 400000));
    assert!(t.read(&c, 0, 1).unwrap()[0][16].contains("原币借:0"));
    assert_eq!(query(&c, &q("余额")).unwrap().len(), 1);
}
#[test]
fn 导入07及08_调整期与事务回滚() {
    let mut c = fresh();
    save(&mut c, vec![journal(202613, 100000)]);
    let balance = |c: &Connection| query(c, &q("余额")).unwrap().rows[0][9].clone();
    assert_eq!(balance(&c), "");
    let mut b = preview(&mut c, vec![bal(202612, 1000000)]);
    b.cards[0].cover = "12".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(balance(&c), "1100000.00");
    let b = preview(&mut c, vec![journal(202613, 80000)]);
    assert!(!b.summary["overlap"].as_array().unwrap().is_empty());
    assert!(b.commit(&mut c, "补新").is_err());
    c.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON entries BEGIN SELECT raise(ABORT,'中断');END;",
    )
    .unwrap();
    assert!(b.commit(&mut c, "更新").is_err());
    assert_eq!(balance(&c), "1100000.00");
    c.execute_batch("DROP TRIGGER fail;").unwrap();
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(balance(&c), "1080000.00");
    let mut b = preview(&mut c, vec![bal(202612, 1080000)]);
    b.cards[0].cover = "13".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(balance(&c), "1080000.00");
    save(&mut c, vec![journal(202613, 90000)]);
    assert_eq!(balance(&c), "1080000.00");
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='B' AND included='[\"202613\"]'"
        ),
        4
    );
}
#[test]
fn 导入09_同口径辅助余额() {
    let mut c = fresh();
    let b = sheet(
        "余额",
        "期间,科目编码,期末余额,启用辅助\n202601,11,100,\n202601,1101,98,是\n202601,1102,2,否",
    );
    save(&mut c, vec![b]);
    for (n, result) in [(98, "相符，仅核对期末"), (97, "差额 1.0000，仅核对期末")] {
        save(
            &mut c,
            vec![sheet(
                "辅助余额",
                &format!("期间,科目编码,期末余额,客户\n202601,1101,{n},甲"),
            )],
        );
        assert_eq!(
            sets(&c, "SELECT result FROM issues WHERE item='辅助余额核对'").unwrap(),
            vec![vec![result.to_string()]]
        );
    }
}
#[test]
fn 查账01至03_原始期间与重复行() {
    let mut c = fresh();
    let mut v = vec![];
    for p in [202512, 202612, 202613, 202614] {
        let mut j = journal(p, 10);
        j.rows.push(j.rows[1].clone());
        v.push(j)
    }
    save(&mut c, v);
    let candidates = db::query::candidates(&c, "0001", "", 0).unwrap();
    assert_eq!(candidates.len(), 4);
    for r in candidates {
        let t = query(
            &c,
            &Query {
                voucher: r[0].clone(),
                ..q("凭证")
            },
        )
        .unwrap();
        assert_eq!(t.len(), 3);
        assert!(t.read(&c, 0, 3).unwrap().iter().all(|x| x[10] == r[1]))
    }
    assert_eq!(
        query(
            &c,
            &Query {
                code: "0019".into(),
                ..q("明细")
            }
        )
        .unwrap()
        .len(),
        0
    );
    assert_eq!(
        query(
            &c,
            &Query {
                from: 202612,
                to: 202612,
                aux: "甲方".into(),
                ..q("序时账")
            }
        )
        .unwrap()
        .len(),
        6
    );
}
#[test]
fn 查账04_余额固定() {
    let mut c = fresh();
    let b = sheet(
        "余额",
        "期间,科目编码,期初余额,借方,贷方,期末余额\n202601,001,100,40,10,130",
    );
    let j=sheet("序时账","日期,凭证号,科目编码,摘要,方向,金额\n2026-01-01,1,001,新增,借,40\n2026-01-02,2,001,冲回,贷,10\n2026-02-01,3,001,结清,贷,150");
    save(&mut c, vec![b, j]);
    let mut opt = Query {
        code: "001".into(),
        sort: vec![(7, true)],
        ..q("明细")
    };
    let rows = query(&c, &opt).unwrap().read(&c, 0, 3).unwrap();
    assert_eq!(
        (&rows[0][8], &rows[0][9]),
        (&"贷".to_string(), &"20.00".to_string())
    );
    opt.include = "冲回".into();
    let t = query(&c, &opt).unwrap();
    assert_eq!(t.cr, 100000);
    assert_eq!(t.read(&c, 0, 1).unwrap()[0][9], "130.00");
    let t = query(
        &c,
        &Query {
            from: 202602,
            to: 202602,
            ..q("余额")
        },
    )
    .unwrap();
    assert_eq!(t.rows[0][5], "130.00");
    assert_eq!(t.rows[0][9], "20.00");
}
#[test]
fn 查账05_选区与正式导出() {
    let mut c = fresh();
    let mut s = journal(202601, 100);
    s.rows.truncate(2);
    for i in 2..=10 {
        let mut r = s.rows[1].clone();
        r[9] = (i * 100).to_string();
        s.rows.push(r)
    }
    save(&mut c, vec![s]);
    let t = Arc::new(query(&c, &q("序时账")).unwrap());
    let r = [[0, 6, 2, 6], [1, 6, 2, 6]];
    let area = exporter::Selection::new(&c, t.clone(), &r, "选区").unwrap();
    assert_eq!(area.stats(&c).unwrap()["sum"], 600.);
    assert_eq!(area.copy(&c, 0).unwrap().lines().count(), 3);
    for (mode, n) in [("所选分录", 3), ("完整凭证", 10)] {
        let sel = exporter::Selection::new(&c, t.clone(), &r, mode).unwrap();
        assert_eq!(sel.count, n);
        assert!(sel.render(&c, false, |_| anyhow::bail!("取消")).is_err());
        let data = sel.render(&c, false, |_| Ok(())).unwrap();
        let p = path("xlsx");
        fs::write(&p, data).unwrap();
        let out = read(&p).unwrap();
        let rows = &out[0].rows;
        assert_eq!(rows.len(), n + 2);
        assert_eq!(rows[2][2], "001");
        assert_eq!(rows[2][0], "2026-01-01");
        assert_eq!(rows[1][6], if n == 3 { "600" } else { "5500" });
        use calamine::Reader;
        let mut wb = calamine::open_workbook_auto(&p).unwrap();
        let formulas = wb.worksheet_formula("查账1").unwrap();
        assert_eq!(formulas.used_cells().count(), 2);
    }
    assert!(!exporter::offer_csv(500000) && exporter::offer_csv(500001));
    assert_eq!(2500000 % exporter::CAP, 402852);
}
#[test]
fn 查账06至08_勾选持久及更新挂起() {
    let mut c = fresh();
    save(&mut c, vec![journal(202612, 10), journal(202613, 10)]);
    let rows = query(&c, &q("序时账")).unwrap().read(&c, 0, 4).unwrap();
    for i in [0, 1] {
        mark(&mut c, "分录", &rows[i][23]).unwrap()
    }
    for i in [0, 2] {
        mark(&mut c, "凭证", &rows[i][24]).unwrap()
    }
    let p = path("auditbook");
    db::pack(&c, &p).unwrap();
    drop(c);
    let mut c = db::open(&p).unwrap();
    assert_eq!(query(&c, &q("分录清单")).unwrap().len(), 2);
    assert_eq!(query(&c, &q("凭证清单")).unwrap().len(), 2);
    mark(&mut c, "凭证", &rows[0][24]).unwrap();
    assert_eq!(
        query(
            &c,
            &Query {
                direct: true,
                ..q("凭证清单")
            }
        )
        .unwrap()
        .len(),
        1
    );
    assert_eq!(query(&c, &q("凭证清单")).unwrap().len(), 2);
    save(&mut c, vec![journal(202612, 10)]);
    assert_eq!(query(&c, &q("分录清单")).unwrap().len(), 2);
    save(&mut c, vec![journal(202612, 11)]);
    assert_eq!(query(&c, &q("分录清单")).unwrap().len(), 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM pending"), 2);
    assert_eq!(query(&c, &q("凭证清单")).unwrap().len(), 1);
}
fn memory() -> (usize, usize) {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(h: isize, p: *mut u8, n: u32) -> i32;
    }
    let mut info = [0usize; 10];
    unsafe {
        assert_ne!(
            K32GetProcessMemoryInfo(GetCurrentProcess(), info.as_mut_ptr().cast(), 80),
            0
        )
    }
    (info[2] / 1048576, info[1] / 1048576)
}
#[test]
#[ignore = "真实大账套单独运行"]
fn 性能02至04及06_真实入库() {
    let n = std::env::var("LEDGER_ROWS")
        .unwrap_or("50000".into())
        .parse::<usize>()
        .unwrap();
    let p = path("auditbook");
    println!("文件 {} 初始工作集及峰值 MiB {:?}", p.display(), memory());
    let mut c = db::open(&p).unwrap();
    for year in 2022..2022 + n.div_ceil(500000) {
        let size = n.min(500000);
        let src = path("csv");
        let mut w = std::io::BufWriter::new(fs::File::create_new(&src).unwrap());
        writeln!(w, "{J}").unwrap();
        for i in 0..size / 2 {
            let m = 1 + i * 12 / (size / 2);
            let amount = i % 10000 + 1;
            writeln!(
                w,
                "甲,主,{year}{m:02},{year}-{m:02}-01,记,{i:07},001,应收账款,销售,{amount},,甲方,,"
            )
            .unwrap();
            writeln!(
                w,
                "甲,主,{year}{m:02},{year}-{m:02}-01,记,{i:07},6001,主营业务收入,销售,,{amount},,,"
            )
            .unwrap();
        }
        drop(w);
        let t = Instant::now();
        let mut b = Batch::new(&c, read(&src).unwrap()).unwrap();
        b.preview(&mut c).unwrap();
        let trial = t.elapsed();
        let start = Instant::now();
        b.commit(&mut c, "补新").unwrap();
        drop(b);
        println!(
            "{year} 行数 {size} CSV {} 字节 读取试算 {trial:?} 提交 {:?} 合计 {:?} 内存 {:?}",
            fs::metadata(&src).unwrap().len(),
            start.elapsed(),
            t.elapsed(),
            memory()
        );
    }
    drop(c);
    println!(
        "导入关闭 {:?} 文件 {} 字节",
        memory(),
        fs::metadata(&p).unwrap().len()
    );
    for round in 0..6 {
        let now = Instant::now();
        let c = db::open(&p).unwrap();
        let t = query(&c, &q("序时账")).unwrap();
        let page = t.read(&c, 0, 512).unwrap();
        assert_eq!(t.len(), n);
        assert_eq!(t.dr, t.cr);
        let opened = now.elapsed();
        drop(t);
        if round == 0 {
            crate::界面契约测试::核对四种凭证范围(db::open(&p).unwrap());
        }
        let now = Instant::now();
        let v = query(
            &c,
            &Query {
                voucher: page[0][24].clone(),
                ..q("凭证")
            },
        )
        .unwrap();
        assert_eq!(v.read(&c, 0, 512).unwrap().len(), 2);
        let voucher = now.elapsed();
        let now = Instant::now();
        let detail = query(
            &c,
            &Query {
                code: "001".into(),
                ..q("明细")
            },
        )
        .unwrap();
        assert_eq!(detail.len(), n / 2);
        detail.read(&c, 0, 512).unwrap();
        let link = now.elapsed();
        drop(detail);
        let now = Instant::now();
        let hit = query(
            &c,
            &Query {
                include: "销售".into(),
                side: "借".into(),
                sort: vec![(6, true), (0, false)],
                ..q("序时账")
            },
        )
        .unwrap();
        assert_eq!(hit.len(), n / 2);
        hit.read(&c, 0, 512).unwrap();
        let filter = now.elapsed();
        let view = exporter::Selection::new(&c, Arc::new(hit), &[[0, 0, 99, 7]], "选区").unwrap();
        assert_eq!(view.copy(&c, 0).unwrap().lines().count(), 100);
        assert!(view
            .render(&c, false, |i| {
                anyhow::ensure!(i < 50, "取消");
                Ok(())
            })
            .is_err());
        drop(view);
        if n > 500000 && round == 0 {
            let mut dr = 0;
            for year in 2022..2027 {
                let a = query(
                    &c,
                    &Query {
                        from: year * 100 + 1,
                        to: year * 100 + 12,
                        ..q("序时账")
                    },
                )
                .unwrap();
                assert_eq!(a.len(), 500000);
                dr += a.dr
            }
            assert_eq!(query(&c, &q("序时账")).unwrap().dr, dr);
        }
        let mem = memory();
        drop(c);
        use std::os::windows::fs::OpenOptionsExt;
        assert!(fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&p)
            .is_ok());
        println!("轮 {round} 重开 {opened:?} 整凭证 {voucher:?} 明细 {link:?} 筛排 {filter:?} 关闭前 {mem:?} 关闭后 {:?}",memory());
    }
}

#[test]
fn 导入07_重复分录减少不转移勾选() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    j.rows.push(j.rows[1].clone());
    save(&mut c, vec![j]);
    mark(&mut c, "分录", "1").unwrap();
    save(&mut c, vec![journal(202601, 10)]);
    assert_eq!(scalar(&c, "SELECT count(*) FROM marks"), 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM pending"), 1);
}

#[path = "导入配期测试.rs"]
mod matching;
#[path = "验收复核.rs"]
mod review;
#[path = "阶段三测试.rs"]
mod stage3;
#[path = "阶段四测试.rs"]
mod stage4;

#[test]
fn 七版_辅助专栏编码名称逐对保留() {
    for (code, name, conflict) in [
        ("007", "研发甲", false),
        ("07", "研发甲", true),
        ("007", "乙", true),
        ("009", "同名", true),
    ] {
        let mut c = fresh();
        let a=sheet("序时账",&format!("日期,凭证号,科目编码,科目名称,借方,贷方,辅助核算编码,辅助核算名称,项目编号·编码,项目编号·名称,研发项目名称·编码,研发项目名称·名称,客户编码,客户名称,部门编码,部门名称\n20260101,1,1122,应收账款,1,0,{code},{name},006,开发,007,研发甲,009,同名,009,同名"));
        save(&mut c, vec![a]);
        let r = &sets(&c, "SELECT dims,party FROM entries").unwrap()[0];
        for k in [
            "项目编号:006 开发",
            "研发项目名称:007 研发甲",
            "客户:009 同名",
            "部门:009 同名",
        ] {
            assert!(r[0].contains(k), "{r:?}")
        }
        assert_eq!(r[0].contains("未拆分"), conflict);
        assert_eq!(r[1], "009 同名");
        assert_eq!(
            scalar(
                &c,
                "SELECT count(*) FROM issues WHERE item='辅助待核' AND status='待核实'"
            ),
            i64::from(conflict)
        );
    }
}

#[test]
fn 首批_次月补转可核实且不得复用已结清月份的证据() {
    let mut c = fresh();
    let mut s = String::from(
        "日期,凭证号,科目编码,科目名称,借方,贷方
20260101,1,6001,营业收入,0,100
20260101,1,6602,管理费用,30,0
20260101,1,1002,银行存款,70,0
20260201,1,6001,营业收入,100,0
20260201,1,6602,管理费用,0,30
20260201,1,4103,本年利润,0,70
20260301,1,6001,营业收入,0,70
20260301,1,1002,银行存款,70,0",
    );
    for (code, name, d, t) in [
        ("6602", "管理费用", 30, 0),
        ("6001", "营业收入", 100, 0),
        ("6602", "管理费用", 45, 0),
        ("6602", "管理费用", 0, 75),
        ("6001", "营业收入", 0, 30),
        ("4103", "本年利润", 0, 70),
    ] {
        s.push_str(&format!("\n20260302,2,{code},{name},{d},{t}"));
    }
    save(&mut c, vec![sheet("序时账", &s)]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM closing JOIN entries USING(id) WHERE p=202602 AND amt<>0"
        ),
        3
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM closing JOIN entries USING(id) WHERE p=202603 AND amt<>0"
        ),
        0
    );
}

#[test]
fn 首批_期间综合结转与拆分共用核实结果() {
    for count in [10, 100, 500, 1000] {
        let mut c = fresh();
        let mut j = String::from("日期,凭证号,科目编码,科目名称,借方,贷方,摘要,客户");
        for i in 0..count {
            let memo = if i % 2 == 0 { "" } else { "结转" };
            j.push_str(&format!(
                "\n20260331,714,6001,营业收入,4716.98,0,{memo},001 新名"
            ));
        }
        let sum = count * 471698i64;
        if count == 500 {
            j.push_str(
                "
20260331,713,6001,营业收入,0,123,未结转,002 乙
20260331,713,1002,银行存款,123,0,收款,",
            );
        }
        j.push_str(&format!(
            "
20260331,714,6602,管理费用,0,4716.98,费用,
20260331,714,4103,本年利润,0,{}.{:02},,
20260331,715,6001,营业收入,0,{}.{:02},销售,001 旧名
20260331,715,1002,银行存款,{}.{:02},0,收款,
20260331,716,6602,管理费用,4716.98,0,支出,
20260331,716,1002,银行存款,0,4716.98,付款,
20260331,717,6601,销售费用,4,0,补充,
20260331,717,1002,银行存款,0,4,付款,
20260331,718,6601,销售费用,0,4,,
20260331,718,4103,本年利润,4,0,,
20260401,1,6001,营业收入,0,10,销售,
20260401,1,1002,银行存款,10,0,收款,",
            (sum - 471698) / 100,
            (sum - 471698) % 100,
            sum / 100,
            sum % 100,
            sum / 100,
            sum % 100
        ));
        save(&mut c, vec![sheet("序时账", &j)]);
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM closing WHERE amt<>0"),
            count + 4
        );
        let v = &sets(&c, "SELECT v FROM entries WHERE no='714'").unwrap()[0][0];
        let rows = closing::voucher(&c, v).unwrap();
        let pairs = counterpart::jobs::reverse(&c, &rows, 200).unwrap();
        assert_eq!(pairs.len(), count as usize + 1);
        assert!(counterpart::split(&rows, 0)
            .iter()
            .all(|e| e.why.contains("结转")));
        assert!(pairs.iter().all(|e| e.why.contains("结转")));
        counterpart::jobs::store(&c, v, &rows, &pairs, false).unwrap();
    }
}

#[test]
fn 首批_多个未列往来末级推零不作为分户重分类依据() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方
20260101,1,112201,应收账款-甲,8,0
20260101,1,112202,应收账款-乙,0,8
20260102,2,112201,应收账款-甲,-8,0
20260102,2,112202,应收账款-乙,0,-8",
            ),
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
202601,1122,应收账款,0,0,0,0
202601,112203,应收账款-丙,0,0,0,0",
            ),
        ],
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='红冲归零'"),
        2
    );
    let r = reports::run(
        &mut c,
        &serde_json::json!({"from":202601,"to":202601,"reclass":true}),
    )
    .unwrap();
    assert_eq!(r["reliability"]["112201"]["reclass"], "缺依据");
}

#[test]
fn 首批_同级多科真实红冲保留疑似重复与跨月余额() {
    let mut c = fresh();
    let j = sheet(
        "序时账",
        "日期,凭证号,科目编码,科目名称,借方,贷方
20260101,1,22212703,税费甲,5,0
20260101,1,22212703,税费甲,5,0
20260101,1,22212706,税费乙,0,10
20260201,2,22212703,税费甲,-10,0
20260201,2,22212706,税费乙,0,-10",
    );
    let b = sheet(
        "余额",
        "期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额
202602,2221,应交税费,0,0,0,0
202602,22212701,税费丙,0,0,0,0
202602,1801,长期待摊费用,0,0,0,0",
    );
    save(&mut c, vec![j, b]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='疑似重复'"),
        1
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='红冲归零'"),
        2
    );
    let t = query(
        &c,
        &Query {
            from: 202601,
            to: 202601,
            code: "22212706".into(),
            ..q("明细")
        },
    )
    .unwrap();
    assert_eq!(t.ids.last().unwrap().1, Some(-100000));
}

#[test]
fn 首批_占位辅助精确联查及普通分户四项比对() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            sheet(
                "序时账",
                "日期,凭证号,科目编码,科目名称,借方,贷方,客户
20260101,1,1122,应收账款,3,0,
20260101,1,1122,应收账款,2,0,无
20260101,1,6001,收入,0,5,",
            ),
            sheet(
                "余额",
                "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,客户
202601,1122,应收账款,0,5,0,5,
202601,1122,应收账款,0,3,0,3,未指定
202601,1122,应收账款,0,2,0,2,无
202601,6001,收入,0,0,5,-5,",
            ),
        ],
    );
    let linked = || {
        query(
            &c,
            &Query {
                from: 202601,
                to: 202601,
                code: "1122".into(),
                exact_aux: true,
                aux: "客户:未指定".into(),
                ..q("辅助明细")
            },
        )
        .unwrap()
    };
    assert_eq!(linked().ids.len(), 1);
    c.execute_batch("UPDATE entries SET dims='客户:空' WHERE k='J' AND dims='客户:无'")
        .unwrap();
    assert!(linked().ids.is_empty());
    c.execute_batch("UPDATE entries SET dims='客户:无' WHERE k='J' AND dims='客户:空'")
        .unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='J' AND code='1122' AND dims=''"
        ),
        1
    );
    c.execute_batch("UPDATE entries SET dr=40000,cr=10000 WHERE k='H' AND dims='客户:未指定'")
        .unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert!(linked().ids.is_empty());
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='辅助余额核对' AND result LIKE '%借方%贷方%不一致%'"),1);
}

#[test]
fn 首批_单栏贷方已有负号与档案别名() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,方向,期初余额,借方发生额,贷方发生额,期末余额
202601,2202,应付账款,贷,-79592.65,10,0,-79582.65
202601,1002,银行存款,借,79592.65,0,10,79582.65",
        )],
    );
    assert_eq!(
        scalar(&c, "SELECT opening FROM entries WHERE code='2202'"),
        -795926500
    );
    assert_eq!(
        scalar(&c, "SELECT closing FROM entries WHERE code='2202'"),
        -795826500
    );
    for k in ["人员档案", "职工档案", "供应商档案"] {
        assert_eq!(
            importer::parse::primary("1122", "应收账款", &format!("{k}:甲；项目:乙"), "", 2).1,
            "甲"
        );
    }
}

#[test]
fn 首批_旧账规则升级失败回滚再打开幂等() {
    let mut c = fresh();
    let file = PathBuf::from(c.path().unwrap());
    save(
        &mut c,
        vec![sheet(
            "序时账",
            "日期,凭证号,科目编码,科目名称,借方,贷方
20260101,1,6001,营业收入,5,0
20260101,1,4103,本年利润,0,5",
        )],
    );
    c.execute_batch("DELETE FROM config WHERE key='期间结转及红冲主辅四项复核';
        UPDATE closing SET amt=0,why='旧结果';
        INSERT INTO allocation SELECT v,id,id,dr-cr,0,'旧拆分',0 FROM entries;
        CREATE TRIGGER fail_refresh BEFORE INSERT ON issues BEGIN SELECT RAISE(ABORT,'体检失败'); END;").unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM closing WHERE amt<>0"), 2);
    assert!(!db::setting(&c, "体检待刷新").unwrap().is_empty());
    assert!(db::audit::retry(&c).is_err());
    c.execute_batch("DROP TRIGGER fail_refresh").unwrap();
    db::audit::retry(&c).unwrap();
    assert!(db::setting(&c, "体检待刷新").unwrap().is_empty());
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM closing WHERE amt<>0"), 2);
    assert_eq!(scalar(&c, "SELECT count(*) FROM allocation WHERE i<>j"), 1);
    c.execute_batch(
        "DELETE FROM config WHERE key='期间结转及红冲主辅四项复核';
        UPDATE allocation SET why='旧拆分',j=i",
    )
    .unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM allocation WHERE i<>j"), 1);
    c.execute_batch("CREATE TRIGGER once_only BEFORE INSERT ON closing BEGIN SELECT RAISE(ABORT,'重复算'); END;").unwrap();
    drop(c);
    db::open(&file).unwrap();
}

#[test]
fn 七版_静止及红冲六项证据与反例() {
    for case in [
        "正常",
        "同额借贷",
        "缺月",
        "漏行",
        "缺上级",
        "上级不平",
        "结转不明",
        "非零期初",
        "尾差",
        "多末级",
        "无原表",
        "金额缺失",
    ] {
        let mut c = fresh();
        let mut j=String::from("日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,660201,管理费用,1,0\n20260101,1,1001,现金,0,1\n20260102,2,660201,管理费用,-1,0\n20260102,2,1001,现金,0,-1");
        if case == "同额借贷" {
            j = j
                .replace(",1,0", ",1000000,0")
                .replace(",-1,0", ",0,1000000")
        }
        if case == "尾差" {
            j = j.replace("管理费用,1,0", "管理费用,1.00001,0");
        }
        if case == "漏行" {
            j = j.replace("管理费用,-1,0", "管理费用,-0.5,0");
        }
        if case == "多末级" {
            j.push_str("\n20260103,3,660203,管理费用,0,0");
        }
        let mut b=String::from("期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202601,6602,管理费用,0,0,0,0\n202601,660202,管理费用,0,0,0,0\n202601,1001,现金,0,0,0,0");
        if case == "缺上级" {
            b = b.replace("202601,6602,管理费用,0,0,0,0\n", "");
        }
        if case == "上级不平" {
            b = b.replace("6602,管理费用,0,0,0,0", "6602,管理费用,0,2,2,0");
        }
        if case == "非零期初" {
            b = b.replace("6602,管理费用,0,0,0,0", "6602,管理费用,7,0,0,7");
        }
        if case == "缺月" {
            b = b.replace("202601", "202602");
        }
        let batch = preview(&mut c, vec![sheet("序时账", &j), sheet("余额", &b)]);
        if case == "正常" {
            assert_eq!(batch.summary["failed"], 0);
        }
        batch.commit(&mut c, "更新").unwrap();
        match case {
            "结转不明"=>c.execute_batch("INSERT INTO closing SELECT id,0,'损益待核',0 FROM entries WHERE code='660201'").unwrap(),
            "无原表"=>c.execute_batch("UPDATE sources SET raw=NULL WHERE id IN(SELECT src FROM entries WHERE code='6602')").unwrap(),
            "金额缺失"=>c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE code='660201'").unwrap(),
            _=>{}
        }
        db::audit::refresh_where(&c, "1").unwrap();
        let ok=scalar(&c,"SELECT count(*) FROM issues WHERE item='红冲归零' AND code='660201' AND json_extract(evidence,'$.balanceZero')=1");
        assert_eq!(
            ok,
            i64::from(matches!(case, "正常" | "缺上级" | "缺月" | "结转不明")),
            "{case}"
        );
        if ok == 0 {
            assert!(scalar(&c,"SELECT count(*) FROM issues WHERE item='账表发生核对' AND code='660201' AND status='待核实'")>0,"{case}");
        }
    }
}
#[test]
fn 七版_纯序时账不判相符() {
    let mut c = fresh();
    save(&mut c, vec![journal(202601, 8)]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='账表发生核对' AND status='未执行'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='账表发生核对' AND status='已相符'"
        ),
        0
    );
    assert_eq!(db::audit::overview(&c).unwrap()["pending"], 0);
}
#[test]
fn 七版_月表累计表共存顺序无关() {
    for reverse in [false, true] {
        let mut c = fresh();
        let m = || {
            sheet("月表","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202612,1001,库存现金,90,10,0,100")
        };
        let y = || {
            sheet("年表","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202612,1001,库存现金,20,83,0,103")
        };
        for monthly in [reverse, !reverse] {
            let mut b = Batch::new(&c, vec![if monthly { m() } else { y() }]).unwrap();
            b.cards[0].cover = if monthly { "12" } else { "13" }.into();
            b.preview(&mut c).unwrap();
            b.commit(&mut c, "更新").unwrap();
        }
        save(
            &mut c,
            vec![sheet(
                "序时账",
                "期间,日期,凭证号,科目编码,科目名称,借方,贷方\n202613,20261231,1,1001,库存现金,3,0",
            )],
        );
        let row = |c: &Connection, from| {
            query(
                c,
                &Query {
                    from,
                    to: 202612,
                    ..q("余额")
                },
            )
            .unwrap()
            .rows
            .remove(0)
        };
        assert_eq!(
            &row(&c, 202612)[5..10],
            ["90.00", "13.00", "0.00", "借", "103.00"]
        );
        assert_eq!(
            &row(&c, 202601)[5..10],
            ["20.00", "83.00", "0.00", "借", "103.00"]
        );
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM issues WHERE item='期末冲突'"),
            0
        );
        c.execute_batch("UPDATE entries SET closing=1040000 WHERE k='B' AND firstp<p")
            .unwrap();
        db::audit::refresh_where(&c, "1").unwrap();
        assert_eq!(row(&c, 202601)[9], "");
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM issues WHERE item='期末冲突'"),
            1
        );
    }
}
#[test]
fn 七版_部分调整不猜测() {
    let mut c = fresh();
    let input = |n| {
        vec![sheet("2026年余额",&format!("科目编码,科目名称,累计借方,累计贷方\n001,应收账款,33,0\n002,收入,0,33")),journal(202601,10),journal(202612,20),journal(202613,3),sheet("序时账",&format!("{J}\n甲,主,2026-AA,2026-12-31,记,1,001,应收账款,调整,{n},,,,\n甲,主,2026-AA,2026-12-31,记,1,002,收入,调整,,{n},,,"))]
    };
    for n in [6, 3] {
        let b = preview(&mut c, input(n));
        assert!(b.cards[0].cover.is_empty());
        assert_eq!(b.cards[0].period, "2026");
        assert_eq!(
            scalar(
                &c,
                "SELECT count(*) FROM stage WHERE k='B' AND cover=0 AND included='[]'"
            ),
            2
        );
    }
}

fn legacy_six() -> PathBuf {
    let file = path("auditbook");
    let mut c = db::open(&file).unwrap();
    let h = "日期,凭证号,科目编码,科目名称,借方,贷方,客户编码,客户名称,辅助核算编码,辅助核算名称";
    save(&mut c,vec![
        sheet("序时账",&format!("{h}\n20260101,1,1122,应收账款,8,0,01,甲,01,甲\n20260101,1,6001,主营业务收入,0,8,,,,")),
        sheet("辅助明细",&format!("{h}\n20260101,1,1122,应收账款,8,0,01,甲,01,甲")),
        sheet("辅助余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额,客户编码,客户名称,辅助核算编码,辅助核算名称\n202601,1122,应收账款,0,8,0,8,01,甲,01,甲")]);
    c.execute_batch("UPDATE entries SET dims='客户:01 甲；未拆分:01；原文未拆分:甲' WHERE code='1122';
        INSERT INTO closing SELECT id,0,'人工确认',1 FROM entries WHERE k='J' AND code='6001';
        INSERT INTO allocation SELECT v,min(id),max(id),80000,-80000,'人工拆分',1 FROM entries WHERE k='J';
        INSERT INTO adjustments VALUES(2026,'一般企业·新准则',202601,'1122','01 甲','{}');
        INSERT INTO pending(kind,summary,original_key,reason,note) VALUES('凭证','旧签名','旧键','原原因','旧备注');
        INSERT INTO config VALUES('rule:1122','客户');").unwrap();
    db::put(&c,"财务分析",&serde_json::json!({"aliases":[{"year":2026,"type":"客户","code":"01","name":"甲","id":"U","label":"合并对象"}]}).to_string()).unwrap();
    let r = &sets(&c, "SELECT id,v FROM entries WHERE k='J' AND code='1122'").unwrap()[0];
    for (kind, key) in [("分录", &r[0]), ("凭证", &r[1])] {
        db::audit::mark_details(&mut c, kind, key, Some("标记"), Some("复核")).unwrap();
    }
    c.execute_batch("ALTER TABLE issues DROP COLUMN status; ALTER TABLE issues DROP COLUMN group_key;
        ALTER TABLE issues DROP COLUMN row_count; ALTER TABLE issues DROP COLUMN raw_period;
        ALTER TABLE issues DROP COLUMN dr_delta; ALTER TABLE issues DROP COLUMN cr_delta; UPDATE schema_version SET version=6;").unwrap();
    file
}
#[test]
fn 七版_备份只读迁移人工成果及重复打开() {
    let file = legacy_six();
    let backups = || {
        std::fs::read_dir(std::env::temp_dir().join("超级小账套升级备份"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(file.file_stem().unwrap().to_str().unwrap())
            })
            .collect::<Vec<_>>()
    };
    let read_only = |p: &std::path::Path| {
        Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
    };
    assert_eq!(
        scalar(&read_only(&file), "SELECT version FROM schema_version"),
        6
    );
    assert!(backups().is_empty());
    let c = db::open(&file).unwrap();
    assert_eq!(backups().len(), 1);
    let before = read_only(&backups()[0]);
    assert_eq!(scalar(&before, "SELECT version FROM schema_version"), 6);
    assert_eq!(sets(&before, "PRAGMA quick_check").unwrap()[0][0], "ok");
    for sql in ["SELECT id,k,p,rawp,firstp,cover,included,code,dr,cr,opening,closing,src,line FROM entries ORDER BY id","SELECT kind,key,tag,note FROM marks","SELECT * FROM closing WHERE manual=1","SELECT * FROM allocation","SELECT * FROM pending","SELECT * FROM adjustments","SELECT * FROM config ORDER BY key"]{
        assert_eq!(sets(&before,sql).unwrap(),sets(&c,sql).unwrap(),"{sql}");
    }
    for row in sets(&c, "SELECT kind,key,summary FROM marks").unwrap() {
        assert_eq!(
            db::audit::signature(&c, &row[0], &row[1]).unwrap().unwrap(),
            row[2]
        );
        assert!(!row[2].contains("未拆分"));
    }
    assert_eq!(scalar(&c,"SELECT count(*) FROM entries a JOIN entries j ON j.id=a.link WHERE a.k='A' AND j.extra=a.dims AND a.dims='客户:01 甲'"),1);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='升级核验'"),
        0
    );
    c.execute("UPDATE issues SET result='未重复刷新'", [])
        .unwrap();
    drop(c);
    let again = db::open(&file).unwrap();
    assert_eq!(
        scalar(
            &again,
            "SELECT count(*) FROM issues WHERE result!='未重复刷新'"
        ),
        0
    );
    assert_eq!(backups().len(), 1);
}
#[test]
fn 七版_损坏与碰撞保留原值并停止错误规则() {
    for sql in [
        "UPDATE sources SET raw=NULL",
        "UPDATE sources SET card='损坏'",
        "UPDATE sources SET raw=x'00'",
    ] {
        let file = legacy_six();
        let c = Connection::open(&file).unwrap();
        c.execute_batch(sql).unwrap();
        let fields = "SELECT id,dims,link,extra,main,party FROM entries ORDER BY id";
        let old = sets(&c, fields).unwrap();
        drop(c);
        let c = db::open(&file).unwrap();
        assert_eq!(old, sets(&c, fields).unwrap());
        assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='升级核验' AND src>0 AND line>0 AND status='待核实'"),4);
    }
    let file = legacy_six();
    let c = Connection::open(&file).unwrap();
    c.execute_batch("INSERT INTO sources(id,raw,card) SELECT 100,raw,card FROM sources WHERE id=(SELECT src FROM entries WHERE k='H');
        INSERT INTO entries(k,p,firstp,cover,day,word,no,v,code,name,memo,dr,cr,opening,closing,dims,party,src,line,ref,rawp,included)
        SELECT k,p,firstp,cover,day,word,no,v,code,name,memo,dr,cr,opening,closing,'客户:01 甲；未拆分:乙',party,100,line,ref,rawp,included FROM entries WHERE k='H';
        UPDATE config SET value='旧维度' WHERE key='rule:1122';").unwrap();
    db::put(
        &c,
        "财务分析",
        &serde_json::json!({"aliases":[{"name":"不存在","id":"Z","label":"合并"}]}).to_string(),
    )
    .unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='H' AND dims LIKE '%未拆分%'"
        ),
        2
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM pending WHERE kind IN ('主辅助规则','客商合并规则')"
        ),
        2
    );
    assert_eq!(db::setting(&c, "rule:1122").unwrap(), "");
    let file = legacy_six();
    let c = Connection::open(&file).unwrap();
    c.execute_batch("UPDATE entries SET party='旧对象' WHERE k='H';INSERT INTO adjustments VALUES(2026,'一般企业·新准则',202601,'1122','旧对象','{}')").unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM pending WHERE kind='重分类'"),
        2
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM adjustments"), 0);
}
#[test]
fn 七版_业务被更改或提交前出错全部回滚() {
    for action in ["CREATE TRIGGER fail BEFORE UPDATE OF version ON schema_version BEGIN SELECT RAISE(ABORT,'模拟提交前错误'); END;",
        "CREATE TRIGGER fail AFTER UPDATE OF dims ON entries BEGIN UPDATE entries SET dr=99 WHERE id=new.id; END;"]{
        let file=legacy_six();
        let c=Connection::open(&file).unwrap();
        c.execute_batch(action).unwrap();
        let snapshot=|c:&Connection|["SELECT * FROM entries ORDER BY id","SELECT * FROM marks","SELECT * FROM pending","SELECT * FROM issues","SELECT * FROM schema_version","SELECT * FROM adjustments"].map(|sql|sets(c,sql).unwrap());
        let before=snapshot(&c);
        drop(c);
        assert!(db::open(&file).is_err());
        let c=Connection::open(&file).unwrap();
        assert_eq!(before,snapshot(&c));
        assert_eq!(scalar(&c,"SELECT count(*) FROM pragma_table_info('issues') WHERE name='status'"),0);
    }
}

#[test]
fn 七版_贷方年初与各累计表互核() {
    let mut c = fresh();
    let make = |p, n, kind: &str| {
        sheet("余额",&format!("期间,科目编码,科目名称,期初余额,{kind}借方,{kind}贷方,期末余额\n{p},2202,应付账款,{n},2,1,{}",n+1))
    };
    save(
        &mut c,
        vec![
            make(202601, -8, "发生额"),
            make(202603, -8, "本年累计"),
            make(202606, -7, "累计"),
        ],
    );
    let open = |c: &Connection| {
        query(
            c,
            &Query {
                from: 202601,
                to: 202606,
                ..q("余额")
            },
        )
        .unwrap()
        .rows[0][5]
            .clone()
    };
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='年初冲突' AND p=202606"
        ),
        1
    );
    assert_eq!(
        scalar(&c, "SELECT opening FROM entries WHERE k='B' AND p=202601"),
        -80000
    );
    assert_eq!(
        scalar(&c, "SELECT opening FROM entries WHERE k='B' AND p=202606"),
        -70000
    );
    assert_eq!(open(&c), "");
    save(&mut c, vec![make(202606, -7, "本年累计")]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='年初冲突'"),
        1
    );
    assert_eq!(open(&c), "");
}
#[test]
fn 七版_未分配的调整不能摊给客商() {
    let mut c = fresh();
    let h = |p| {
        sheet("辅助余额",&format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,客户编码,客户名称\n{p},1122,应收账款,8,0,0,8,01,甲"))
    };
    let mut b = Batch::new(
        &c,
        vec![
            h(202512),
            h(202601),
            sheet(
                "序时账",
                "期间,日期,凭证号,科目编码,科目名称,借方,贷方\n202513,20251231,1,1122,应收账款,1,0",
            ),
        ],
    )
    .unwrap();
    b.cards[0].cover = "12".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='辅助跨年衔接' AND status='待核实' AND json_extract(evidence,'$.delta') IS NULL"),1);
}
#[test]
fn 七版_缺数合计保留且独立核算() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1001,库存现金,8,0,0,8\n202601,2202,应付账款,-8,0,0,")]);
    let r = reports::run(&mut c, &serde_json::json!({"from":202601,"to":202601})).unwrap();
    let value = |key: &str| {
        r["balance"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[0] == key)
            .unwrap()
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone()
    };
    assert_eq!(value("资产合计"), "8.00");
    assert_eq!(r["reliability"]["2202"]["opening"], "有效数值");
    assert_eq!(r["reliability"]["2202"]["closing"], "缺依据");
    for k in ["应付账款", "流动负债合计", "负债合计", "平衡差额"] {
        assert_eq!(value(k), "", "{k}");
    }
    let s = analysis::Suite::build(
        &mut c,
        &serde_json::json!({"from":202601,"to":202601,"kind":4}),
    )
    .unwrap();
    assert!(s
        .graph
        .0
        .iter()
        .any(|n| n.name == "资产负债率" && n.value.is_none()));
}

#[test]
fn 七版_结构隐藏无业务但保留真实零() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1001,库存现金,0,0,0,0\n202601,1601,固定资产,0,0,0,0"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,1001,库存现金,2,0\n20260101,1,1001,库存现金,-2,0")]);
    for show in [false, true] {
        let s = analysis::Suite::build(
            &mut c,
            &serde_json::json!({"from":202601,"to":202601,"kind":0,"showInactive":show}),
        )
        .unwrap()
        .data();
        let names = s["names"].as_array().unwrap();
        let pos = |k: &str| names.iter().position(|x| x == k);
        assert_eq!(s["rows"][pos("货币资金").unwrap()][0][5], "有效数值");
        assert_eq!(pos("固定资产").is_some(), show);
        if show {
            assert_eq!(s["rows"][pos("固定资产").unwrap()][0][5], "无业务");
        }
    }
}

#[path = "批次A测试.rs"]
mod batch_a;
