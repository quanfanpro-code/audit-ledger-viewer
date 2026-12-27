use super::*;
use serde_json::json;

#[test]
fn 复核_旧账重复辅助余额查询须报错() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "辅助余额",
            "期间,科目编码,客户,期末余额\n202601,1122,甲,60\n202601,1122,乙,40",
        )],
    );
    assert_eq!(query(&c, &q("辅助余额")).unwrap().rows.len(), 2);
    c.execute("UPDATE entries SET dims='客户:甲' WHERE k='H'", [])
        .unwrap();
    assert!(query(&c, &q("辅助余额")).is_err());
}

#[test]
fn 复核_已启用辅助而未提供余额时不可直接转出() {
    let mut c = fresh();
    save(&mut c, vec![sheet("余额","期间,科目编码,科目名称,启用辅助,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,是,0,0,10,-10")]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE enabled='是'"),
        1
    );
    let x = reports::run(&mut c, &json!({"from":202601,"to":202601,"reclass":true})).unwrap();
    assert_eq!(x["detail"][0]["pending"], true);
    assert_eq!(x["detail"][0]["include"], false);
}

#[test]
fn 复核_原凭证新增分录后不能只恢复旧的半张拆分() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    save(&mut c, vec![journal(202601, 10)]);
    let key = sets(&c, "SELECT v FROM entries LIMIT 1").unwrap()[0][0].clone();
    counterpart::jobs::manual(&mut c, &json!({"key":key,"pairs":[[1,2,"10"]]})).unwrap();
    save(&mut c, vec![journal(202601, 10)]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM allocation WHERE manual=1"),
        1
    );
    let other = journal(202601, 20);
    j.rows.extend_from_slice(&other.rows[1..]);
    save(&mut c, vec![j]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM allocation WHERE manual=1"),
        0
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM pending WHERE kind='人工拆分'"),
        1
    );
}

#[test]
fn 复核_旧拆分结果不能覆盖更新后的相同凭证() {
    let mut c = fresh();
    save(&mut c, vec![journal(202601, 10)]);
    let key = sets(&c, "SELECT v FROM entries LIMIT 1").unwrap()[0][0].clone();
    let lines = counterpart::lines(&c, &key).unwrap();
    let edges = counterpart::split(&lines, 200);
    save(&mut c, vec![journal(202601, 20)]);
    let current = counterpart::lines(&c, &key).unwrap();
    counterpart::jobs::store(
        &c,
        &key,
        &current,
        &counterpart::split(&current, 200),
        false,
    )
    .unwrap();
    assert!(counterpart::jobs::store(&c, &key, &lines, &edges, false).is_err());
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM allocation a JOIN entries e ON e.id=a.i"
        ),
        1
    );
}

#[test]
fn 复核_科目余额超过四位整数上限不能翻转方向() {
    let mut c = fresh();
    save(&mut c, vec![sheet("余额","期间,科目编码,期初余额,借方,贷方,期末余额\n202601,001,0,500000000000000,0,500000000000000\n202602,001,500000000000000,500000000000000,500000000000000,500000000000000")]);
    assert!(query(&c, &q("余额")).is_err());
}

#[test]
fn 复核_正常十二期被替换不得沿用覆盖不明的月末余额() {
    let mut c = fresh();
    save(&mut c, vec![journal(202612, 100), bal(202612, 100)]);
    assert_eq!(query(&c, &q("余额")).unwrap().rows[0][9], "100.00");
    save(&mut c, vec![journal(202612, 80)]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='B' AND cover=-1"),
        4
    );
    assert_eq!(query(&c, &q("余额")).unwrap().rows[0][9], "");
}

#[test]
fn 复核_重分类不能从未知期末余额转出() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,0,100,100,"),
        sheet("辅助余额","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,甲,0,0,100,-100\n202601,1122,应收账款,乙,0,100,0,100")
    ]);
    let x = reports::run(&mut c, &json!({"from":202601,"to":202601,"reclass":true})).unwrap();
    assert!(!x["detail"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["include"] == true));
}

