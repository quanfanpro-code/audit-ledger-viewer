use super::*;
use serde_json::json;

#[test]
fn 体检核实_试算全量分组且先筛选再分页() {
    let mut c = fresh();
    let mut j = journal(202501, 1);
    for i in 1..=80 {
        let mut rows = j.rows[1..3].to_vec();
        for row in &mut rows {
            row[5] = i.to_string();
        }
        j.rows.extend_from_slice(&rows);
        j.rows.extend(rows);
    }
    let trial = save(&mut c, vec![j]);
    assert_eq!(trial["checks"].as_array().unwrap().len(), 150);
    assert_eq!(
        trial["modes"]["更新"]["breakdown"],
        json!([["疑似重复", "160"]])
    );
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let desk = workspace::Desk::default();
    let mut run = |op, a| s.act(op, a, &desk).unwrap();
    let mut page = json!({"revision":0,"auditItem":"疑似重复","auditStatus":"待处理","limit":100});
    let first = run("auditPage", page.clone());
    assert_eq!(first["hasMore"], true);
    assert_eq!(
        run("auditAck", json!({"items":first["rows"]}))["pending"],
        60
    );
    page["revision"] = json!(1);
    let rest = run("auditPage", page);
    assert_eq!(rest["rows"].as_array().unwrap().len(), 60);
    assert_eq!(rest["hasMore"], false);
}

#[test]
fn 体检核实_重导保留原项并按行数金额和状态复亮() {
    let mut s = workspace::Session::default();
    s.db = Some(fresh());
    let desk = workspace::Desk::default();
    let run = |s: &mut workspace::Session, op, a| s.act(op, a, &desk).unwrap();
    let import = |s: &mut workspace::Session, n, count| {
        let mut j = journal(202501, n);
        for _ in 1..count {
            j.rows.push(j.rows[1].clone());
        }
        save(s.db.as_mut().unwrap(), vec![j]);
    };
    import(&mut s, 10, 2);
    let mut items = vec![];
    for item in ["疑似重复", "序时账全表", "凭证借贷"] {
        let page = run(
            &mut s,
            "auditPage",
            json!({"revision":0,"auditItem":item,"auditStatus":"待处理"}),
        );
        items.push(page["rows"][0].clone());
    }
    assert_eq!(
        run(&mut s, "auditAck", json!({"items":items}))["pending"],
        0
    );
    import(&mut s, 10, 2);
    assert_eq!(run(&mut s, "auditOverview", json!({}))["acked"], 3);
    import(&mut s, 20, 2);
    assert_eq!(run(&mut s, "auditOverview", json!({}))["pending"], 3);
    assert!(s.act("auditAck", json!({"items":items}), &desk).is_err());
    import(&mut s, 10, 2);
    assert_eq!(run(&mut s, "auditOverview", json!({}))["acked"], 0);
    let again = run(
        &mut s,
        "auditPage",
        json!({"revision":1,"auditItem":"疑似重复"}),
    );
    run(&mut s, "auditAck", json!({"items":again["rows"]}));
    import(&mut s, 10, 3);
    assert_eq!(run(&mut s, "auditOverview", json!({}))["acked"], 0);
    let changed = run(
        &mut s,
        "auditPage",
        json!({"revision":2,"auditItem":"疑似重复"}),
    );
    run(&mut s, "auditAck", json!({"items":changed["rows"]}));
    s.db.as_ref()
        .unwrap()
        .execute(
            "UPDATE issues SET status='有差异' WHERE item='疑似重复'",
            [],
        )
        .unwrap();
    assert_eq!(run(&mut s, "auditOverview", json!({}))["acked"], 0);
}

