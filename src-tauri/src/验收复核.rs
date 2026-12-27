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
        2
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
         INSERT INTO schema_version VALUES(1,5);",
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