#[test]
fn 复核_并行验收样本路径互不覆盖() {
    let paths = std::thread::scope(|s| {
        let jobs = (0..8)
            .map(|_| s.spawn(|| (0..4096).map(|_| path("auditbook")).collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .flat_map(|j| j.join().unwrap())
            .collect::<std::collections::HashSet<_>>()
    });
    assert_eq!(paths.len(), 8 * 4096);
}

#[test]
fn 复核_只更新辅助归属也应挂起人工结转() {
    let mut c = fresh();
    let aux = |name| {
        sheet("辅助明细",&format!("日期,凭证号,科目编码,科目名称,借方,贷方,客户\n20260101,1,6001,主营业务收入,10,,{name}"))
    };
    save(&mut c, vec![
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,6001,主营业务收入,10,\n20260101,1,4103,本年利润,,10"),
        aux("甲")
    ]);
    let id = scalar(&c, "SELECT id FROM entries WHERE k='J' AND code='6001'");
    closing::edit(&c, &json!({"id":id,"amount":"0"})).unwrap();
    save(&mut c, vec![aux("乙")]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM pending WHERE kind='人工结转'"),
        1
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM closing WHERE manual=1"), 0);
}

#[test]
fn 复核_跨年衔接不能忽略已含调整期的覆盖范围() {
    let mut c = fresh();
    save(&mut c, vec![journal(202613, 10)]);
    let mut b = preview(&mut c, vec![bal(202612, 110)]);
    b.cards[0].cover = "13".into();
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,期初余额,期末余额\n202701,001,110,110",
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
    save(&mut c, vec![journal(202613, 8)]);
    assert_eq!(
        sets(
            &c,
            "SELECT result FROM issues WHERE item='跨年衔接' AND code='001'"
        )
        .unwrap()[0][0],
        "待核"
    );
}

#[test]
fn 复核_合同缺客户时不能自动转出() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,0,0,113,-113"),
        sheet("辅助余额","期间,科目编码,科目名称,合同编号,增值税,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,A,13,0,0,113,-113")
    ]);
    let x = reports::run(&mut c, &json!({"from":202601,"to":202601,"settings":{"enabled":true,"groups":[{"group":"合同","source":"1122","dir":-1,"on":true,"target":"@合同负债"}]}})).unwrap();
    assert_eq!(x["detail"][0]["pending"], true);
    assert_eq!(x["detail"][0]["include"], false);
}

#[test]
fn 复核_同名不同编码的客商不能被统一编号碰撞吞并() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,0,100,0,100"),
        sheet("辅助余额","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,001 华兴,0,60,0,60\n202601,1122,应收账款,002 华兴,0,40,0,40")
    ]);
    let s = analysis::Suite::build(&mut c, &json!({"from":202601,"to":202601,"kind":7,"aliases":[{"year":2026,"code":"001","id":"原:客户:002 华兴","label":"华兴一"}]})).unwrap();
    assert_eq!(s.sheets[0].names.len(), 2);
}

#[test]
fn 复核_只有期末余额不能据此年化() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,期末余额\n202601,1002,银行存款,90",
        )],
    );
    let s =
        analysis::Suite::build(&mut c, &json!({"from":202601,"to":202601,"annual":true})).unwrap();
    assert!(!s.periods[0].ok);
    assert_eq!(s.periods[0].factor, 1.);
}

#[test]
fn 复核_过期预览不能覆盖另一个窗口提交的账() {
    let mut a = fresh();
    let mut b = db::open(std::path::Path::new(a.path().unwrap())).unwrap();
    let old = preview(&mut a, vec![journal(202601, 10)]);
    save(&mut b, vec![journal(202601, 20)]);
    assert!(old.commit(&mut a, "更新").is_err());
    assert_eq!(scalar(&a, "SELECT sum(dr) FROM entries"), 200000);
    assert_eq!(scalar(&a, "SELECT count(*) FROM history"), 1);
    save(&mut a, vec![journal(202601, 30)]);
    assert_eq!(scalar(&b, "SELECT sum(dr) FROM entries"), 300000);
}

#[test]
fn 复核_拒绝未来版本时文件保持原样() {
    let p = path("auditbook");
    Connection::open(&p)
        .unwrap()
        .execute_batch(
            "CREATE TABLE schema_version(id INTEGER PRIMARY KEY,version INTEGER);
         INSERT INTO schema_version VALUES(1,8);",
        )
        .unwrap();
    let original = fs::read(&p).unwrap();
    assert!(db::open(&p).is_err());
    assert!(fs::read(p).unwrap() == original, "拒绝打开却改写了文件");
}

#[test]
fn 复核_未作废仍须检查过账状态() {
    let mut c = fresh();
    let mut j = journal(202601, 10);
    j.rows[1][12] = "未作废，未过账".into();
    let result = save(&mut c, vec![j]);
    assert_eq!(result["excluded"], json!([["未过账", "1"]]));
    assert_eq!(query(&c, &q("序时账")).unwrap().len(), 0);
    let mut j = journal(202602, 10);
    j.rows[1][12] = "未作废，已过账".into();
    save(&mut c, vec![j]);
    assert_eq!(query(&c, &q("序时账")).unwrap().len(), 2);
}

