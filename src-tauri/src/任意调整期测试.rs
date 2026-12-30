use super::*;
use serde_json::json;

fn voucher(period: &str, n: i64) -> Sheet {
    let mut j = journal(202612, n);
    for row in &mut j.rows[1..] {
        row[2] = period.into();
        row[5] = "8".into();
    }
    j.rows[2][7] = "主营业务收入".into();
    j
}

#[test]
fn 任意调整期_同日同号分开查汇总到十二月() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            voucher("2026年12月", 100),
            voucher("2026-15", 20),
            voucher("AA", 3),
        ],
    );
    let rows = db::query::candidates(&c, "记-8", "", 0).unwrap();
    assert_eq!(rows.len(), 3);
    for (r, (key, n)) in rows
        .iter()
        .zip([("202612", 100), ("202615", 20), ("2026-AA", 3)])
    {
        assert_eq!(r[1], key);
        let t = query(
            &c,
            &Query {
                voucher: r[0].clone(),
                ..q("凭证")
            },
        )
        .unwrap();
        assert_eq!((t.len(), t.dr, t.cr), (2, n * 10000, n * 10000));
        assert!(t.read(&c, 0, 2).unwrap().iter().all(|x| x[10] == key));
        let lines = counterpart::lines(&c, &r[0]).unwrap();
        assert_eq!(lines.len(), 2);
        counterpart::jobs::store(&c, &r[0], &lines, &counterpart::split(&lines, 200), false)
            .unwrap();
    }
    for (tags, count) in [(vec![], 2), (vec!["2026-AA".to_owned()], 4)] {
        let page = query(
            &c,
            &Query {
                from: 202612,
                to: 202612,
                adjustments_raw: Some(tags),
                ..q("序时账")
            },
        )
        .unwrap();
        assert_eq!(page.len(), count);
    }
    let a = json!({"from":202612,"to":202612,"code":"001"});
    let m = monthly::read(&c, &a).unwrap();
    assert_eq!(m.as_array().unwrap().len(), 1);
    assert_eq!(m[0][6], "123.00");
    assert!(m[0][11].as_str().unwrap().contains("含调整期数据"));
    assert!(analysis::report_period(&c, &a)
        .unwrap()
        .label
        .contains("含调整期数据"));
    assert_eq!(counterpart::jobs::list(&c, &a).unwrap()["debit"], "123.00");
}

#[test]
fn 任意调整期_补新替换勾选人工确认与辅助关联() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            voucher("202612", 10),
            voucher("202613", 10),
            voucher("2026-ADJ", 10),
        ],
    );
    let b = preview(&mut c, vec![voucher("2026AA", 10)]);
    assert_eq!(b.summary["overlap"], json!([]));
    b.commit(&mut c, "补新").unwrap();
    let mut aux = voucher("2026-AA", 10);
    aux.file = "辅助明细".into();
    save(&mut c, vec![aux]);
    assert_eq!(scalar(&c,"SELECT count(*) FROM entries a JOIN entries j ON j.id=a.link WHERE a.k='A' AND j.v LIKE '%2026-AA%'"),2);
    for r in sets(&c, "SELECT v,id FROM entries WHERE k='J' AND code='002'").unwrap() {
        mark(&mut c, "凭证", &r[0]).unwrap();
        mark(&mut c, "分录", &r[1]).unwrap();
        closing::edit(&c, &json!({"id":r[1].parse::<i64>().unwrap(),"amount":"1"})).unwrap();
    }
    let b = preview(&mut c, vec![voucher("AA", 8)]);
    assert_eq!(b.summary["overlap"].as_array().unwrap().len(), 1);
    assert_eq!(b.summary["overlap"][0][1], "2026-AA");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM marks"), 6);
    assert_eq!(scalar(&c, "SELECT count(*) FROM closing WHERE manual=1"), 3);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM pending WHERE summary LIKE '%2026-AA%'"
        ),
        3
    );
    assert_eq!(query(&c, &q("序时账")).unwrap().dr, 380000);
}