#[test]
fn 体检核实_空备注批量清零和撤销() {
    let mut c = fresh();
    let mut j = journal(202501, 10);
    j.rows.extend_from_within(1..);
    save(&mut c, vec![j]);
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let desk = workspace::Desk::default();
    let mut run = |op, a| s.act(op, a, &desk).unwrap();
    let page =
        |revision, status| json!({"revision":revision,"auditItem":"疑似重复","auditStatus":status});
    let rows = run("auditPage", page(0, "待处理"))["rows"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    let keys = json!([rows[0]["groupKey"], rows[1]["groupKey"]]);
    assert_eq!(
        run("auditAck", json!({"items":[rows[0]],"note":""})),
        json!({"revision":1,"pending":1})
    );
    let checked = run("auditPage", page(1, "已核实"));
    assert_eq!(checked["rows"][0]["ackNote"], "");
    assert_eq!(checked["rows"][0]["ackAt"].as_str().unwrap().len(), 19);
    assert_eq!(
        run("auditUnack", json!({"groupKeys":[keys[0]]}))["pending"],
        2
    );
    assert_eq!(
        run("auditAck", json!({"items":rows,"note":"已查原账"}))["pending"],
        0
    );
    assert_eq!(run("auditPage", page(3, "待处理"))["rows"], json!([]));
    let overview = run("auditOverview", json!({}));
    assert_eq!(overview["acked"], 2);
    let g = overview["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["item"] == "疑似重复")
        .unwrap();
    assert_eq!((&g["pending"], &g["acked"]), (&json!(0), &json!(2)));
    let all = run("auditPage", page(3, "待核实"));
    assert_eq!(all["rows"][1]["ackNote"], "已查原账");
    assert_eq!(
        run("auditUnack", json!({"groupKeys":keys})),
        json!({"revision":4,"pending":2})
    );
    assert!(s.act("auditPage", page(3, "待处理"), &desk).is_err());
}

#[test]
fn r01_季度和系统名不覆盖日期() {
    for (file, expected) in [
        ("2025-Q1序时账.xlsx", "202501,202503"),
        ("2025-ERP.xlsx", "202501,202503"),
        ("2025-AA期.xlsx", "2025-AA"),
        ("2025年末调整.xlsx", "2025-年末调整"),
        ("2025调整期.xlsx", "2025-调整期"),
        ("2025年调整期.xlsx", "2025-调整期"),
        ("年末调整.xlsx", "2025-年末调整"),
        ("调整期.xlsx", "2025-调整期"),
    ] {
        let mut c = fresh();
        let s = sheet(
            file,
            "日期,凭证号,科目编码,借方金额,贷方金额\n2025-01-31,1,001,1,0\n2025-03-31,2,001,2,0",
        );
        save(&mut c, vec![s]);
        let periods: String = c
            .query_row(
                "select group_concat(rawp) from (select distinct rawp from entries order by rawp)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(periods, expected, "{file}");
    }
}

#[test]
fn r02_同名专栏空格保持位置和升级配对() {
    let p = path("auditbook");
    let mut c = db::open(&p).unwrap();
    save(&mut c,vec![sheet("账","期间,日期,凭证号,科目编码,借方金额,贷方金额,项目编码,项目名称,项目编码,项目名称\n202501,20250101,1,1,1,0,001,,002,乙\n202501,20250101,1,2,0,1,,,003,丙")]);
    let expected = [["项目:001；项目#2:002 乙"], ["项目#2:003 丙"]];
    let sql = "SELECT dims FROM entries ORDER BY line";
    assert_eq!(sets(&c, sql).unwrap(), expected);
    c.execute_batch("UPDATE entries SET dims='旧值'; UPDATE schema_version SET version=6")
        .unwrap();
    drop(c);
    assert_eq!(sets(&db::open(&p).unwrap(), sql).unwrap(), expected);
}

#[test]
fn r03_余额每个金额列都校验编码() {
    for field in [
        "期初借方",
        "期初贷方",
        "期末借方",
        "期末贷方",
        "年初余额",
        "年初借方",
        "年初贷方",
        "累计借方",
        "累计贷方",
    ] {
        let mut c = fresh();
        let s=sheet("金额表",&format!("期间,科目编码,科目名称,借方发生额,贷方发生额,期末余额,{field}\n202501,1,现金,1,0,1,\n202501,,漏码,,,,0"));
        let mut b = Batch::new(&c, vec![s]).unwrap();
        let msg = b
            .preview(&mut c)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            ["金额表", "表一", "第 3 行", "缺少科目编码"]
                .iter()
                .all(|t| msg.contains(t)),
            "{field}: {msg}"
        );
    }
}

fn detail() -> Sheet {
    let mut a = journal(202501, 10);
    a.file = "辅助明细".into();
    a
}

#[test]
fn y03_升级回退辅助行再生成主账信息() {
    let p = path("auditbook");
    let mut c = db::open(&p).unwrap();
    save(&mut c, vec![journal(202501, 10), detail()]);
    c.execute_batch("UPDATE schema_version SET version=6; UPDATE entries SET line=999,link=NULL WHERE k='A' AND code='001'").unwrap();
    drop(c);
    let c = db::open(&p).unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='A' AND link IS NULL"
        ),
        1
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='J' AND extra!=''"),
        0
    );
}