#[test]
fn 复核_金额不能吞掉错误符号和小数点() {
    use importer::parse::amount;
    for v in [".", "--1", "1)", "(1", "+-2", "1.0-", "（1）", ".25", "+1"] {
        match v {
            "1.0-" | "（1）" => assert_eq!(amount(v).unwrap(), Some(-10000)),
            ".25" => assert_eq!(amount(v).unwrap(), Some(2500)),
            "+1" => assert_eq!(amount(v).unwrap(), Some(10000)),
            _ => assert!(amount(v).is_err(), "{v} 被错误接受"),
        }
    }
}

#[test]
fn 复核_残缺工作表不能当成完整原账() {
    let p = path("xls");
    fs::write(&p, "<Workbook><Worksheet><Table><Row><Cell><Data>甲</Data></Cell><Cell><Data>乙</Data></Cell></Row></Table>").unwrap();
    assert!(read(&p).is_err());
}

#[test]
fn 复核_累计表不能虚构分月覆盖() {
    let mut c = fresh();
    save(&mut c, vec![sheet("累计余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202609,6001,主营业务收入,0,0,900,-900")]);
    let a = json!({"from":202607,"to":202609,"annual":true,"kind":1});
    let s = analysis::Suite::build(&mut c, &a).unwrap();
    assert!(!s.periods[0].ok);
    assert_eq!(s.periods[0].factor, 1.);
    let y = analysis::Suite::build(&mut c, &json!({"from":202601,"to":202609,"kind":1})).unwrap();
    assert_eq!(y.graph.0[y.sheets[0].rows[0][0]].value, Some(900.));
}

#[test]
fn 复核_只有余额不能虚构零发生额和零利润() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,科目名称,期末余额\n202601,6001,主营业务收入,-90",
        )],
    );
    assert_eq!(query(&c, &q("余额")).unwrap().rows[0][6], "");
    let r = reports::run(&mut c, &json!({"from":202601,"to":202601})).unwrap();
    for k in ["营业收入", "净利润"] {
        assert!(
            !r["income"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x[0] == k && x[1] != ""),
            "{k}"
        );
    }
}

#[test]
fn 复核_跨年逐笔余额按当年期初衔接() {
    let mut c = fresh();
    save(&mut c, vec![journal(202512, 10), journal(202601, 20),
        sheet("余额","期间,科目编码,期初余额,借方,贷方,期末余额\n202512,001,100,10,0,110\n202601,001,150,20,0,170")]);
    let t = query(
        &c,
        &Query {
            from: 202512,
            to: 202601,
            code: "001".into(),
            ..q("明细")
        },
    )
    .unwrap();
    let rows = t.read(&c, 0, 2).unwrap();
    assert_eq!(rows[0][9], "110.00");
    assert_eq!(rows[1][9], "170.00");
}

#[test]
fn 复核_应收仅挂部门且为贷余不能自动转出() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,0,0,10,-10"),
        sheet("辅助余额","期间,科目编码,科目名称,部门,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,东,0,0,10,-10"),
    ]);
    let x = reports::run(&mut c, &json!({"from":202601,"to":202601,"reclass":true})).unwrap();
    assert_eq!(x["detail"][0]["pending"], true);
    assert_eq!(x["detail"][0]["include"], false);
}

#[test]
fn 复核_重复辅助余额不能静默丢掉第二行() {
    let mut c = fresh();
    let s = sheet(
        "辅助余额",
        "期间,科目编码,客户,期末余额\n202601,1122,甲,60\n202601,1122,甲,40",
    );
    let mut b = Batch::new(&c, vec![s]).unwrap();
    assert!(b.preview(&mut c).is_err());
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 0);
}

#[test]
fn 复核_重导相同主辅账不应挂起人工结转() {
    let mut c = fresh();
    let input = || {
        vec![
        sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方\n20260101,1,6001,主营业务收入,10,\n20260101,1,4103,本年利润,,10"),
        sheet("辅助明细","日期,凭证号,科目编码,科目名称,借方,贷方,客户\n20260101,1,6001,主营业务收入,10,,甲")
    ]
    };
    save(&mut c, input());
    let id = scalar(&c, "SELECT id FROM entries WHERE k='J' AND code='6001'");
    closing::edit(&c, &json!({"id":id,"amount":"0"})).unwrap();
    save(&mut c, input());
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM closing WHERE manual=1 AND amt=0"),
        1
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM pending"), 0);
    let mut changed = input();
    changed[1].rows[1][6] = "乙".into();
    save(&mut c, changed);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM pending WHERE kind='人工结转'"),
        1
    );
}