fn balance(c: &mut Connection, n: i64, cover: &str) {
    let mut s = bal(202612, n);
    s.rows[2][4] = "主营业务收入".into();
    let mut b = Batch::new(c, vec![s]).unwrap();
    b.cards[0].cover = cover.into();
    b.preview(c).unwrap();
    b.commit(c, "更新").unwrap();
}
#[test]
fn 任意调整期_跳号追加保留原余额及已含调整清单() {
    let mut c = fresh();
    let check = |c: &Connection, n: &str| {
        let r = &query(c, &q("余额")).unwrap().rows[0];
        assert_eq!(r[9], n, "{r:?}");
        if !n.is_empty() {
            assert_eq!(r[6], n)
        }
    };
    balance(&mut c, 100, "12");
    save(&mut c, vec![voucher("15期", 20)]);
    check(&c, "120.00");
    save(&mut c, vec![voucher("2026-AA", 3)]);
    check(&c, "123.00");
    balance(&mut c, 103, "AA");
    check(&c, "123.00");
    assert!(query(&c, &q("余额")).unwrap().rows[0][13].contains("2026-AA"));
    save(&mut c, vec![voucher("15", 21)]);
    check(&c, "124.00");
    balance(&mut c, 124, "15、AA");
    check(&c, "124.00");
    save(&mut c, vec![voucher("TZ", 5)]);
    check(&c, "129.00");
    save(&mut c, vec![voucher("AA", 4)]);
    check(&c, "129.00");
}

#[test]
fn 任意调整期_旧版账套迁移保留整数凭证键() {
    let file = path("auditbook");
    let old = Connection::open(&file).unwrap();
    old.execute_batch("CREATE TABLE schema_version(id INTEGER PRIMARY KEY,version INTEGER);INSERT INTO schema_version VALUES(1,1);").unwrap();
    old.execute_batch(include_str!("db/schema.sql")).unwrap();
    old.execute_batch(include_str!("db/flows.sql")).unwrap();
    old.execute_batch("INSERT INTO sources(id,file,sheet) VALUES(1,'旧账','表一');
       INSERT INTO entries(k,p,firstp,cover,day,word,no,v,code,name,dr,src,line,dims,qty,unit)
       SELECT 'J',p,p,p,'2026-12-01','记','8',json_array(p,'记','8'),'001','应收账款',10000,1,1,'','','' FROM (SELECT 202612 p UNION ALL SELECT 202613);
       INSERT INTO flows SELECT * FROM monthly;").unwrap();
    drop(old);
    let mut c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT version FROM schema_version"), 7);
    save(&mut c, vec![voucher("AA", 5)]);
    drop(c);
    let c = db::open(&file).unwrap();
    let rows = db::query::candidates(&c, "8", "", 0).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1][0], r#"[202613,"记","8"]"#);
    assert_eq!(query(&c, &q("序时账")).unwrap().dr, 70000);
}

#[test]
fn 任意调整期_独立年份列及不同原始标识() {
    let mut c = fresh();
    let mut j = sheet("序时账", "年度,期间,凭证号,科目编码,借方金额,贷方金额");
    for key in [
        "202601",
        "2026-02",
        "202616",
        "2026-ADJ",
        "2026-TZ",
        "2026调整期",
        "2026年末调整",
        "AA",
        "15",
        "202699",
        "2026-100",
        "调整A2",
    ] {
        j.rows.push(vec![
            "2026".into(),
            key.into(),
            "8".into(),
            "001".into(),
            "1".into(),
            "0".into(),
        ]);
    }
    save(&mut c, vec![j]);
    let keys = db::query::candidates(&c, "8", "", 0)
        .unwrap()
        .into_iter()
        .map(|r| r[1].clone())
        .collect::<Vec<_>>();
    assert_eq!(keys.len(), 12);
    for k in [
        "202601",
        "202602",
        "202616",
        "2026-ADJ",
        "2026-TZ",
        "2026-调整期",
        "2026-年末调整",
        "2026-AA",
        "202615",
        "202699",
        "2026-100",
        "2026-调整A2",
    ] {
        assert!(keys.iter().any(|s| s == k), "{keys:?}");
    }
}

#[test]
fn 任意调整期_标题识别与日期回退() {
    let mut c = fresh();
    let mut j = voucher("", 6);
    j.file = "序时账2026-ADJ.xlsx".into();
    save(&mut c, vec![j]);
    assert_eq!(
        db::query::candidates(&c, "8", "", 0).unwrap()[0][1],
        "2026-ADJ"
    );
    let mut j = voucher("", 2);
    j.file = "2026年1至12月序时账".into();
    for r in &mut j.rows[1..] {
        r[3] = "2026-03-01".into()
    }
    save(&mut c, vec![j]);
    assert_eq!(
        db::query::candidates(&c, "8", "", 0).unwrap()[0][1],
        "202603"
    );
    let mut b = bal(202612, 8);
    b.file = "2026年12月余额表（含ADJ期）".into();
    let b = preview(&mut c, vec![b]);
    assert_eq!(b.cards[0].cover, "ADJ");
}