#[test]
fn y04_补新辅助同步分录凭证勾选() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let r = &sets(&c, "SELECT id,v FROM entries WHERE code='001'").unwrap()[0];
    for (kind, key) in [("分录", &r[0]), ("凭证", &r[1])] {
        db::audit::mark_details(&mut c, kind, key, Some("核"), Some("备注")).unwrap();
    }
    preview(&mut c, vec![detail()])
        .commit(&mut c, "补新")
        .unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM marks WHERE tag='核' AND note='备注'"
        ),
        2
    );
    for row in sets(&c, "SELECT kind,key,summary FROM marks").unwrap() {
        assert_eq!(
            db::audit::signature(&c, &row[0], &row[1]).unwrap().unwrap(),
            row[2]
        );
    }
}

#[test]
fn y05_失效或重复合并规则不连累有效项() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    db::put(&c,"财务分析",r#"{"aliases":[{"name":"甲方","id":"1","label":"甲"},{"name":"不存在","id":"2","label":"乙"}]}"#).unwrap();
    assert_eq!(analysis::active_aliases(&c).unwrap().0.len(), 1);
    db::audit::refresh(&c, &[202501].into()).unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='客商合并规则' AND status='待核实'"
        ),
        1
    );
}

fn balance_row(c: &Connection, from: i64, to: i64, code: &str) -> Vec<String> {
    query(
        c,
        &Query {
            from,
            to,
            code: code.into(),
            ..q("余额")
        },
    )
    .unwrap()
    .rows
    .into_iter()
    .find(|r| r[0] == code)
    .unwrap()
}

#[test]
fn r04_冲突不能正倒推直到独立余额恢复() {
    let mut c = fresh();
    save(&mut c,vec![journal(202503,10),
        sheet("月表","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202502,001,应收账款,,0,0,100"),
        sheet("累计","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202502,001,应收账款,,0,0,120")]);
    for estimate in ["0", "1"] {
        db::put(&c, db::balance::OPTION, estimate).unwrap();
        for from in [202501, 202503] {
            assert_eq!(balance_row(&c, from, 202503, "001")[9], "");
        }
        if estimate == "1" {
            assert_eq!(balance_row(&c, 202501, 202501, "001")[9], "");
        }
    }
    save(&mut c,vec![sheet("新表","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202504,001,应收账款,130,0,0,130"),journal(202505,10)]);
    assert_eq!(balance_row(&c, 202505, 202505, "001")[9], "140.00");
}

#[test]
fn r05_十二月归零后追加未覆盖的调整期() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("序时账","期间,日期,凭证号,科目编码,科目名称,借方,贷方\n202512,20251201,1,660201,管理费用,10,0\n202512,20251201,1,1001,现金,0,10\n202512,20251202,2,660201,管理费用,-10,0\n202512,20251202,2,1001,现金,0,-10\n2025-AA,20251231,3,660201,管理费用,30000,0\n2025-AA,20251231,3,1001,现金,0,30000"),
        sheet("余额不含调整","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额\n202512,6602,管理费用,0,0,0,0\n202512,660202,管理费用,0,0,0,0\n202512,1001,现金,0,0,0,0")]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='红冲归零' AND code='660201'"
        ),
        1
    );
    assert_eq!(balance_row(&c, 202512, 202512, "660201")[9], "30000.00");
}

#[test]
fn y01_未提供发生额与明确为零分开() {
    let c = fresh();
    c.execute_batch("INSERT INTO entries(k,code,p,firstp,rawp,opening,closing,dr) VALUES ('B','1',202501,202501,'202501',10,20,NULL),('B','2',202501,202501,'202501',10,20,0); UPDATE entries SET cover=p").unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(
        sets(
            &c,
            "SELECT code,status FROM issues WHERE item='科目余额变动' ORDER BY code"
        )
        .unwrap(),
        [["1", "未执行"], ["2", "有差异"]]
    );
}