#[test]
fn 复核_拆分不能把待核且独立配平的多笔费用当成结转() {
    let rows = [
        ("管理费用", 30, 0),
        ("主营业务收入", 100, 0),
        ("财务费用", 45, 0),
        ("销售费用", 0, 75),
        ("其他收益", 23, 0),
        ("本年利润", 0, 123),
    ]
    .map(|(name, dr, cr)| counterpart::Line {
        name: name.into(),
        dr,
        cr,
        ..Default::default()
    });
    let edges = counterpart::split(&rows, 200);
    assert!(edges.iter().all(|e| !e.why.contains("结转损益规则")));
    for (i, r) in rows.iter().enumerate() {
        let sum: i64 = edges
            .iter()
            .map(|e| {
                if e.i == i {
                    e.a
                } else if e.j == i {
                    e.b
                } else {
                    0
                }
            })
            .sum();
        assert_eq!(sum, r.net());
    }
}

#[test]
fn 复核_轻量导出文本不能激活公式() {
    let c = fresh();
    let mut t = db::query::Table::small("摘要|科目编码|借方金额");
    for value in [
        "=1+1",
        " +2",
        "-2+1",
        "@甲",
        "\t=1",
        "＝1",
        "普通,含\"引号\"",
    ] {
        t.rows
            .push(vec![value.into(), "00001".into(), "-12.34".into()]);
    }
    let sel = exporter::Selection::new(&c, Arc::new(t), &[], "整表").unwrap();
    let bytes = sel.render(&c, true, |_| Ok(())).unwrap();
    let mut csv = csv::Reader::from_reader(bytes.as_slice());
    let rows = csv.records().collect::<csv::Result<Vec<_>>>().unwrap();
    assert_eq!(rows.len(), 7);
    for r in &rows {
        assert_eq!((&r[1], &r[2]), ("00001", "-12.34"));
        assert!(!r[0].trim_start().starts_with(['=', '+', '-', '@', '＝']));
    }
    assert_eq!(&rows[6][0], "普通,含\"引号\"");
}

#[test]
fn 待核修复_明细名补齐与红字双向配平() {
    let mut c = fresh();
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,9101,银行存款,销售,100,\n20250101,1,8301.01,服务项目,销售,,100\n20250110,2,8501.01,差旅费,费用,40,\n20250110,2,9101,银行存款,费用,,40\n20250131,3,8301.01,服务项目,转账,120,\n20250131,3,8301.01,服务项目,转账,-20,\n20250131,3,8501.01,差旅费,转账,,40\n20250131,3,7100,本年利润,转账,,100\n20250131,3,7100,本年利润,转账,40,");
    save(&mut c, vec![j]);
    assert_eq!(
        scalar(&c, "select count(*) from closing where why like '%待核%'"),
        2
    );
    let b = || {
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,8301,主营业务收入,0,100,100,0\n202501,8301.01,服务项目,0,100,100,0\n202501,8501,销售费用,0,40,40,0\n202501,8501.01,差旅费,0,40,40,0\n202501,7100,本年利润,0,40,100,-60\n202501,9101,银行存款,0,100,40,60")
    };
    save(&mut c, vec![b()]);
    assert_eq!(scalar(&c, "select count(*) from closing where amt<>0"), 5);
    let report = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    for (n, val) in [
        ("营业收入", "100.00"),
        ("销售费用", "40.00"),
        ("净利润", "60.00"),
    ] {
        assert_eq!(
            report["income"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r[0] == n)
                .unwrap()[1],
            val
        );
    }
    let id = scalar(&c, "select id from entries where k='J' and dr=1200000");
    closing::edit(&c, &json!({"id":id,"amount":"60"})).unwrap();
    save(&mut c, vec![b()]);
    assert_eq!(scalar(&c, "select amt from closing where manual=1"), 600000);
    assert_eq!(
        scalar(
            &c,
            "select count(*) from entries where k='J' and name='服务项目'"
        ),
        3
    );
}

