use super::*;
#[path="business_tests.rs"]
mod business;
#[path="任意调整期测试.rs"]
mod adjustments;
#[path = "余额推算测试.rs"]
mod rolling;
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
        hidden: 0,
        file: file.into(),
        sheet: "表一".into(),
        format: "CSV".into(),
        merges: vec![],
        rows: s
            .lines()
            .map(|l| l.split(',').map(str::to_owned).collect())
            .collect(),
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
    assert_eq!(scalar(&c, "SELECT version FROM schema_version"), 6);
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
    let b = preview(&mut c, vec![next, bal(202602, 20)]);
    assert_eq!(b.summary["direct"], true, "{}", b.summary);
    let bad = preview(&mut c, vec![journal(202602, 20), bal(202602, 21)]);
    assert_eq!(bad.summary["direct"], false);
    let mut unbalanced = journal(202602, 20);
    unbalanced.rows[2][5] = "0002".into();
    let d = preview(&mut c, vec![unbalanced, bal(202602, 20)]);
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
    assert_eq!(v["failed"], 0, "{v}");
    let t = query(&c, &q("序时账")).unwrap();
    assert_eq!((t.len(), t.dr), (2, 100000));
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
    assert_eq!(balance(&c), "");
}
#[test]
fn 导入09_同口径辅助余额() {
    let mut c = fresh();
    let b = sheet(
        "余额",
        "期间,科目编码,期末余额,启用辅助\n202601,11,100,\n202601,1101,98,是\n202601,1102,2,否",
    );
    save(&mut c, vec![b]);
    for (n, result) in [(98, "相符"), (97, "差额 1.0000")] {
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

#[path="阶段四测试.rs"]
mod stage4;
#[path="阶段三测试.rs"]
mod stage3;
#[path="验收复核.rs"]
mod review;
#[path="导入配期测试.rs"]
mod matching;