#[test]
fn y02_辅助和总账先统一调整覆盖() {
    let c = fresh();
    c.execute_batch("INSERT INTO entries(k,code,p,firstp,rawp,closing,cover,enabled,dims) VALUES ('B','1',202512,202512,'202512',100,202512,'是',''),('H','1',202512,202512,'202512',103,202513,'','客户:甲');
        INSERT INTO entries(k,code,p,rawp,dr) VALUES('J','1',202513,'202513',3)").unwrap();
    let check = |status: &str| {
        db::audit::refresh_where(&c, "1").unwrap();
        assert_eq!(
            sets(&c, "SELECT status FROM issues WHERE item='辅助余额核对'").unwrap(),
            [[status]]
        );
    };
    check("已相符");
    c.execute_batch("UPDATE entries SET cover=0 WHERE k='H'")
        .unwrap();
    check("待核实");
}

#[test]
fn r06_仅调整期出现也需跨年待核() {
    let c = fresh();
    c.execute_batch(
        "INSERT INTO entries(k,p,rawp,firstp,cover,code,dims,opening,closing,dr) VALUES
    ('H',202512,'202512',202512,202512,'1','客户:01 甲',1,1,0),
    ('H',202601,'202601',202601,202601,'2','客户:02 乙',3,3,0),
    ('B',202512,'202512',202512,202512,'1','',1,1,0),
    ('B',202601,'202601',202601,202601,'2','',3,3,0),
    ('J',202599,'2025-AA',202599,202599,'2','客户:02 乙',NULL,NULL,3),
    ('J',202599,'2025-AA',202599,202599,'3','客户:03 丙',NULL,NULL,4)",
    )
    .unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item LIKE '%跨年衔接' AND code IN ('2','3') AND status='待核实' AND json_extract(evidence,'$.delta') IS NULL AND json_extract(evidence,'$.adj')='2025-AA'"),4);
}

#[test]
fn r07_同表先合并不同表再比且调整只加一次() {
    let c = fresh();
    c.execute_batch(
        "INSERT INTO entries(k,p,rawp,firstp,cover,code,dims,opening,closing,dr,src) VALUES
    ('H',202512,'202512',202512,202512,'1','客户:01 甲',40,40,0,1),
    ('H',202512,'202512',202512,202512,'1','客户:02 乙',60,60,0,1),
    ('H',202512,'202512',202501,202512,'1','客户:01 甲',50,50,0,2),
    ('H',202512,'202512',202501,202512,'1','客户:02 乙',50,50,0,2),
    ('H',202601,'202601',202601,202601,'1','客户:01 甲',103,103,0,3),
    ('J',202599,'2025-AA',202599,202599,'1','客户:02 乙',NULL,NULL,3,4)",
    )
    .unwrap();
    db::put(&c,"财务分析",r#"{"aliases":[{"name":"甲","id":"U","label":"合并"},{"name":"乙","id":"U","label":"合并"}]}"#).unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='辅助跨年衔接' AND status='已相符' AND json_extract(evidence,'$.bookAmount')=103"),1);
    c.execute_batch("UPDATE entries SET closing=51 WHERE src=2")
        .unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='期末冲突'"),
        1
    );
}

#[test]
fn y13_批量换码只在同科目同类别查找() {
    let c = fresh();
    c.execute_batch(
        "WITH RECURSIVE x(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM x WHERE i<2000)
        INSERT INTO entries(k,p,firstp,rawp,cover,code,dims,opening,closing)
        SELECT 'H',202512,202512,'202512',202512,'1','客户:A'||i||' 甲'||i,i,i FROM x UNION ALL
        SELECT 'H',202601,202601,'202601',202601,'1','客户:B'||i||' 甲'||i,i,i FROM x UNION ALL
        SELECT 'H',202601,202601,'202601',202601,'1','供应商:0 甲1',1,1",
    )
    .unwrap();
    let start = Instant::now();
    let tx = c.unchecked_transaction().unwrap();
    db::audit::refresh_where(&tx, "1").unwrap();
    tx.commit().unwrap();
    eprintln!("4001 个对象，按正式导入单事务核对 {:?}", start.elapsed());
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='辅助跨年衔接' AND json_extract(evidence,'$.possibleRecode') IS NOT NULL AND json_extract(evidence,'$.offset') IS NOT NULL"),4000);
}

#[test]
fn y12_相符事项只存摘要点开才分页() {
    let mut c = fresh();
    let mut j = journal(202501, 1);
    for n in 2..=6 {
        let mut more = journal(202501, 1);
        for row in &mut more.rows[1..] {
            row[5] = n.to_string();
        }
        j.rows.extend(more.rows.into_iter().skip(1));
    }
    save(&mut c,vec![j,sheet("余额","期间,科目编码,期初余额,借方发生额,贷方发生额,期末余额\n202501,001,0,6,0,6\n202501,002,0,0,6,-6")]);
    let id = scalar(
        &c,
        "SELECT rowid FROM issues WHERE item='账表发生核对' AND code='001' AND status='已相符'",
    );
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='账表发生核对' AND json_type(evidence,'$.members') IS NOT NULL"),0);
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let desk = workspace::Desk::default();
    let mut after = 0;
    for i in 0..3 {
        let page = s
            .act(
                "auditMembers",
                serde_json::json!({"revision":0,"issueId":id,"afterId":after,"limit":2}),
                &desk,
            )
            .unwrap();
        assert_eq!(page["members"].as_array().unwrap().len(), 2);
        assert_eq!(page["members"][0][2], 2 + i * 4);
        assert_eq!(page["hasMore"], i < 2);
        after = page["members"][1][0].as_i64().unwrap();
    }
    assert!(s
        .act(
            "auditMembers",
            serde_json::json!({"issueId":id,"revision":1}),
            &desk
        )
        .is_err());
}

#[test]
fn y12_旧证据普通列表裁剪和重复组分页() {
    let mut c = fresh();
    let mut j = journal(202501, 1);
    j.rows.push(j.rows[1].clone());
    save(&mut c, vec![j]);
    let id = scalar(&c, "SELECT rowid FROM issues WHERE item='疑似重复'");
    c.execute_batch("UPDATE issues SET evidence=json_set(evidence,'$.members',json('[[1,1,2,\"202501\"],[3,1,4,\"202501\"]]')) WHERE item='疑似重复'").unwrap();
    let mut s = workspace::Session::default();
    s.db = Some(c);
    let desk = workspace::Desk::default();
    let page = s
        .act(
            "auditPage",
            serde_json::json!({"revision":0,"auditItem":"疑似重复","offset":0,"limit":1}),
            &desk,
        )
        .unwrap();
    assert_eq!(page["rows"][0]["memberCount"], 2);
    assert!(page["rows"][0].get("members").is_none());
    let details = s
        .act(
            "auditMembers",
            serde_json::json!({"revision":0,"issueId":id,"limit":1}),
            &desk,
        )
        .unwrap();
    assert_eq!(details["hasMore"], true);
    assert_eq!(details["members"][0][2], 2);
    assert_eq!(details["members"][0][4], page["rows"][0]["cells"][4]);
    assert_eq!(details["members"][0][5], "收款");
    assert_eq!(details["members"][0][6], "1.00");
}

#[test]
fn r08_同码同名客户供应商分户与旧记录兼容() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额\n202501,1221,其他应收款,0,0,0,0"),
        sheet("辅助余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额,客户编码,客户名称,供应商编码,供应商名称\n202501,1221,其他应收款,-100,0,0,-100,001,甲,,\n202501,1221,其他应收款,100,0,0,100,,,001,甲")]);
    let mut a = serde_json::json!({"from":202501,"to":202501,"reclass":true});
    let run = |c: &mut Connection, a: &Value| reports::run(c, a).unwrap();
    let r = run(&mut c, &a);
    let d = &r["detail"][1];
    assert_eq!(d["amount"], "100.00");
    assert_eq!(d["id"][2], "客户:001 甲");
    db::put(&c,"财务分析",r#"{"aliases":[{"code":"001","type":"客户","id":"U","label":"统一甲"},{"code":"001","type":"供应商","id":"U","label":"统一甲"}]}"#).unwrap();
    assert_eq!(run(&mut c, &a)["detail"], serde_json::json!([]));
    db::put(&c, "财务分析", "{}").unwrap();
    let old = serde_json::json!({"id":[202501,"1221","001 甲"],"amount":"30"});
    reclass::save(&c, 2025, r["version"].as_str().unwrap(), &old).unwrap();
    let ambiguous = run(&mut c, &a);
    assert_ne!(ambiguous["detail"][1]["amount"], "30.00");
    assert!(ambiguous["warnings"].to_string().contains("旧重分类"));
    c.execute_batch("UPDATE entries SET dims='供应商:002 乙' WHERE dims='供应商:001 甲'")
        .unwrap();
    assert_eq!(run(&mut c, &a)["detail"][1]["amount"], "30.00");
    a["edits"] = serde_json::json!([{"id":old["id"],"amount":"40"}]);
    assert_eq!(run(&mut c, &a)["detail"][1]["amount"], "40.00");
    a["edits"] = serde_json::json!([{"id":d["id"],"amount":"50"}]);
    assert_eq!(run(&mut c, &a)["detail"][1]["amount"], "50.00");
    assert_eq!(
        run(
            &mut c,
            &serde_json::json!({"from":202501,"to":202501,"reclass":true})
        )["detail"][1]["amount"],
        "50.00"
    );
}