#[test]
fn 待核修复_分录冲净不牵连其他客户但真差额仍拦截() {
    for (reverse, main, extra, pending) in [
        (-20, 90, "", false),
        (-19, 90, "", true),
        (-20, 91, "", true),
        (-20, 90, "\n202501,1122,应收账款,丁,,0,0,", true),
    ] {
        let mut c = fresh();
        let j=sheet("序时账",&format!("日期,凭证号,科目编码,科目名称,客户,借方,贷方\n20250103,1,1122,应收账款,丙,20,\n20250103,1,6001,主营业务收入,,,20\n20250104,2,1122,应收账款,丙,{reverse},\n20250104,2,6001,主营业务收入,,,{reverse}"));
        let b=sheet("余额",&format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,{main},0,0,{main}"));
        let h=sheet("辅助余额",&format!("期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲,100,0,0,100\n202501,1122,应收账款,乙,-10,0,0,-10{extra}"));
        save(&mut c, vec![j, b, h]);
        let r = reports::run(&mut c, &json!({"from":202501,"to":202501,"reclass":true})).unwrap();
        let rows = r["detail"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for d in rows {
            assert_eq!(d["pending"], pending, "{reverse} {main} {extra} {d}");
            assert_eq!(d["include"], !pending);
        }
        assert_eq!(
            db::balance::build(
                &c,
                &Query {
                    from: 202501,
                    to: 202501,
                    ..Default::default()
                },
                true
            )
            .unwrap()
            .rows
            .len(),
            if extra.is_empty() { 3 } else { 4 }
        );
    }
}

#[test]
fn 待核修复_月报借用全年层级不能借用年末金额() {
    let mut c = fresh();
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1010,银行存款,销售,60,\n20250101,1,7800.01,定制产品,销售,,60\n20250131,2,7800.01,定制产品,结转,60,\n20250131,2,4103,本年利润,结转,,60\n20251201,3,1010,银行存款,销售,500,\n20251201,3,7800.01,定制产品,销售,,500");
    let b=sheet("余额","期间,科目编码,科目名称,期初余额,累计借方,累计贷方,期末余额\n202512,7800,主营业务收入,0,60,560,-500\n202512,7800.01,定制产品,0,60,560,-500\n202512,4103,本年利润,0,0,60,-60\n202512,1010,银行存款,0,560,0,560");
    let mut batch = Batch::new(&c, vec![j, b]).unwrap();
    batch.cards[1].cumulative = true;
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    for (from, to, want) in [
        (202501, 202501, "60.00"),
        (202512, 202512, "500.00"),
        (202501, 202512, "560.00"),
    ] {
        let r = reports::run(&mut c, &json!({"from":from,"to":to,"readOnly":true})).unwrap();
        assert_eq!(r["accounts"]["7800.01"]["item"], "营业收入");
        assert_eq!(
            r["income"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x[0] == "净利润")
                .unwrap()[1],
            want
        );
    }
}

#[test]
fn 待核修复_跨年或同码改名不能推断上级() {
    let mut c = fresh();
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250131,1,8700.01,暂存项目,结转,60,\n20250131,1,4103,本年利润,结转,,60");
    let b=sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202412,8700,主营业务收入,0,0,0,0\n202412,8700.01,暂存项目,0,0,0,0\n202512,8700,主营业务收入,0,0,0,0\n202512,8700.01,不同名称,0,0,0,0");
    save(&mut c, vec![j, b]);
    assert_eq!(scalar(&c, "select count(*) from closing where amt<>0"), 0);
    assert_eq!(
        scalar(&c, "select count(*) from closing where why like '%待核%'"),
        1
    );
}

#[test]
fn 待核修复_同一余额日不随查询起月改变() {
    let mut c = fresh();
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,客户,借方,贷方\n20250103,1,1122,应收账款,丙,20,\n20250103,1,6001,主营业务收入,,,20\n20250204,2,1122,应收账款,丙,-20,\n20250204,2,6001,主营业务收入,,,-20");
    let b=sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202503,1122,应收账款,-10,0,0,-10");
    let h=sheet("辅助余额","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202503,1122,应收账款,乙,-10,0,0,-10");
    save(&mut c, vec![j, b, h]);
    for from in [202501, 202502, 202503] {
        let r = reports::run(&mut c, &json!({"from":from,"to":202503,"reclass":true})).unwrap();
        let d = r["detail"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["point"] == 202503)
            .unwrap();
        assert_eq!(d["include"], true, "起月 {from}");
        assert_eq!(d["amount"], "10.00");
    }
}

fn 查损益(t: &Value, k: &str) -> String {
    t["income"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x[0] == k)
        .and_then(|x| x[1].as_str())
        .unwrap_or("")
        .to_string()
}
fn 查指标(s: &crate::analysis::Suite, kind: usize, name: &str) -> Option<f64> {
    let sheet = &s.sheets[kind];
    let row = sheet.names.iter().position(|v| v == name)?;
    s.graph.0[sheet.rows[row][0]].value
}

#[test]
fn 防静默_不同月份账表互补() {
    let mut c = fresh();
    let b=sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,100,0,100\n202501,6001,主营业务收入,0,0,100,-100\n202502,1002,银行存款,100,60,0,160\n202502,6001,主营业务收入,-100,0,60,-160");
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250201,1,1002,银行存款,销售,60,\n20250201,1,6001,主营业务收入,销售,,60");
    save(&mut c, vec![b, j]);
    let a = json!({"from":202501,"to":202502,"batch":true});
    let r = reports::run(&mut c, &a).unwrap();
    assert_eq!(查损益(&r, "营业收入"), "160.00", "{}", r["warnings"]);
    assert_eq!(r["checks"][0][6], "0.00");
    let s = crate::analysis::Suite::build(&mut c, &a).unwrap();
    for k in [1, 2, 3, 5, 6, 8, 9] {
        assert_eq!(查指标(&s, k, "营业收入"), Some(160.));
    }
    assert!(s.sheets[7].note.contains("待核"));
}

#[test]
fn 防静默_只有结转后的余额表() {
    let mut c = fresh();
    let b=sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,100,40,60\n202501,6001,主营业务收入,0,100,100,0\n202501,6401,主营业务成本,0,40,40,0\n202501,4103,本年利润,0,40,100,-60");
    save(&mut c, vec![b]);
    let a = json!({"from":202501,"to":202501,"batch":true});
    let r = reports::run(&mut c, &a).unwrap();
    assert_eq!(查损益(&r, "净利润"), "", "{}", r["warnings"]);
    assert!(r["warnings"].to_string().contains("结转"));
    let s = crate::analysis::Suite::build(&mut c, &a).unwrap();
    assert!(s.sheets.iter().all(|x| x.note.contains("待核")));
    assert_eq!(查指标(&s, 9, "净利润"), None);
}

#[test]
fn 防静默_借贷差异对冲也提示() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,90,0,90\n202501,6001,主营业务收入,0,10,100,-90"),sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行存款,收款,90,\n20250101,1,6001,主营业务收入,销售,,90")]);
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    assert!(
        r["warnings"].to_string().contains("账表"),
        "{}",
        r["warnings"]
    );
}