#[test]
fn 任意调整期_已含部分的账表核对与跨年衔接() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            voucher("12", 100),
            voucher("AA", 3),
            voucher("ADJ", 6),
            voucher("15", 20),
        ],
    );
    balance(&mut c, 103, "AA");
    let issues = sets(
        &c,
        "SELECT result FROM issues WHERE item='账表发生核对' AND p=202612 AND json_extract(evidence,'$.from')=202612",
    )
    .unwrap();
    assert_eq!(issues, vec![vec!["相符".to_owned()]; 2]);
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='账表发生核对' AND p=202612 AND status='待核实'"),0);
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,期初余额,期末余额\n202701,001,129,129",
        )],
    );
    assert_eq!(
        sets(
            &c,
            "SELECT result FROM issues WHERE item='跨年衔接' AND code='001'"
        )
        .unwrap()[0][0],
        "相符"
    );
    let a = json!({"from":202612,"to":202612});
    let table = reports::run(&mut c, &a).unwrap();
    let income = table["income"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r[0] == "营业收入")
        .unwrap();
    assert_eq!(income[1], "129.00");
    let suite = analysis::Suite::build(
        &mut c,
        &json!({"from":202612,"to":202612,"mode":"环比分析","annual":true,"kind":3}),
    )
    .unwrap();
    assert!(suite.periods[0].label.contains("含调整期数据"));
    assert_eq!(suite.periods[0].factor, 12.);
    assert!(suite.data()["headers"].to_string().contains("含调整期数据"));
}

#[test]
fn 任意调整期_余额已含未另导的调整也要注明() {
    let mut c = fresh();
    balance(&mut c, 103, "AA");
    let a = json!({"from":202612,"to":202612});
    assert!(analysis::report_period(&c, &a)
        .unwrap()
        .label
        .contains("含调整期数据"));
    assert!(monthly::read(&c, &a).unwrap()[0][11]
        .as_str()
        .unwrap()
        .contains("含调整期数据"));
}

#[test]
fn 任意调整期_同时替换旧期与补入已含新期() {
    let mut c = fresh();
    save(&mut c, vec![voucher("15", 4)]);
    balance(&mut c, 103, "AA");
    save(&mut c, vec![voucher("15", 5), voucher("AA", 3)]);
    assert_eq!(query(&c, &q("余额")).unwrap().rows[0][9], "108.00");
}

#[test]
fn 任意调整期_同年多种标识的逐期核对与排除() {
    let mut c = fresh();
    let mut cancelled = voucher("2026-TZ", 30);
    cancelled.rows[1][12] = "未过账".into();
    save(
        &mut c,
        vec![
            voucher("99", 10),
            voucher("AA", 1),
            voucher("ADJ", 2),
            cancelled,
        ],
    );
    let table = query(&c, &q("体检")).unwrap();
    assert!(table
        .rows
        .iter()
        .any(|r| r[0] == "2026-TZ" && r[1] == "状态排除"));
    for key in ["202699", "2026-AA", "2026-ADJ"] {
        assert!(table
            .rows
            .iter()
            .any(|r| r[0] == key && r[1] == "逐凭证平衡" && r[2] == "相符"));
    }
    let exact = query(
        &c,
        &Query {
            raw_period: "2026-AA".into(),
            ..q("序时账")
        },
    )
    .unwrap();
    assert_eq!(exact.len(), 2);
    assert!(exact
        .read(&c, 0, 2)
        .unwrap()
        .iter()
        .all(|r| r[10] == "2026-AA"));
    let all = db::query::candidates(&c, "8", "", 0).unwrap();
    for pair in all.windows(2) {
        assert_eq!(
            db::query::candidates(&c, "", &pair[0][0], 1).unwrap()[0],
            pair[1]
        );
    }
    save(&mut c, vec![voucher("AA", 7)]);
    assert_eq!(query(&c, &q("序时账")).unwrap().dr, 190000);
    assert_eq!(
        monthly::read(&c, &json!({"from":202612,"to":202612,"code":"001"})).unwrap()[0][6],
        "19.00"
    );
}

#[test]
fn 任意调整期_只有十二月余额表再补分录报表不漏基准发生() {
    let mut c = fresh();
    balance(&mut c, 100, "12");
    save(&mut c, vec![voucher("15", 5), voucher("AA", 3)]);
    let a = json!({"from":202612,"to":202612});
    let t = reports::run(&mut c, &a).unwrap();
    let income = t["income"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r[0] == "营业收入")
        .unwrap();
    assert_eq!(income[1], "108.00");
    balance(&mut c, 103, "");
    let r = &query(&c, &q("余额")).unwrap().rows[0];
    assert_eq!(r[9], "");
    assert!(r[13].contains("待核"));
    assert_eq!(r[6], "");
}