#[test]
fn y14_月间净发生和导入极值超限() {
    let c = fresh();
    c.execute_batch("INSERT INTO entries(k,code,name,p,firstp,cover,rawp,dr,cr,src,line,qty,unit,price) VALUES('B','1','现金',202501,202501,202501,'202501',5000000000000000000,-5000000000000000000,1,1,'','','')").unwrap();
    let a=serde_json::json!({"from":202501,"to":202501});
    // 余额表发生额不代替分录。真正的月度借贷相减超限仍应报错。
    let rows=monthly::read(&c,&a).unwrap();
    assert_eq!(rows[0][6],"");
    assert_eq!(rows[0][7],"");
    c.execute_batch("INSERT INTO entries(k,code,name,p,firstp,cover,rawp,dr,cr,src,line,qty,unit,price,day,v)
        VALUES('J','1','现金',202501,202501,202501,'202501',5000000000000000000,-5000000000000000000,2,1,'','','','2025-01-01','1');
        INSERT INTO flows SELECT * FROM monthly").unwrap();
    let err = monthly::read(&c, &serde_json::json!({"from":202501,"to":202501,"runningBalance":false})).unwrap_err();
    assert!(err.to_string().contains("超限"));
    for s in [
        "922337203685477.58075",
        "17014118346046923173168730371588410.5728",
    ] {
        assert!(importer::parse::amount(s)
            .unwrap_err()
            .to_string()
            .contains("超限"));
    }
}

#[test]
fn y14_报表平衡差额超限() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额\n202501,1001,库存现金,1,0,0,1\n202501,2202,应付账款,1,0,0,1")]);
    c.execute_batch("UPDATE entries SET closing=5000000000000000000")
        .unwrap();
    let e = reports::run(&mut c, &serde_json::json!({"from":202501,"to":202501})).unwrap_err();
    assert!(e.to_string().contains("超限"), "{e}");
}