#[test]
fn 防静默_上下级少一笔不被平衡掩盖() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,100,0,100\n202501,100201,银行甲,0,70,0,70\n202501,6001,主营业务收入,0,0,100,-100\n202501,600101,销售甲,0,0,70,-70")]);
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    assert!(
        r["warnings"].to_string().contains("下级"),
        "{}",
        r["warnings"]
    );
}

#[test]
fn 防静默_半年周转天数不因年化翻倍() {
    let mut c = fresh();
    let mut b = String::from("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额");
    for m in 1..=6 {
        b+=&format!("\n20250{m},1122,应收账款,100,50,50,100\n20250{m},6001,主营业务收入,{},0,50,{}\n20250{m},1002,银行存款,{},50,0,{}\n20250{m},4001,实收资本,-100,0,0,-100",50-50*m,-50*m,50*m-50,50*m);
    }
    save(&mut c, vec![sheet("余额", &b)]);
    for annual in [false, true] {
        let s = crate::analysis::Suite::build(
            &mut c,
            &json!({"from":202501,"to":202506,"annual":annual,"batch":true}),
        )
        .unwrap();
        assert_eq!(
            查指标(&s, 5, "应收账款周转率"),
            Some(if annual { 6. } else { 3. })
        );
        assert_eq!(查指标(&s, 5, "应收账款周转天数"), Some(365. / 6.));
    }
}

#[test]
fn 防静默_跨年不能相加年末数和比率() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,1002,银行存款,0,100,0,100\n202512,6001,主营业务收入,0,0,100,-100\n202601,1002,银行存款,100,200,0,300\n202601,6001,主营业务收入,0,0,200,-200\n202601,4104,利润分配,-100,0,0,-100")]);
    for p in [202512, 202601] {
        reports::run(&mut c,&json!({"from":p,"to":p,"save":true,"settings":{"forms":{"自定比例":"营业收入/净利润","期末资金":"货币资金"}}})).unwrap();
    }
    let s=crate::analysis::Suite::build(&mut c,&json!({"from":202512,"to":202601,"mode":"自定义期间","ranges":[[202512,202601]],"batch":true})).unwrap();
    assert_eq!(查指标(&s, 8, "自定比例"), Some(1.));
    assert_eq!(查指标(&s, 8, "期末资金"), Some(300.));
}

#[test]
fn 防静默_同一凭证本年利润带明细() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行存款,销售,100,\n20250101,1,6001,主营业务收入,销售,,100\n20250131,2,6001,主营业务收入,结转,100,\n20250131,2,410301,本年利润-经营利润,结转,,100"),sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,100,0,100\n202501,6001,主营业务收入,0,100,100,0\n202501,410301,本年利润-经营利润,0,0,100,-100")]);
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    assert_eq!(查损益(&r, "营业收入"), "100.00", "{}", r["warnings"]);
    assert_eq!(r["checks"][0][6], "0.00");
}