#[test]
fn y14_分户汇总超限() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额\n202501,1221,其他应收款,0,0,0,0"),
        sheet("辅助余额","期间,科目编码,科目名称,期初余额,借方,贷方,期末余额,客户,项目\n202501,1221,其他应收款,0,0,0,0,甲,一\n202501,1221,其他应收款,0,0,0,0,甲,二")]);
    c.execute_batch("UPDATE entries SET closing=-5000000000000000000 WHERE k='H'")
        .unwrap();
    let e = reports::run(
        &mut c,
        &serde_json::json!({"from":202501,"to":202501,"reclass":true}),
    )
    .unwrap_err();
    assert!(e.to_string().contains("超限"), "{e}");
}

#[test]
fn y04_首次补入辅助不受选择的模式影响() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10)]);
    let v = sets(&c, "SELECT v FROM entries LIMIT 1").unwrap()[0][0].clone();
    mark(&mut c, "凭证", &v).unwrap();
    save(&mut c, vec![detail()]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM marks WHERE kind='凭证'"),
        1
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM pending WHERE kind='凭证'"),
        0
    );
}

#[test]
fn y05_冲突双方停用独立规则可用() {
    let c = fresh();
    c.execute_batch("INSERT INTO entries(k,p,rawp,code,dims) VALUES ('J',202501,'202501','1','客户:01 甲'),('J',202501,'202501','1','客户:02 乙')").unwrap();
    db::put(&c,"财务分析",r#"{"aliases":[{"code":"01","id":"1","label":"一"},{"code":"01","id":"2","label":"二"},{"code":"02","id":"3","label":"三"}]}"#).unwrap();
    let (valid, invalid) = analysis::active_aliases(&c).unwrap();
    assert_eq!(invalid, vec![1, 2]);
    assert_eq!(valid["2025:客户:02 乙"].0, "3");
}

#[test]
fn r02_专栏数不等升级不猜配对() {
    let p = path("auditbook");
    let mut c = db::open(&p).unwrap();
    save(
        &mut c,
        vec![sheet(
            "序时账",
            "日期,凭证号,科目编码,借,贷,项目编码,项目编码,项目名称\n20250101,1,1,1,0,001,002,乙",
        )],
    );
    c.execute_batch("UPDATE schema_version SET version=6; UPDATE entries SET dims='项目:旧值'")
        .unwrap();
    drop(c);
    let c = db::open(&p).unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE dims='项目:旧值'"),
        1
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='升级核验'"),
        1
    );
}