#[test]
fn 防静默_重分类缺失分户向报表和分析提示() {
    for n in [-20, 20] {
        let mut c = fresh();
        let b=sheet("余额",&format!("期间,科目编码,科目名称,启用辅助,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,是,{n},0,0,{n}\n202501,4001,实收资本,否,{},0,0,{}",-n,-n));
        save(&mut c, vec![b]);
        let a = json!({"from":202501,"to":202501,"reclass":true,"batch":true});
        let r = reports::run(&mut c, &a).unwrap();
        assert!(
            r["warnings"].to_string().contains("重分类"),
            "{}",
            r["warnings"]
        );
        let s = crate::analysis::Suite::build(&mut c, &a).unwrap();
        assert!(s.sheets[5].note.contains("待核"));
    }
}
#[test]
fn 防静默_项目有部分未挂不能冒充完整毛利() {
    let mut c = fresh();
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目\n20250110,1,1002,银行存款,收款,100,,\n20250110,1,6001,主营业务收入,销售,,100,甲\n20250111,2,6401,主营业务成本,成本,20,,甲\n20250111,2,6401,主营业务成本,成本,25,,\n20250111,2,1002,银行存款,付款,,45,");
    save(&mut c, vec![j]);
    let s = crate::analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1}))
        .unwrap();
    assert_eq!(查指标(&s, 0, "毛利"), Some(55.));
    assert!(
        s.options["notices"].to_string().contains("项目分摊不完整"),
        "{}",
        s.options["notices"]
    );
    assert_eq!(查指标(&s, 0, "项目：甲·毛利"), None);
}
#[test]
fn 防静默_账表同一月份不应多拿另一月的净额() {
    let mut c = fresh();
    let b=sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,60,0,60\n202501,6001,主营业务收入,0,0,60,-60\n202502,1002,银行存款,60,70,0,130\n202502,6001,主营业务收入,-60,0,70,-130");
    let j=sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行存款,销售,55,\n20250101,1,6001,主营业务收入,销售,,55");
    save(&mut c, vec![b, j]);
    let get = |c: &mut Connection, f, t| {
        查损益(
            &reports::run(c, &json!({"from":f,"to":t})).unwrap(),
            "营业收入",
        )
    };
    let a = get(&mut c, 202501, 202501);
    let b = get(&mut c, 202502, 202502);
    assert_eq!(
        reports::val(&get(&mut c, 202501, 202502)).unwrap(),
        reports::val(&a).unwrap() + reports::val(&b).unwrap()
    );
}
#[test]
fn 防静默_跨年科目同码变项不得合并为分母() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,1002,银行存款,0,100,0,100\n202512,6001,主营业务收入,0,0,100,-100\n202601,1002,银行存款,100,0,20,80\n202601,6001,管理费用,0,20,0,20\n202601,4104,利润分配,-100,0,0,-100")]);
    let s=crate::analysis::Suite::build(&mut c,&json!({"from":202512,"to":202601,"mode":"自定义期间","ranges":[[202512,202601]],"expenseBases":["科目:6001"],"kind":2})).unwrap();
    let t = &s.sheets[0];
    let i = t.names.iter().position(|x| x == "营业收入").unwrap();
    let col = t
        .headers
        .iter()
        .position(|h| h.ends_with("占科目:6001"))
        .unwrap();
    assert_eq!(s.graph.0[t.rows[i][col]].value, None);
    assert!(s.options["notices"].to_string().contains("6001"));
    assert!(crate::analysis::Suite::build(
        &mut c,
        &json!({"from":202601,"to":202601,"kind":0,"structureBase":"科目:6001"})
    )
    .is_err());
}

#[test]
fn 防静默_负余额不抵减集中度分母() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,20,0,0,20\n202501,4001,实收资本,-20,0,0,-20"),sheet("辅助余额","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲,70,0,0,70\n202501,1122,应收账款,乙,30,0,0,30\n202501,1122,应收账款,丙,-80,0,0,-80")]);
    let s = crate::analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":7}))
        .unwrap();
    let v = |i: usize, j: usize| s.graph.0[s.sheets[0].rows[i][j]].value;
    assert_eq!(v(0, 1), Some(0.7));
    assert_eq!(v(1, 2), Some(1.));
    assert_eq!(v(2, 0), Some(-80.));
    assert_eq!(v(2, 1), None);
    assert_eq!(v(2, 2), None);
    assert!(s.sheets[0].note.contains("正向"));
}

#[test]
fn 防静默_明确的供应商不混入客户排名() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1221,其他应收款,100,0,0,100\n202501,2241,其他应付款,-100,0,0,-100"),sheet("辅助余额","期间,科目编码,科目名称,客户,供应商,期初余额,借方发生额,贷方发生额,期末余额\n202501,1221,其他应收款,甲,,70,0,0,70\n202501,1221,其他应收款,,乙,30,0,0,30\n202501,2241,其他应付款,甲,,-10,0,0,-10\n202501,2241,其他应付款,,乙,-90,0,0,-90")]);
    for supplier in [false, true] {
        let s = crate::analysis::Suite::build(
            &mut c,
            &json!({"from":202501,"to":202501,"kind":7,"supplier":supplier}),
        )
        .unwrap();
        assert_eq!(s.sheets[0].names.len(), 1, "{:?}", s.sheets[0].names);
        assert_eq!(
            s.graph.0[s.sheets[0].rows[0][0]].value,
            Some(if supplier { 90. } else { 70. })
        );
    }
}
#[test]
fn 防静默_月间缺月不能输出完整报告() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行存款,0,60,0,60\n202501,6001,主营业务收入,0,0,60,-60\n202503,1002,银行存款,60,70,0,130\n202503,6001,主营业务收入,-60,0,70,-130")]);
    let a = json!({"from":202501,"to":202503,"kind":5});
    let r = reports::run(&mut c, &a).unwrap();
    assert!(
        r["warnings"].to_string().contains("202502"),
        "{}",
        r["warnings"]
    );
    let s = crate::analysis::Suite::build(&mut c, &a).unwrap();
    assert_eq!(查指标(&s, 0, "总资产周转天数"), None);
}

#[test]
fn 防静默_已核零发生参与均值和归零检测() {
    for (doc, total, expected) in [(true, 60, "0.00"), (false, 60, ""), (true, 90, "")] {
        let mut c = fresh();
        let mut j=String::from("日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行存款,费用,,15\n20250101,1,6403,税金及附加,费用,15,\n20250301,3,1002,银行存款,费用,,45\n20250301,3,6403,税金及附加,费用,45,");
        if doc {
            j += "\n20250201,2,1002,银行存款,销售,100,\n20250201,2,6001,主营业务收入,销售,,100";
        }
        let b=sheet("累计余额",&format!("期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202503,6403,税金及附加,0,{total},0,{total}\n202503,1002,银行存款,0,100,{total},{}\n202503,6001,主营业务收入,0,0,100,-100",100-total));
        let mut batch = Batch::new(&c, vec![sheet("序时账", &j), b]).unwrap();
        batch.cards[1].cumulative = true;
        batch.preview(&mut c).unwrap();
        batch.commit(&mut c, "更新").unwrap();
        let r = reports::run(&mut c, &json!({"from":202502,"to":202502})).unwrap();
        assert_eq!(查损益(&r, "税金及附加"), expected);
        if expected != "" {
            let t=crate::analysis::Suite::build(&mut c,&json!({"from":202501,"to":202503,"mode":"环比分析","kind":8,"alerts":true,"rules":[{"on":true,"groups":[{"items":[{"key":"归零"}]}]}]})).unwrap();
            let s = &t.sheets[0];
            let i = s.names.iter().position(|x| x == "税金及附加").unwrap();
            assert_eq!(t.graph.0[s.rows[i][s.headers.len() - 3]].value, Some(20.));
            assert!(s.hits.contains_key(&format!("{i}:1")));
        }
    }
}

#[test]
fn 三波_费用分层分母负数零合计及追加() {
    for (finance, total) in [(-20, 100), (-120, 0)] {
        let mut c = fresh();
        save(&mut c, vec![sheet("余额", &format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,660101,销售费用—运输,0,30,0,30\n202501,660102,销售费用—工资,0,60,0,60\n202501,6602,管理费用,0,30,0,30\n202501,6603,财务费用,0,{finance},0,{finance}\n202501,6001,主营业务收入,0,0,200,-200"))]);
        let s = crate::analysis::Suite::build(&mut c, &json!({"kind":2,"from":202501,"to":202501,"expenseBases":["科目:6001","营业收入","科目:6001"]})).unwrap();
        let t = &s.sheets[0];
        assert_eq!(t.names[0], "销售费用");
        assert!(!t.names.iter().any(|n| n.starts_with("研发费用")));
        assert_eq!(t.headers.len(), 4);
        assert!(t.headers[1].ends_with("内部结构占比"));
        assert!(t.headers[2].ends_with("占营业收入"));
        assert!(t.headers[3].ends_with("占科目:6001"));
        let get = |key, col: usize| {
            let row = t.names.iter().position(|n| n == key).unwrap();
            s.graph.0[t.rows[row][col]].value
        };
        assert_eq!(get("期间费用合计", 0), Some(total as f64));
        assert_eq!(get("销售费用", 1), (total != 0).then_some(0.9));
        assert_eq!(get("财务费用", 1), (total != 0).then_some(-0.2));
        assert_eq!(get("期间费用合计", 1), (total != 0).then_some(1.));
        assert!((get("销售费用 · 运输", 1).unwrap() - 1. / 3.).abs() < 1e-8);
        assert_eq!(get("销售费用", 2), Some(0.45));
        assert_eq!(get("销售费用", 3), Some(0.45));
    }
}