#[test]
fn r01_手工与期间列优先且保留调整名称() {
    let mut c = fresh();
    let mut batch = Batch::new(
        &c,
        vec![sheet(
            "2025-Q1",
            "日期,凭证号,科目编码,借,贷\n20250131,1,1,1,0\n20250228,1,1,1,0",
        )],
    )
    .unwrap();
    batch.cards[0].period = "2025-Q1".into();
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE rawp='2025-Q1'"),
        2
    );
    save(
        &mut c,
        vec![sheet(
            "2025-ERP",
            "期间,日期,凭证号,科目编码,借,贷\nERP,20250331,1,1,1,0",
        )],
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE rawp='2025-ERP'"),
        1
    );
}

#[test]
fn y14_净发生扣结转后超限() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,借,贷\n20250101,1,6602,管理费用,1,0\n20250101,1,1001,现金,0,1")]);
    c.execute_batch("UPDATE flows SET dr=5000000000000000000 WHERE code='6602'; INSERT OR REPLACE INTO closing SELECT id,-5000000000000000000,'人工确认',1 FROM entries WHERE code='6602'").unwrap();
    let e = reports::run(&mut c, &serde_json::json!({"from":202501,"to":202501})).unwrap_err();
    assert!(e.to_string().contains("超限"), "{e}");
}

#[test]
fn y12_分页保持累计范围和调整覆盖() {
    let mut c = fresh();
    let mut b=Batch::new(&c,vec![
        sheet("余额","期间,科目编码,年初余额,累计借方,累计贷方,期末余额\n202512,1,0,10,0,10"),
        sheet("序时账","期间,日期,凭证号,科目编码,借方,贷方\n202501,20250101,1,1,1,0\n202512,20251231,2,1,2,0\nAA,20251231,3,1,7,0\nADJ,20251231,4,1,3,0")]).unwrap();
    b.cards[0].cover = "AA".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    let id = scalar(
        &c,
        "SELECT rowid FROM issues WHERE item='账表发生核对' AND code='1'",
    );
    let page = db::audit::members(&c, &serde_json::json!({"issueId":id})).unwrap();
    let tags = page["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x[3].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(tags, ["202501", "202512", "2025-AA"]);
    assert!(db::audit::members(&c, &serde_json::json!({"issueId":id,"limit":501})).is_err());
}

#[test]
fn r06_调整分录多带部门时匹配次年客户余额() {
    let c = fresh();
    c.execute_batch(
        "INSERT INTO entries(k,p,rawp,firstp,cover,code,dims,opening,closing,dr) VALUES
    ('H',202512,'202512',202512,202512,'1','客户:01 甲',1,1,0),
    ('H',202601,'202601',202601,202601,'1','客户:02 乙',3,3,0),
    ('J',202599,'2025-AA',202599,202599,'1','客户:02 乙；部门:销售',NULL,NULL,3)",
    )
    .unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(sets(&c,"SELECT status,json_extract(evidence,'$.adj') FROM issues WHERE item='辅助跨年衔接' AND json_extract(evidence,'$.object') LIKE '客户:02%'").unwrap(),[["待核实","2025-AA"]]);
}

#[test]
fn r02_旧模板同名两套空映射按列补齐() {
    let mut card = importer::mapping::Card::default();
    card.labels = ["专项·编码", "专项·名称", "专项·编码#3", "专项·名称#4"]
        .map(String::from)
        .to_vec();
    card.fields = vec![String::new(); 4];
    importer::mapping::paired_headers(&mut card);
    assert_eq!(card.fields, ["维度:专项"; 4]);
}
