use super::*;
use serde_json::json;

#[test]
fn 波b07_从余额表补全的民非下级沿用限定性() {
    let mut c = fresh();
    save(&mut c, vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,3101,限定性净资产,0,0,100,-100\n202512,310101,专项,0,0,100,-100"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20251231,1,4101,捐赠收入/限定性,结转,100,\n20251231,1,310101,专项,结转,,100"),
    ]);
    assert_eq!(
        scalar(&c, "SELECT coalesce(sum(abs(amt)),0) FROM closing"),
        2_000_000
    );
}

#[test]
fn 波b07_旧版已扫描的误配重新打开应纠正() {
    let mut c = fresh();
    save(&mut c, vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20251231,1,501,主营业务收入,结转,100,\n20251231,1,321,本年收益/种植业,结转,,100")]);
    let file = PathBuf::from(c.path().unwrap());
    c.execute_batch(
        "UPDATE closing SET amt=1000000,why='权益与损益独立配平';
        UPDATE closing SET manual=1 WHERE id=(SELECT min(id) FROM closing);
        DELETE FROM config WHERE key='按权益根科目核对结转'",
    )
    .unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT amt FROM closing WHERE manual=0"), 0);
    assert_eq!(
        scalar(&c, "SELECT amt FROM closing WHERE manual=1"),
        1_000_000
    );
    assert_eq!(scalar(&c, "SELECT version FROM schema_version"), 7);
}

#[test]
fn 波b10_转义符原文与反斜杠可逆() {
    let mut c = fresh();
    let value = "路径\\甲\u{e000}1；乙\u{e000}0";
    save(&mut c, vec![sheet("序时账", &format!("日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n20250101,1,1122,应收账款,试验,100,,{value}\n20250101,1,6001,主营业务收入,试验,,100,"))]);
    let t = query(
        &c,
        &Query {
            dim_keys: vec!["客户".into()],
            dim_filters: vec![("@party".into(), value.into())],
            ..q("辅助明细")
        },
    )
    .unwrap();
    let row = &t.read(&c, 0, 1).unwrap()[0];
    assert_eq!(row[5], format!("客户:{value}"));
    assert_eq!(row[12], value);
    assert_eq!(row[23], value);
}

#[test]
fn 波b07_权益下级按所属制度配平且保留人工记录() {
    for (root, income, wrong) in [
        ("本年收益", "经营收入", "主营业务收入"),
        ("收益分配", "经营收入", "主营业务收入"),
        ("未分配收益", "经营收入", "主营业务收入"),
        ("本年利润", "主营业务收入", "经营收入"),
        ("限定性净资产", "捐赠收入/限定性", "捐赠收入/非限定性"),
        ("非限定性净资产", "捐赠收入/非限定性", "捐赠收入/限定性"),
    ] {
        let mut c = fresh();
        let j = sheet(
            "序时账",
            &format!(
                "日期,凭证号,科目编码,科目名称,摘要,借方,贷方
20251231,1,501,{wrong},结转,100,
20251231,1,321,{root}/种植业,结转,,100
20251231,2,502,{income},结转,100,
20251231,2,321,{root}/种植业,结转,,100"
            ),
        );
        save(&mut c, vec![j]);
        assert_eq!(
            scalar(
                &c,
                "SELECT sum(abs(amt)) FROM closing JOIN entries USING(id) WHERE no='1'"
            ),
            0,
            "{root}"
        );
        assert_eq!(
            scalar(
                &c,
                "SELECT sum(abs(amt)) FROM closing JOIN entries USING(id) WHERE no='2'"
            ),
            2_000_000,
            "{root}"
        );
        c.execute_batch("UPDATE closing SET manual=1,amt=123,why='人工'")
            .unwrap();
        closing::scan(&c, "1=1").unwrap();
        assert_eq!(
            scalar(
                &c,
                "SELECT count(*) FROM closing WHERE manual=1 AND amt=123 AND why='人工'"
            ),
            4
        );
    }
}

#[test]
fn 波b08_调整期覆盖随金额及调整内容变化重新待核() {
    let mut c = fresh();
    let balance = |n| {
        sheet("余额", &format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,1002,银行存款,0,{n},0,{n}"))
    };
    let adj = |p, n, memo| {
        sheet("序时账", &format!("期间,日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n{p},20251231,1,1002,银行存款,{memo},{n},\n{p},20251231,1,6001,主营业务收入,{memo},,{n}"))
    };
    let issue = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"调整期覆盖","auditStatus":"待处理"})).unwrap()
    };
    let ack = |c: &mut Connection| {
        let page = issue(c);
        assert_eq!(page["rows"].as_array().unwrap().len(), 1);
        db::audit::acknowledge(c, &json!({"items":page["rows"]}), false).unwrap();
    };
    save(&mut c, vec![balance(100), adj("202513", 20, "调整")]);
    ack(&mut c);
    save(&mut c, vec![balance(100), adj("202513", 20, "调整")]);
    assert_eq!(issue(&c)["rows"], json!([]));
    save(&mut c, vec![balance(900)]);
    ack(&mut c);
    save(&mut c, vec![adj("202513", 30, "调整")]);
    ack(&mut c);
    save(&mut c, vec![adj("202513", 30, "更正")]);
    ack(&mut c);
    save(&mut c, vec![adj("2025-A1", 10, "补录")]);
    ack(&mut c);
    c.execute_batch("UPDATE entries SET cover=-1 WHERE k='B'")
        .unwrap();
    db::audit::refresh(&c, &[202512].into()).unwrap();
    ack(&mut c);
}

#[test]
fn 波b09_自定义公式逐步截位与重算样本() {
    let mut c = fresh();
    save(&mut c, vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行存款,收款,1,\n20250101,1,6001,主营业务收入,销售,,1")]);
    let cases = [
        ("临界", "[营业收入]/10000.0001*1000000", "0.00"),
        ("常数有效位", "(900000000000.0001-900000000000)*100", "0.01"),
        ("超限引用源", "1000000000000", "1000000000000.00"),
        ("超限引用", "[超限引用源]-[超限引用源]+2", "2.00"),
        ("长金额", "1000000000000.0001", "1000000000000.0001"),
        (
            "超限常量",
            "(1000000000000.0001-1000000000000)*1000000",
            "100.00",
        ),
        (
            "中间超限",
            "900000000000+900000000000-900000000000-900000000000+1",
            "1.00",
        ),
        ("乘积超限", "100000*10000-999999999", "1.00"),
        ("负临界", "-[营业收入]/10000.0001*1000000", "0.00"),
        ("负截位", "-[营业收入]/3*3", "-0.9999"),
        ("负除数", "[营业收入]/(-3)*(-3)", "0.9999"),
        ("截位上界", "[营业收入]/9999.9999*1000000", "100.00"),
        ("连乘连除", "[营业收入]*7*3/2/3*2", "7.00"),
        ("逐步截位", "[营业收入]/3*3*10000", "9999.00"),
        ("小数加法", "0.1+0.2", "0.30"),
        ("小数乘法", "100*0.3", "30.00"),
        ("浮点尾差", "(0.3-0.2)*3*100", "30.00"),
    ];
    let forms = cases
        .iter()
        .map(|(key, text, _)| (*key, *text))
        .collect::<std::collections::BTreeMap<_, _>>();
    let r = reports::run(
        &mut c,
        &json!({"from":202501,"to":202501,"settings":{"forms":forms}}),
    )
    .unwrap();
    assert_eq!(查损益(&r, "营业收入"), "1.00");
    let file = path("xlsx");
    let tab = json!({"title":"利润表","headers":["项目","本期"],"rows":r["income"],"settings":r["settings"],"catalog":r["catalog"],"accounts":r["accounts"],"inputs":r["inputs"]});
    fs::write(&file, reports::workbook(&tab).unwrap()).unwrap();
    fs::write(file.with_extension("json"), r["income"].to_string()).unwrap();
    println!("临界重算文件 {}", file.display());
    for name in [
        "常数有效位",
        "超限引用源",
        "超限引用",
        "长金额",
        "超限常量",
        "中间超限",
        "乘积超限",
    ] {
        assert!(r["warnings"].to_string().contains(name), "{name}");
    }
    let rows = &read(&file).unwrap()[0].rows;
    for (key, _, expected) in cases {
        assert_eq!(查损益(&r, key), expected, "{key}");
        let row = rows.iter().find(|r| r[0] == key).unwrap();
        assert_eq!(
            row[1].parse::<f64>().unwrap(),
            expected.parse::<f64>().unwrap(),
            "{key}"
        );
    }
}

#[test]
fn 波b10_项目专栏保留分号且组合辅助照常拆分() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "序时账",
            "日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,辅助
20250101,1,6602,管理费用,试验,100,,一期；部门:研发,
20250101,1,6602,管理费用,试验,200,,一期；二期,
20250101,1,1002,银行存款,付款,,300,,客户:甲；部门:研发",
        )],
    );
    let by = |code: &str, key: &str, value: &str| Query {
        code: code.into(),
        dim_filters: vec![(key.into(), value.into())],
        ..q("辅助明细")
    };
    assert_eq!(query(&c, &by("6602", "部门", "研发")).unwrap().len(), 0);
    let children = db::balance::aux_children(&c, "6602", 202501, 202501, "项目").unwrap();
    assert_eq!(children["rows"][0]["name"], "一期；二期");
    assert_eq!(children["rows"][1]["name"], "一期；部门:研发");
    assert_eq!(children["rows"][1]["dr"], "100.00");
    for (key, val) in [("客户", "甲"), ("部门", "研发")] {
        assert_eq!(query(&c, &by("1002", key, val)).unwrap().cr, 3_000_000);
    }
    for (value, dr) in [("一期；部门:研发", 1_000_000), ("一期；二期", 2_000_000)] {
        let mut filter = by("6602", "项目", value);
        let t = query(&c, &filter).unwrap();
        assert_eq!((t.len(), t.dr), (1, dr));
        assert_eq!(t.read(&c, 0, 1).unwrap()[0][5], format!("项目:{value}"));
        let sel = exporter::Selection::new(&c, Arc::new(t), &[], "全部筛选结果").unwrap();
        let p = path("xlsx");
        fs::write(&p, sel.render(&c, false, |_| Ok(())).unwrap()).unwrap();
        assert_eq!(read(&p).unwrap()[0].rows[2][5], format!("项目:{value}"));
        filter.page = "辅助余额".into();
        let t = query(&c, &filter).unwrap();
        assert_eq!(t.rows[0][3], format!("项目:{value}"));
        let key = t.page(&c, 0).unwrap()["rows"][0]["auxiliary"].clone();
        let m = monthly::read(
            &c,
            &json!({"from":202501,"to":202501,"code":"6602","aux":key,"exactAux":true}),
        )
        .unwrap();
        assert_eq!(m[0][3], format!("项目:{value}"));
        assert_eq!(m[0][6], db::query::money(dr as i64));
    }
    let mut s = crate::workspace::Session::default();
    s.db = Some(c);
    let dir = s
        .act(
            "auxDirectory",
            json!({"q":{"page":"辅助明细","code":"6602"},"dim":"项目"}),
            &crate::workspace::Desk::default(),
        )
        .unwrap();
    assert_eq!(dir["dims"], json!(["项目"]));
    assert_eq!(dir["items"], json!(["一期；二期", "一期；部门:研发"]));
}

#[test]
fn 波b08_分户按本年本户核实且同额换凭证也失效() {
    let mut c = fresh();
    c.execute_batch(
        "INSERT INTO entries(k,p,firstp,rawp,cover,code,dims,opening,dr,cr,closing,v) VALUES
    ('H',202512,202512,'202512',0,'1122','客户:甲',1,2,3,0,''),
    ('J',202513,202513,'202513',0,'1122','客户:甲；项目:一期',NULL,20000,0,NULL,'1'),
    ('J',202599,202599,'2025-A1',0,'1122','客户:甲',NULL,0,10000,NULL,'2'),
    ('J',202513,202513,'202513',0,'1122','客户:乙',NULL,90000,0,NULL,'3'),
    ('J',202613,202613,'202613',0,'1122','客户:甲',NULL,90000,0,NULL,'4')",
    )
    .unwrap();
    let page = |c: &Connection| {
        db::audit::refresh(c, &[202512].into()).unwrap();
        db::query::audit_page(c, &json!({"auditItem":"调整期覆盖"})).unwrap()["rows"][0].clone()
    };
    let row = page(&c);
    assert_eq!(row["adjustDr"], 20000);
    assert_eq!(row["adjustCr"], 10000);
    assert_eq!(row["adjustments"], json!(["2025-A1", "202513"]));
    db::audit::acknowledge(&mut c, &json!({"items":[row]}), false).unwrap();
    c.execute_batch("UPDATE entries SET dr=30000 WHERE v='3'")
        .unwrap();
    assert_eq!(page(&c)["ackStatus"], "已核实");
    c.execute_batch("UPDATE entries SET v='换号' WHERE v='1'")
        .unwrap();
    assert_eq!(page(&c)["ackStatus"], "待核实");
}

fn 方向余额(dir: &str, amount: i64) -> Sheet {
    sheet("余额", &format!("期间,科目编码,科目名称,期初方向,期初金额,借方发生额,贷方发生额,期末方向,期末金额\n202601,2202,应付账款,{dir},{amount},0,0,{dir},{amount}"))
}

#[test]
fn 波a03_余额方向中英文大小写及平() {
    for dir in [
        "C", "H", "c", "h", "贷", "贷方", "D", "S", "d", "s", "借", "借方", "平", "0",
    ] {
        let mut c = fresh();
        let expected = match dir {
            "平" | "0" => 0i64,
            "C" | "H" | "c" | "h" | "贷" | "贷方" => -100,
            _ => 100,
        };
        save(&mut c, vec![方向余额(dir, expected.abs())]);
        let pair: (i64, i64) = c
            .query_row("SELECT opening,closing FROM entries WHERE k='B'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(pair, (expected * 10000, expected * 10000), "{dir}");
    }
}

#[test]
fn 波a03_序时账方向也识别小写() {
    let mut c = fresh();
    save(&mut c, vec![sheet("序时账", "日期,凭证号,科目编码,科目名称,方向,金额\n20260101,1,1002,银行存款,s,100\n20260101,1,2202,应付账款,h,100")]);
    let t = query(&c, &q("序时账")).unwrap();
    assert_eq!((t.dr, t.cr), (1000000, 1000000));
}

#[test]
fn 波a03_未知方向拦截导入() {
    let mut c = fresh();
    let mut b = Batch::new(&c, vec![方向余额("X", 100)]).unwrap();
    assert!(b.preview(&mut c).is_err());
    assert!(b.cards[0].error.contains("方向"));
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 0);
}

#[test]
fn 波a03_分列金额也不放过未知方向() {
    let mut c = fresh();
    let s = sheet("余额", "期间,科目编码,科目名称,期初方向,期初借方,期初贷方,期末借方,期末贷方\n202601,2202,应付账款,X,0,100,0,100");
    let mut b = Batch::new(&c, vec![s]).unwrap();
    assert!(b.preview(&mut c).is_err());
    assert!(b.cards[0].error.contains("方向"));
}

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
fn 复核_正常十二期被替换保留原表与实际差额() {
    let mut c = fresh();
    save(&mut c, vec![journal(202612, 100), bal(202612, 100)]);
    assert_eq!(query(&c, &q("余额")).unwrap().rows[0][9], "100.00");
    save(&mut c, vec![journal(202612, 80)]);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='B' AND cover=0"),
        4
    );
    assert_eq!(query(&c, &q("余额")).unwrap().rows[0][9], "100.00");
    assert_eq!(
        scalar(&c, "SELECT sum(dr) FROM entries WHERE k='J'"),
        800000
    );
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
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='B' AND included='[\"202613\"]'"
        ),
        4
    );
    assert_eq!(
        sets(
            &c,
            "SELECT result FROM issues WHERE item='跨年衔接' AND code='001'"
        )
        .unwrap()[0][0],
        "相符"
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
    assert_eq!(query(&c, &q("序时账")).unwrap().len(), 1);
    assert_eq!(scalar(&c, "SELECT cr FROM entries WHERE k='J'"), 100000);
    let mut j = journal(202602, 10);
    j.rows[1][12] = "未作废，已过账".into();
    save(&mut c, vec![j]);
    assert_eq!(query(&c, &q("序时账")).unwrap().len(), 3);
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='J' AND p=202602"),
        2
    );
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
    let trial = b.preview(&mut c).unwrap();
    assert_eq!(trial["direct"], false);
    assert_eq!(trial["totals"][0][2], "2");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='H'"), 2);
    let t = query(&c, &q("辅助余额")).unwrap();
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0][9], db::query::money(1_000_000));
    assert_eq!(t.row_meta[&t.row_ids[0]]["sourceLines"], json!([2, 3]));
    let id = scalar(
        &c,
        "SELECT rowid FROM issues WHERE item='辅助余额同维度多行' AND status='待核实'",
    );
    let data = db::audit::members(&c, &json!({"issueId":id})).unwrap();
    assert_eq!(data["members"][0][2], 2);
    assert_eq!(data["members"][1][2], 3);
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

fn 冲平样本(code: &str, second: &str) -> Connection {
    let mut c = fresh();
    let mut j = String::from("日期,凭证号,科目编码,科目名称,摘要,借方,贷方");
    for (m, name, fee, pay, total) in [("01", "中介机构费", 5, 8, 53), ("02", second, -5, -8, 27)]
    {
        j += &format!(
            "
2025{m}01,1,1002,银行存款,销售,100,
2025{m}01,1,6001,主营业务收入,销售,,100
2025{m}02,2,6401,主营业务成本,成本,40,
2025{m}02,2,{code},{name},费用,{fee},
2025{m}02,2,6602.19.01,职工薪酬,费用,{pay},
2025{m}02,2,1002,银行存款,付款,,{total}
2025{m}28,3,6001,主营业务收入,结转,100,
2025{m}28,3,4103,本年利润,结转,,100
2025{m}28,3,6401,主营业务成本,结转,,40
2025{m}28,3,{code},{name},结转,,{fee}
2025{m}28,3,6602.19.01,职工薪酬,结转,,{pay}
2025{m}28,3,4103,本年利润,结转,{total},"
        );
    }
    let b = sheet(
        "余额",
        "期间,科目编码,科目名称,期初余额,累计借方,累计贷方,期末余额
202512,6601,销售费用,0,0,0,0
202512,6602,管理费用,0,0,0,0
202512,6001,主营业务收入,0,200,200,0
202512,6401,主营业务成本,0,80,80,0
202512,1002,银行存款,0,200,80,120
202512,4103,本年利润,0,80,200,-120",
    );
    let mut batch = Batch::new(&c, vec![sheet("序时账", &j), b]).unwrap();
    batch.cards[1].cumulative = true;
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    c
}

#[test]
fn 零余额_两月红冲配平及报表分析() {
    for code in ["6601.09", "660109", "6601-09"] {
        let mut c = 冲平样本(code, "中介机构费");
        assert_eq!(
            scalar(
                &c,
                "SELECT count(*) FROM closing WHERE why='双向损益结转核对'"
            ),
            12,
            "{code}"
        );
        assert_eq!(
            scalar(&c, "SELECT count(*) FROM closing WHERE why='损益待核'"),
            0
        );
        let a = json!({"from":202501,"to":202502,"batch":true});
        let r = reports::run(&mut c, &a).unwrap();
        assert_eq!(查损益(&r, "营业收入"), "200.00");
        assert_eq!(查损益(&r, "营业成本"), "80.00");
        assert_eq!(r["accounts"][code]["item"], "销售费用");
        assert_eq!(r["accounts"]["6602.19.01"]["item"], "管理费用");
        let s = crate::analysis::Suite::build(&mut c, &a).unwrap();
        assert_eq!(查指标(&s, 1, "毛利"), Some(120.));
        for i in [1, 3] {
            assert_eq!(查指标(&s, i, "毛利率"), Some(0.6));
        }
    }
}

#[test]
fn 零余额_异名和非法前缀保持待核() {
    for (code, name) in [
        ("6601.09", "其他明细"),
        ("66015", "中介机构费"),
        ("66010", "中介机构费"),
        ("6601..09", "中介机构费"),
        ("66010.09", "中介机构费"),
        ("6601A9", "中介机构费"),
        ("6701.09", "中介机构费"),
    ] {
        let c = 冲平样本(code, name);
        assert!(
            scalar(&c, "SELECT count(*) FROM closing WHERE why='损益待核'") > 0,
            "{code}"
        );
        let names = db::balance::AccountNames::load(&c, 2025).unwrap();
        assert_eq!(names.full(&c, code, "中介机构费").unwrap(), None);
    }
}

#[test]
fn 零余额_补录异名须重新核对同年其他月() {
    let mut c = 冲平样本("6601.09", "中介机构费");
    let pending = "SELECT count(*) FROM closing WHERE why='损益待核'";
    assert_eq!(scalar(&c, pending), 0);
    for (name, conflict) in [("其他明细", true), ("中介机构费", false)] {
        let j = sheet(
            "序时账",
            &format!(
                "日期,凭证号,科目编码,科目名称,借方,贷方
20250301,1,6601.09,{name},1,
20250301,1,1002,银行存款,,1"
            ),
        );
        save(&mut c, vec![j]);
        assert_eq!(scalar(&c, pending) > 0, conflict);
    }
}

#[test]
fn 零余额_合法上级逐级拼接且冲突即拒绝() {
    let c = 冲平样本("6601.09", "中介机构费");
    c.execute_batch(
        "INSERT INTO entries(k,p,code,name) VALUES
        ('B',202501,'10','销售费用'),('J',202501,'100','项目'),
        ('B',202501,'6601.08','其他明细'),('B',202502,'6601.08','中介机构费'),
        ('J',202501,'6601.08','中介机构费'),
        ('B',202501,'6602.19','人员费用'),('B',202501,'6602.1','无关前缀'),
        ('J',202601,'6602.19.01','其他明细')",
    )
    .unwrap();
    let names = db::balance::AccountNames::load(&c, 2025).unwrap();
    assert_eq!(names.full(&c, "100", "项目").unwrap(), None);
    assert_eq!(names.full(&c, "6601.08", "中介机构费").unwrap(), None);
    let full = |label| {
        db::balance::AccountNames::load(&c, 2025)
            .unwrap()
            .full(&c, "6602.19.01", label)
            .unwrap()
    };
    assert_eq!(
        full("职工薪酬").as_deref(),
        Some("管理费用/人员费用/职工薪酬")
    );
    assert_eq!(full("其他明细"), None);
    c.execute_batch("INSERT INTO entries(k,p,code,name) VALUES('B',202502,'6602.19','其他费用')")
        .unwrap();
    assert_eq!(full("职工薪酬"), None);
    closing::scan(&c, "1=1").unwrap();
    assert!(scalar(&c, "SELECT count(*) FROM closing WHERE why='损益待核'") > 0);
}

#[test]
fn 零余额_旧账仅刷新一次并保护人工() {
    let c = 冲平样本("6601.09", "中介机构费");
    let file = PathBuf::from(c.path().unwrap());
    c.execute_batch("DELETE FROM config WHERE key='按序时账补齐零余额明细结转';
        UPDATE closing SET why='损益待核',amt=0;
        UPDATE closing SET manual=1,why='人工确认',amt=12345 WHERE id=(SELECT min(id) FROM closing)").unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(scalar(&c, "SELECT version FROM schema_version"), 7);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM closing WHERE why='双向损益结转核对'"
        ),
        11
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM closing WHERE manual=1 AND why='人工确认' AND amt=12345"
        ),
        1
    );
    c.execute_batch("UPDATE closing SET why='复开探针' WHERE manual=0")
        .unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM closing WHERE why='复开探针'"),
        11
    );
}

#[test]
fn 零余额_旧账只替换已存在的自动拆分() {
    let c = 冲平样本("6601.09", "中介机构费");
    let file = PathBuf::from(c.path().unwrap());
    c.execute_batch(
        "DELETE FROM config WHERE key='按序时账补齐零余额明细结转';
        UPDATE closing SET why='损益待核',amt=0;
        INSERT INTO allocation SELECT v,min(id),max(id),1,-1,'原拆分',p=202502
        FROM entries JOIN closing USING(id) GROUP BY v",
    )
    .unwrap();
    drop(c);
    let c = db::open(&file).unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM allocation WHERE manual=1 AND why='原拆分' AND a=1 AND b=-1"
        ),
        1
    );
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM allocation WHERE manual=0 AND why='原拆分'"
        ),
        0
    );
    assert!(scalar(&c, "SELECT count(*) FROM allocation WHERE manual=0") > 0);
}

#[test]
fn 零余额_标记写入失败回滚重扫() {
    let c = 冲平样本("6601.09", "中介机构费");
    let file = PathBuf::from(c.path().unwrap());
    c.execute_batch(
        "DELETE FROM config WHERE key='按序时账补齐零余额明细结转';
        UPDATE closing SET why='损益待核',amt=0;
        CREATE TRIGGER refuse BEFORE INSERT ON config WHEN NEW.key='按序时账补齐零余额明细结转'
        BEGIN SELECT RAISE(ABORT,'模拟写入失败'); END;",
    )
    .unwrap();
    drop(c);
    assert!(db::open(&file).is_err());
    let c = Connection::open(file).unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM closing WHERE why='损益待核'"),
        12
    );
    assert_eq!(db::setting(&c, "按序时账补齐零余额明细结转").unwrap(), "");
}

#[test]
#[ignore = "仅供指定临时目录中的未升级实账副本使用"]
fn 实账副本_重开消除待核并核对两年毛利() {
    let file = PathBuf::from(std::env::var_os("LEDGER_VERIFY_COPY").unwrap())
        .canonicalize()
        .unwrap();
    let temp = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Temp");
    assert!(file.starts_with(temp.canonicalize().unwrap()));
    let pending = "FROM closing JOIN entries USING(id) WHERE p/100=2025 AND why='损益待核'";
    let before =
        Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        scalar(&before, &format!("SELECT count(DISTINCT v) {pending}")),
        6
    );
    let rows = scalar(&before, &format!("SELECT count(*) {pending}"));
    drop(before);
    let mut c = db::open(&file).expect("副本打开失败");
    assert_eq!(scalar(&c, &format!("SELECT count(*) {pending}")), 0);
    assert_eq!(scalar(&c, "SELECT version FROM schema_version"), 7);
    println!("2025 年损益待核 6 张 {rows} 行 → 0 张 0 行");
    for year in [2025, 2026] {
        let a =
            json!({"from":year*100+1,"to":year*100+12,"first":year,"last":year,"readOnly":true});
        let r = reports::run(&mut c, &a).unwrap();
        let amount = |k| 查损益(&r, k).parse::<f64>().expect("利润表缺数");
        let revenue = amount("营业收入");
        let cost = amount("营业成本");
        let gross = revenue - cost;
        let margin = gross / revenue;
        assert!(margin.is_finite());
        for kind in [1, 3] {
            let mut args = a.clone();
            args["kind"] = json!(kind);
            let s = crate::analysis::Suite::build(&mut c, &args).unwrap();
            assert_eq!(s.periods.len(), 1);
            assert_eq!(s.periods[0].from, year * 100 + 1);
            let t = &s.sheets[0];
            let row = t.names.iter().position(|n| n == "毛利率").unwrap();
            let rate = &s.graph.0[t.rows[row][0]];
            assert!((rate.value.unwrap() - margin).abs() < 1e-10);
            assert!((s.graph.0[rate.deps[0]].value.unwrap() - gross).abs() < 0.01);
            if kind == 1 {
                assert!((查指标(&s, 0, "毛利").unwrap() - gross).abs() < 0.01);
            }
        }
        println!("{year} 年利润表收入成本、表 1 和表 3 毛利及毛利率一致");
        if year == 2025 {
            println!("2025 年毛利率 {:.6}%", margin * 100.);
        }
    }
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
    // 一月单侧差异不能靠二月的纯余额表补平，二月自身仍可用。
    assert_eq!(a, "");
    assert_eq!(b, "70.00");
    assert_eq!(get(&mut c, 202501, 202502), "");
    save(&mut c, vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行存款,销售,60,\n20250101,1,6001,主营业务收入,销售,,60")]);
    assert_eq!(get(&mut c, 202501, 202502), "130.00");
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

#[test]
fn 二轮06_下级变动使上级重新待核() {
    let mut c = fresh();
    let adj = |n, other| {
        sheet(
            "序时账",
            &format!(
                "期间,日期,凭证号,科目编码,科目名称,摘要,借方,贷方
202513,20251231,1,100201,分户,调整,{n},
202513,20251231,1,6001,主营业务收入,调整,,{n}
202513,20251231,2,10020,其他,调整,{other},
202513,20251231,2,6001,主营业务收入,调整,,{other}"
            ),
        )
    };
    let issue = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"调整期覆盖","auditStatus":"待处理"})).unwrap()
            ["rows"]
            .clone()
    };
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,1002,银行存款,0,100,0,100"),adj(20,1)]);
    let rows = issue(&c);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    db::audit::acknowledge(&mut c, &json!({"items":rows}), false).unwrap();
    save(&mut c, vec![adj(20, 2)]);
    assert_eq!(issue(&c), json!([]));
    save(&mut c, vec![adj(90, 2)]);
    assert_eq!(issue(&c).as_array().unwrap().len(), 1);
}

#[test]
fn 二轮08_旧账字面转义符保留且专栏依原表还原() {
    let mut c = fresh();
    let literal = "甲\u{e000}1";
    let j = |year| {
        sheet(
            "序时账",
            &format!(
                "日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称,辅助
{year}0101,1,1122,应收账款,测试,100,,{literal},
{year}0101,1,1122,应收账款,测试,200,,甲；项目:乙,
{year}0101,1,1122,应收账款,测试,300,,,客户:甲；项目:乙
{year}0101,1,6001,主营业务收入,测试,,600,,"
            ),
        )
    };
    save(&mut c, vec![j(2025)]);
    let file = PathBuf::from(c.path().unwrap());
    c.execute_batch("DELETE FROM config WHERE key='辅助维度转义迁移';
        UPDATE entries SET dims=replace(replace(dims,char(57344)||'1','；'),char(57344)||'0',char(57344));").unwrap();
    drop(c);
    let mut c = db::open(&file).unwrap();
    save(&mut c, vec![j(2026)]);
    drop(c);
    let c = db::open(&file).unwrap();
    for (key, value, n) in [
        ("客户:甲\u{e000}01", literal, 100),
        ("客户:甲\u{e000}1项目:乙", "甲；项目:乙", 200),
        ("客户:甲；项目:乙", "甲", 300),
    ] {
        let t = query(
            &c,
            &Query {
                exact_aux: true,
                aux: key.into(),
                dim_keys: vec!["客户".into()],
                ..q("辅助明细")
            },
        )
        .unwrap();
        assert_eq!((t.len(), t.dr), (2, n * 20000));
        for row in t.read(&c, 0, 2).unwrap() {
            assert_eq!(row[23], value);
        }
    }
    let mut s = crate::workspace::Session::default();
    s.db = Some(c);
    let dir = s
        .act(
            "auxDirectory",
            json!({"q":{"page":"辅助明细","code":"1122","from":202501,"to":202501},"dim":"客户"}),
            &crate::workspace::Desk::default(),
        )
        .unwrap();
    assert!(dir["items"].as_array().unwrap().contains(&json!(literal)));
}

#[test]
fn 二轮09_重分类联查同文专栏和组合() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,0,0,300,-300"),
        sheet("辅助余额","期间,科目编码,科目名称,客户名称,辅助,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲；项目:乙,,0,0,100,-100\n202501,1122,应收账款,,客户:甲；项目:乙,0,0,200,-200"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称,辅助\n20250101,1,1122,应收账款,收款,,100,甲；项目:乙,\n20250101,1,1122,应收账款,收款,,200,,客户:甲；项目:乙\n20250101,1,1002,银行存款,收款,300,,,")
    ]);
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501,"reclass":true})).unwrap();
    for (amount, key, n) in [
        ("100.00", "客户:甲\u{e000}1项目:乙", 100),
        ("200.00", "客户:甲；项目:乙", 200),
    ] {
        let row = r["detail"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["available"] == amount)
            .unwrap();
        assert_eq!(row["auxKey"], key);
        let t = query(
            &c,
            &Query {
                aux: row["auxKey"].as_str().unwrap().into(),
                exact_aux: true,
                ..q("辅助明细")
            },
        )
        .unwrap();
        assert_eq!((t.len(), t.cr), (1, n * 10000));
    }
}

#[test]
fn 二轮10_同文项目分列并能独立下钻() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "序时账",
            "日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,项目名称
20250101,1,6001,主营业务收入,销售,,100,项目:一期；项目#2:二期,
20250101,1,6001,主营业务收入,销售,,200,一期,二期
20250101,1,1002,银行存款,销售,300,,,",
        )],
    );
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1})).unwrap();
    let t = &s.sheets[0];
    let mut amounts = vec![];
    for (i, name) in t
        .names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.starts_with("项目：") && n.ends_with("·收入"))
    {
        let node = &s.graph.0[t.rows[i][0]];
        let n = node.value.unwrap() as i64;
        assert!([100, 200].contains(&n), "{name} {n}");
        let filters = node.sources[0]["dimFilters"].clone();
        let rows = query(
            &c,
            &Query {
                dim_filters: serde_json::from_value(filters).unwrap(),
                ..q("辅助明细")
            },
        )
        .unwrap();
        assert_eq!(rows.cr, n as i128 * 10000, "{name}");
        amounts.push(n);
    }
    amounts.sort();
    assert_eq!(amounts, [100, 200]);
}

fn 二轮结转(有明细: bool) -> Connection {
    let mut c = fresh();
    let child = if 有明细 {
        "\n202501,4103.01,总部,0,100,0,100"
    } else {
        ""
    };
    save(&mut c,vec![
        sheet("余额",&format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,4103,本年利润,0,100,0,100\n202501,6602,管理费用,0,0,100,-100{child}")),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250131,1,4103.01,总部,结转,100,\n20250131,1,6602.09,中介机构费,结转,,100")
    ]);
    c
}

#[test]
fn 二轮11_权益明细仅有凭证() {
    let c = 二轮结转(false);
    assert_eq!(
        scalar(&c, "SELECT coalesce(sum(abs(amt)),0) FROM closing"),
        2000000
    );
}

#[test]
fn 二轮11_只更新余额表后撤销自动结转保留人工() {
    let mut c = 二轮结转(true);
    assert_eq!(
        scalar(&c, "SELECT coalesce(sum(abs(amt)),0) FROM closing"),
        2000000
    );
    c.execute_batch("UPDATE closing SET manual=1,amt=123,why='人工' WHERE id=(SELECT id FROM entries WHERE k='J' AND code='4103.01')").unwrap();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,4103,其他应收款,0,100,0,100\n202501,6602,管理费用,0,0,100,-100")]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM closing WHERE manual=1 AND amt=123 AND why='人工'"
        ),
        1
    );
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM closing WHERE manual=0 AND amt<>0"),
        0
    );
}

#[test]
fn 二轮12_多年度比较沿用主口径起点() {
    let mut c = fresh();
    save(&mut c,vec![sheet("累计余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202509,6001,主营业务收入,0,0,300,-300\n202601,6001,主营业务收入,0,0,20,-20")]);
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price)
        VALUES('B',202509,'202509',202509,0,'6001','主营业务收入','',-2600000,0,400000,-3000000,1,1,'','','')").unwrap();
    let r = reports::run(&mut c, &json!({"from":202501,"to":202509})).unwrap();
    assert_eq!(查损益(&r, "营业收入"), "300.00");
    let s = analysis::Suite::build(
        &mut c,
        &json!({"mode":"多年度比较","first":2025,"last":2026,"kind":1}),
    )
    .unwrap();
    let p = &s.periods[0];
    assert_eq!((p.from, p.to), (202501, 202509));
    assert!(p.ok && s.periods[1].prior.is_none());
    assert_eq!((s.periods[1].from, s.periods[1].to), (202601, 202601));
    assert_eq!(s.graph.0[s.sheets[0].rows[0][0]].value, Some(300.));
}

#[test]
fn 二轮无序时账_重开不再写入() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,4103,本年利润,0,100,0,100")]);
    let path = PathBuf::from(c.path().unwrap());
    c.execute_batch(
        "DELETE FROM config WHERE key IN ('按序时账补齐零余额明细结转','按权益根科目核对结转')",
    )
    .unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    c.execute_batch("CREATE TRIGGER repeat_write BEFORE INSERT ON config WHEN NEW.key IN ('按序时账补齐零余额明细结转','按权益根科目核对结转') BEGIN SELECT RAISE(ABORT,'重复刷新');END;").unwrap();
    drop(c);
    let mut c = db::open(&path).unwrap();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250131,1,4103,本年利润,结转,100,\n20250131,1,6602,管理费用,结转,,100")]);
    assert_eq!(scalar(&c, "SELECT sum(abs(amt)) FROM closing"), 2000000);
}

#[test]
fn 二轮08_无原表不猜分号且保留勾选和字面值() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n20250101,1,1122,应收账款,测试,100,,甲\n20250101,1,6001,主营业务收入,销售,,100,")]);
    c.execute_batch("DELETE FROM config WHERE key='辅助维度转义迁移';
        UPDATE sources SET raw=NULL;
        UPDATE entries SET dims='客户:甲'||char(57344)||'1；项目:乙',main='甲'||char(57344)||'1',party='甲'||char(57344)||'1' WHERE id=1").unwrap();
    db::audit::mark(&mut c, "分录", "1").unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    let key = "客户:甲\u{e000}01；项目:乙";
    let t = query(
        &c,
        &Query {
            aux: key.into(),
            exact_aux: true,
            ..q("辅助明细")
        },
    )
    .unwrap();
    assert_eq!(t.len(), 1);
    let row = &t.read(&c, 0, 1).unwrap()[0];
    assert_eq!(row[5], "客户:甲\u{e000}1；项目:乙");
    assert_eq!(row[11..13], ["甲\u{e000}1", "甲\u{e000}1"]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE party='甲'||char(57344)||'01'"
        ),
        1
    );
    assert_eq!(
        db::audit::signature(&c, "分录", "1").unwrap().unwrap(),
        c.query_row("SELECT summary FROM marks", [], |r| r.get::<_, String>(0))
            .unwrap()
    );
}

#[test]
fn 三轮07_旧账迁移保留重复核实且真变动失效() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n20250101,1,1122,应收账款,收,100,,甲\n20250101,1,1122,应收账款,收,100,,甲\n20250101,1,6001,主营业务收入,收,,200,")]);
    c.execute_batch(
        "DELETE FROM config WHERE key='辅助维度转义迁移';
        UPDATE entries SET dims='客户:甲'||char(57344)||'1' WHERE code='1122'",
    )
    .unwrap();
    db::audit::refresh(&c, &[202501].into()).unwrap();
    let issue = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"疑似重复"})).unwrap()["rows"][0].clone()
    };
    let note = "已核对原始凭证，保留两条";
    let item = issue(&c);
    db::audit::acknowledge(&mut c, &json!({"items":[item],"note":note}), false).unwrap();
    let before = issue(&c);
    assert!(!before["ackAt"].as_str().unwrap().is_empty());
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE dims='客户:甲'||char(57344)||'01'"
        ),
        2
    );
    let after = issue(&c);
    assert_eq!(after["acked"], true);
    assert_eq!(after["ackNote"], note);
    assert_eq!(after["ackAt"], before["ackAt"]);
    c.execute_batch("UPDATE entries SET dims='客户:乙' WHERE code='1122'")
        .unwrap();
    db::audit::refresh(&c, &[202501].into()).unwrap();
    assert_eq!(issue(&c)["acked"], false);
}

#[test]
fn 三轮08_原文出现在客户名称照常迁移() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    let j = |y| {
        sheet("序时账",&format!("日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n{y}0101,1,1122,应收账款,销售,100,,太原文化；项目:乙\n{y}0101,1,6001,主营业务收入,销售,,100,"))
    };
    save(&mut c, vec![j(2025)]);
    c.execute_batch(
        "DELETE FROM config WHERE key='辅助维度转义迁移';
        UPDATE entries SET dims=replace(dims,char(57344)||'1','；')",
    )
    .unwrap();
    drop(c);
    let mut c = db::open(&path).unwrap();
    save(&mut c, vec![j(2026)]);
    let t = query(
        &c,
        &Query {
            aux: "客户:太原文化\u{e000}1项目:乙".into(),
            exact_aux: true,
            ..q("辅助明细")
        },
    )
    .unwrap();
    assert_eq!((t.len(), t.dr), (2, 2000000));
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM issues WHERE item='辅助待核'"),
        0
    );
}

#[test]
fn 三轮06_农集三位编码下级结转() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,311,本年收益,0,0,100,-100\n202512,31101,种植业,0,0,100,-100\n202512,501,经营收入,0,100,100,0"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20251231,1,102,银行存款,收,100,\n20251231,1,501,经营收入,收,,100\n20251231,2,501,经营收入,结转,100,\n20251231,2,31101,种植业,结转,,100")
    ]);
    let r = reports::run(
        &mut c,
        &json!({"from":202512,"to":202512,"version":"农村集体经济组织"}),
    )
    .unwrap();
    assert_eq!(查损益(&r, "经营收入"), "100.00");
    assert_eq!(scalar(&c, "SELECT sum(abs(amt)) FROM closing"), 2000000);
}

#[test]
fn 三轮06_农集下级调整使上级重新待核() {
    let mut c = fresh();
    let j = |n| {
        sheet("序时账",&format!("期间,日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n202513,20251231,1,31101,种植业,调整,{n},\n202513,20251231,1,102,银行存款,调整,,{n}"))
    };
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,311,本年收益,0,100,0,100"),j(20)]);
    let issues = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"调整期覆盖","auditStatus":"待处理"})).unwrap()
            ["rows"]
            .clone()
    };
    let rows = issues(&c);
    db::audit::acknowledge(&mut c, &json!({"items":rows}), false).unwrap();
    assert_eq!(issues(&c), json!([]));
    save(&mut c, vec![j(90)]);
    assert_eq!(issues(&c).as_array().unwrap().len(), 1);
    assert_eq!(scalar(&c,"SELECT json_extract(evidence,'$.adjustDr') FROM issues WHERE code='311' AND item='调整期覆盖'"),900000);
}

#[test]
fn 五轮02_七版首开升级旧调整指纹重导仍失效() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    let balance = |n| {
        sheet("余额",&format!("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,1002,银行存款,0,{n},0,{n}"))
    };
    save(&mut c,vec![balance(100),sheet("序时账","期间,日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n202513,20251231,1,1002,银行存款,调整,20,\n202513,20251231,1,6001,主营业务收入,调整,,20")]);
    // 1eae2e7 的原始证据与固定字段数组，旧版调整事项没有关联分录 id。
    c.execute_batch("DELETE FROM config WHERE key='按统一层级复核体检';
        UPDATE issues SET evidence=json_object('from',202512,'object','','kind','B') WHERE item='调整期覆盖';
        WITH parts AS (SELECT group_key,json_array(item,status,coalesce(raw_period,rawp),code,v,result,row_count,dr_delta,cr_delta,
          json_extract(evidence,'$.from','$.cover','$.included','$.adj','$.kind',
          '$.bookAmount','$.refAmount','$.bookDr','$.bookCr','$.refDr','$.refCr',
          '$.delta','$.prior','$.current','$.memberCount','$.verifiedOpening'),
          json_extract(evidence,'$.object'),NULL,NULL,NULL,NULL,NULL,NULL) part FROM issues WHERE item='调整期覆盖')
        INSERT OR REPLACE INTO config(key,value) SELECT '体检已核实',json_object(group_key,json_object(
          'fingerprint',json_group_array(part ORDER BY part)||'','note','已核对原表，含第13期','at','2025-12-31 18:22:33'),
          '无法对应',json_object('fingerprint','过期','note','保留原备注','at','2025-12-31 17:00:00')) FROM parts").unwrap();
    let original = db::setting(&c, "体检已核实").unwrap();
    let issue = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"调整期覆盖"})).unwrap()["rows"][0].clone()
    };
    drop(c);
    let mut c = db::open(&path).unwrap();
    let after = issue(&c);
    assert_eq!(after["ackStatus"], "已核实");
    assert_eq!(after["ackNote"], "已核对原表，含第13期");
    assert_eq!(after["ackAt"], "2025-12-31 18:22:33");
    assert!(after["fingerprint"].as_str().unwrap().contains("adjustDr"));
    assert_eq!(db::setting(&c, "层级复核前体检已核实").unwrap(), original);
    save(&mut c, vec![balance(120)]);
    assert_eq!(issue(&c)["ackStatus"], "待核实");
    assert_eq!(db::setting(&c, "层级复核前体检已核实").unwrap(), original);
}

#[test]
fn 五轮03_费用化改资本化须提示历史研发费用待核() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,7100,研发支出,0,100,0,100\n202501,710001,费用化支出,0,100,0,100\n202501,71000101,材料费,0,100,0,100\n202502,7100,研发支出,100,200,0,300\n202502,710001,资本化支出,100,200,0,300\n202502,71000101,材料费,100,200,0,300"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,71000101,材料费,支,100,\n20250101,1,1002,银行存款,支,,100\n20250201,2,71000101,材料费,支,200,\n20250201,2,1002,银行存款,支,,200")
    ]);
    let run = |c: &mut Connection, to| {
        reports::run(c, &json!({"from":202501,"to":to,"readOnly":true})).unwrap()
    };
    assert_eq!(查损益(&run(&mut c, 202501), "研发费用"), "100.00");
    let r = run(&mut c, 202502);
    assert_eq!(r["incomePending"], true);
    assert!(r["pending"].as_array().unwrap().iter().any(
        |x| x["code"] == "71000101" && x["reason"].as_str().is_some_and(|s| s.contains("用途"))
    ));
    assert!(r["missingIncome"]
        .as_array()
        .unwrap()
        .contains(&json!("研发费用")));
}

#[test]
fn 五轮06_补齐项目反序仍按同组计算毛利并精确钻取() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,项目名称\n20250101,1,6001,主营业务收入,销售,,100,一期,二期\n20250101,1,1002,银行存款,销售,100,,,\n20250101,2,6001,主营业务收入,销售,,200,一期,二期\n20250101,2,1002,银行存款,销售,200,,,\n20250101,3,6401,主营业务成本,成本,150,,一期,二期\n20250101,3,1002,银行存款,成本,,150,,"),
        sheet("辅助明细","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,项目名称\n20250101,1,6001,主营业务收入,销售,,100,,二期")
    ]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='A' AND link IS NOT NULL AND dims='项目#2:二期'"
        ),
        1
    );
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1})).unwrap();
    let t = &s.sheets[0];
    assert_eq!(
        t.names.iter().filter(|n| n.starts_with("项目：")).count(),
        4
    );
    for (label, value) in [
        ("收入", 300.),
        ("成本", 150.),
        ("毛利", 150.),
        ("毛利率", 0.5),
    ] {
        let i = t
            .names
            .iter()
            .position(|n| n == &format!("项目：项目:一期；项目#2:二期·{label}"))
            .unwrap();
        let node = &s.graph.0[t.rows[i][0]];
        assert_eq!(node.value, Some(value));
        if matches!(label, "收入" | "成本") {
            let mut args = node.sources[0].clone();
            args["page"] = json!("辅助明细");
            let detail = query(&c, &serde_json::from_value(args).unwrap()).unwrap();
            assert_eq!(
                (detail.len(), detail.dr, detail.cr),
                if label == "收入" {
                    (2, 0, 3000000)
                } else {
                    (1, 1500000, 0)
                }
            );
        }
    }
}

#[test]
fn 五轮07_导入试算及覆盖预览排除核平分类小计() {
    let mut c = fresh();
    let sample = || {
        vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,10,上级,0,100,0,100\n202501,101,现金,0,60,0,60\n202501,102,银行存款,0,40,0,40\n202501,201,应付款,0,0,100,-100")]
    };
    save(&mut c, sample());
    let b = preview(&mut c, sample());
    for k in ["totals", "overlap"] {
        assert_eq!(
            &b.summary[k][0].as_array().unwrap()[2..6],
            ["4", "100.0000", "100.0000", "0.0000"]
        );
    }
}

#[test]
fn 四轮02_旧七版无辅助首开刷新体检保留人工记录() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1002,银行,0,100,0,100\n202501,10020,独立,0,60,0,60\n202501,4001,资本,0,0,160,-160"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,1002,银行,收,50,\n20250101,1,1002,银行,收,50,\n20250101,1,10020,独立,收,60,\n20250101,1,4001,资本,收,,160")
    ]);
    let issue = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"疑似重复"})).unwrap()["rows"][0].clone()
    };
    let item = issue(&c);
    db::audit::acknowledge(&mut c, &json!({"items":[item],"note":"已逐笔核实"}), false).unwrap();
    let before = issue(&c);
    c.execute_batch("DELETE FROM config WHERE key='按统一层级复核体检';
        UPDATE issues SET result='差额 -100.0000',status='有差异',evidence=json_set(evidence,'$.bookAmount',600000) WHERE item='余额表发生平衡'").unwrap();
    assert_eq!(scalar(&c, "SELECT changes()"), 1);
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='余额表发生平衡' AND status='已相符' AND json_extract(evidence,'$.bookAmount')=1600000 AND json_extract(evidence,'$.refAmount')=1600000"),1);
    let after = issue(&c);
    assert_eq!(after["acked"], true);
    assert_eq!(after["ackNote"], "已逐笔核实");
    assert_eq!(after["ackAt"], before["ackAt"]);
    drop(c);
    assert_eq!(db::open(&path).unwrap().total_changes(), 0);
}

#[test]
fn 四轮02_空账不写入且体检刷新打标失败可回滚() {
    let c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    c.execute_batch("DELETE FROM config WHERE key='按统一层级复核体检'")
        .unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(c.total_changes(), 0);
    c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,dr,cr) VALUES('B',202501,'202501',202501,202501,'1002',1000000,0);
        CREATE TRIGGER refuse BEFORE INSERT ON config WHEN NEW.key='按统一层级复核体检'
        BEGIN SELECT RAISE(ABORT,'模拟写入失败'); END;").unwrap();
    drop(c);
    assert!(db::open(&path).unwrap_err().contains("模拟写入失败"));
    let c = Connection::open(path).unwrap();
    assert_eq!(scalar(&c, "SELECT count(*) FROM issues"), 0);
    assert_eq!(db::setting(&c, "按统一层级复核体检").unwrap(), "");
}

#[test]
fn 四轮03_历史分类小计不能造成假差异或遮住真差异() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,10,上级,0,100,0,100\n202501,101,现金,0,60,0,60\n202501,102,银行存款,0,40,0,40\n202501,201,应付款,0,0,100,-100")]);
    for (credit, status) in [(100, "已相符"), (200, "有差异")] {
        c.execute(
            "UPDATE entries SET cr=?1,closing=-?1 WHERE code='201'",
            [credit * 10000],
        )
        .unwrap();
        db::audit::refresh(&c, &[202501].into()).unwrap();
        let totals = query(&c, &q("余额")).unwrap().info()["fullTotals"].clone();
        assert_eq!(totals["dr"], "100.00");
        for item in ["余额表发生平衡", "余额表期末平衡"] {
            let row = sets(&c,&format!("SELECT status,json_extract(evidence,'$.bookAmount'),json_extract(evidence,'$.refAmount') FROM issues WHERE item='{item}'")).unwrap();
            assert_eq!(
                row[0],
                [
                    status.to_owned(),
                    "1000000".into(),
                    (credit * 10000).to_string()
                ]
            );
        }
    }
}

#[test]
fn 四轮05_上级改名末级不变按当月全名列报() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,6999,销售费用,0,100,0,100\n202501,699901,办公费,0,100,0,100\n202502,6999,管理费用,100,200,0,300\n202502,699901,办公费,100,200,0,300"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,699901,办公费,支,100,\n20250101,1,1002,银行存款,支,,100\n20250201,2,699901,办公费,支,200,\n20250201,2,1002,银行存款,支,,200")
    ]);
    let a = json!({"from":202501,"to":202502,"readOnly":true});
    let r = reports::run(&mut c, &a).unwrap();
    assert_eq!(查损益(&r, "销售费用"), "100.00");
    assert_eq!(查损益(&r, "管理费用"), "200.00");
    c.execute_batch(
        "INSERT INTO entries(k,p,rawp,firstp,cover,code,name,opening,dr,cr,closing,src,line)
        VALUES('J',202501,'202501',202501,202501,'6999','管理费用',0,0,0,0,1,9)",
    )
    .unwrap();
    assert_eq!(reports::run(&mut c, &a).unwrap()["incomePending"], true);
    c.execute_batch(
        "UPDATE entries SET firstp=202501,opening=0,dr=3000000 WHERE k='B' AND p=202502;
        DELETE FROM entries WHERE k='J'; DELETE FROM flows",
    )
    .unwrap();
    assert_eq!(reports::run(&mut c, &a).unwrap()["incomePending"], true);
}

#[test]
fn 四轮07_独立辅助补齐项目后分组与钻取一致() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,项目名称\n20250101,1,6001,主营业务收入,销售,,100,一期,\n20250101,1,1002,银行存款,销售,100,,,\n20250101,2,6001,主营业务收入,销售,,200,一期,二期\n20250101,2,1002,银行存款,销售,200,,,"),
        sheet("辅助明细","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,项目名称\n20250101,1,6001,主营业务收入,销售,,100,一期,二期")
    ]);
    assert_eq!(scalar(&c,"SELECT count(*) FROM entries WHERE k='A' AND link IS NOT NULL AND dims='项目:一期；项目#2:二期'"),1);
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1})).unwrap();
    let t = &s.sheets[0];
    let mut amounts = vec![];
    for (i, name) in t
        .names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.starts_with("项目：") && n.ends_with("·收入"))
    {
        let node = &s.graph.0[t.rows[i][0]];
        let n = node.value.unwrap() as i128;
        assert_eq!(三轮联查(&c, &node.sources[0]), (2, n * 10000), "{name}");
        assert!(name.contains("二期"));
        amounts.push(n);
    }
    assert_eq!(amounts, [300]);
    c.execute_batch("INSERT INTO entries(k,p,rawp,day,v,code,name,dr,cr,dims,src,line)
        VALUES('A',202501,'202501','2025-01-01','无主账','6001','主营业务收入',0,900000,'项目:孤立',1,9)").unwrap();
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1})).unwrap();
    assert!(!s.sheets[0].names.iter().any(|n| n.contains("孤立")));
}

#[test]
fn 四轮07_同项目结转行不混入经营发生联查() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称\n20250101,1,6001,主营业务收入,销售,,100,一期\n20250101,1,1002,银行存款,销售,100,,\n20250131,2,6001,主营业务收入,结转,100,,一期\n20250131,2,4103,本年利润,结转,,100,")]);
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1})).unwrap();
    let t = &s.sheets[0];
    let i = t.names.iter().position(|n| n == "项目：一期·收入").unwrap();
    let node = &s.graph.0[t.rows[i][0]];
    assert_eq!(node.value, Some(100.));
    let source = &node.sources[0];
    let mut args = source.clone();
    args["page"] = json!("辅助明细");
    args["exactCode"] = json!(true);
    let detail = query(&c, &serde_json::from_value(args).unwrap()).unwrap();
    assert_eq!((detail.len(), detail.dr, detail.cr), (1, 0, 1000000));
}

#[test]
fn 三轮04_同码跨月改名分别列报() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,6999,销售费用,0,100,0,100\n202502,6999,管理费用,100,200,0,300"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方\n20250101,1,6999,销售费用,支,100,\n20250101,1,1002,银行存款,支,,100\n20250201,2,6999,管理费用,支,200,\n20250201,2,1002,银行存款,支,,200")
    ]);
    let a = json!({"from":202501,"to":202502,"readOnly":true});
    let r = reports::run(&mut c, &a).unwrap();
    assert_eq!(查损益(&r, "销售费用"), "100.00");
    assert_eq!(查损益(&r, "管理费用"), "200.00");
    assert_eq!(查损益(&r, "净利润"), "-300.00");
    c.execute_batch("UPDATE entries SET name='销售费用' WHERE k='J' AND code='6999' AND p=202502")
        .unwrap();
    let r = reports::run(&mut c, &a).unwrap();
    assert!(r["incomePending"] == true && 查损益(&r, "管理费用") != "300.00");
}

#[test]
fn 三轮04_跨月改名只剩累计数不能硬拆() {
    let mut c = fresh();
    save(&mut c,vec![sheet("累计余额","期间,科目编码,科目名称,年初余额,累计借方,累计贷方,期末余额\n202501,6999,销售费用,0,0,0,0\n202503,6999,管理费用,0,300,0,300")]);
    let r = reports::run(&mut c, &json!({"from":202501,"to":202503})).unwrap();
    assert!(r["incomePending"] == true && 查损益(&r, "管理费用") != "300.00");
}

fn 三轮联查(c: &Connection, source: &Value) -> (usize, i128) {
    let t = query(
        c,
        &Query {
            aux: source["auxKey"].as_str().unwrap_or_default().into(),
            aux_keys: serde_json::from_value(source["auxKeys"].clone()).unwrap_or_default(),
            business_only: source["businessOnly"] == true,
            exact_aux: source["exactAux"] == true,
            dim_filters: serde_json::from_value(source["dimFilters"].clone()).unwrap_or_default(),
            code: source["code"].as_str().unwrap_or_default().into(),
            ..q("辅助明细")
        },
    )
    .unwrap();
    (t.len(), t.cr)
}

#[test]
fn 三轮05_客户汇总下钻包含两项目且不串甲乙() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,0,0,350,-350"),
        sheet("辅助余额","期间,科目编码,科目名称,客户名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲,0,0,300,-300\n202501,1122,应收账款,甲乙,0,0,50,-50"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称,项目名称\n20250101,1,1122,应收账款,收,,100,甲,A\n20250101,1,1122,应收账款,收,,200,甲,B\n20250101,1,1122,应收账款,收,,50,甲乙,A\n20250101,1,1002,银行存款,收,350,,,")
    ]);
    let a = json!({"from":202501,"to":202501,"code":"1122","aux":"客户:甲","exactAux":true,"reclass":true});
    let m = crate::monthly::read(&c, &a).unwrap();
    assert_eq!(m[0][7], "300.00");
    let keys = json!(["客户:甲；项目:A", "客户:甲；项目:B"]);
    assert_eq!(m[0][13], keys);
    let t = query(
        &c,
        &Query {
            aux: "客户:甲".into(),
            exact_aux: true,
            ..q("辅助余额")
        },
    )
    .unwrap();
    assert_eq!(t.page(&c, 0).unwrap()["rows"][0]["auxKeys"], keys);
    assert_eq!(三轮联查(&c, &json!({"auxKeys":m[0][13]})), (2, 3000000));
    let r = reports::run(&mut c, &a).unwrap();
    let row = r["detail"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["available"] == "300.00")
        .unwrap();
    assert_eq!(row["auxKeys"], keys);
    assert_eq!(三轮联查(&c, row), (2, 3000000));
}

#[test]
fn 三轮09_财务分析重分类取数保留精确键() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,0,0,300,-300"),
        sheet("辅助余额","期间,科目编码,科目名称,客户名称,辅助,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲；项目:乙,,0,0,100,-100\n202501,1122,应收账款,,客户:甲；项目:乙,0,0,200,-200"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称,辅助\n20250101,1,1122,应收账款,收款,,100,甲；项目:乙,\n20250101,1,1122,应收账款,收款,,200,,客户:甲；项目:乙\n20250101,1,1002,银行存款,收款,300,,,")
    ]);
    let s = analysis::Suite::build(
        &mut c,
        &json!({"from":202501,"to":202501,"kind":3,"reclass":true}),
    )
    .unwrap();
    let row = s
        .graph
        .0
        .iter()
        .flat_map(|n| &n.sources)
        .find(|r| {
            r["why"].as_str().unwrap_or_default().contains("重分类") && r["amount"] == "100.00"
        })
        .unwrap();
    assert_eq!(三轮联查(&c, row), (1, 1000000));
    assert_eq!(row["exactAux"], true);
    assert_eq!(row["auxKey"], "客户:甲\u{e000}1项目:乙");
}

#[test]
fn 三轮10_单项目不能钻出组合项目() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称,项目名称\n20250101,1,6001,主营业务收入,销售,,100,一期,\n20250101,1,6001,主营业务收入,销售,,200,一期,二期\n20250101,1,1002,银行存款,销售,300,,,")]);
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":1})).unwrap();
    let t = &s.sheets[0];
    let mut amounts = vec![];
    for (i, name) in t
        .names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.starts_with("项目：") && n.ends_with("·收入"))
    {
        let node = &s.graph.0[t.rows[i][0]];
        let n = node.value.unwrap() as i128;
        assert_eq!(三轮联查(&c, &node.sources[0]), (1, n * 10000), "{name}");
        amounts.push(n);
    }
    amounts.sort();
    assert_eq!(amounts, [100, 200]);
}

#[test]
fn 三轮次03_辅助表延长资料范围但主账仍缺月() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,6001,主营业务收入,0,0,100,-100\n202601,6001,主营业务收入,0,0,20,-20"),
        sheet("辅助余额","期间,科目编码,科目名称,客户名称,年初余额,累计借方,累计贷方,期末余额\n202509,1122,应收账款,甲,0,0,300,-300")
    ]);
    let s = analysis::Suite::build(
        &mut c,
        &json!({"mode":"多年度比较","first":2025,"last":2026,"kind":1}),
    )
    .unwrap();
    let p = &s.periods[0];
    assert_eq!((p.from, p.to), (202501, 202509));
    assert!(
        !p.ok
            && p.label.contains("202502")
            && p.label.contains("202509")
            && !p.label.contains("202501")
    );
    assert_eq!(s.graph.0[s.sheets[0].rows[0][0]].value, Some(100.));
}

#[test]
fn 三轮07_备注含同一字面符号也不能丢核实() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n20250101,1,1122,应收账款,说明\u{e000}1,100,,甲\n20250101,1,1122,应收账款,说明\u{e000}1,100,,甲\n20250101,1,6001,主营业务收入,收,,200,")]);
    c.execute_batch("DELETE FROM config WHERE key='辅助维度转义迁移';UPDATE entries SET dims='客户:甲'||char(57344)||'1' WHERE code='1122'").unwrap();
    db::audit::refresh(&c, &[202501].into()).unwrap();
    let items =
        db::query::audit_page(&c, &json!({"auditItem":"疑似重复"})).unwrap()["rows"].clone();
    db::audit::acknowledge(&mut c, &json!({"items":items,"note":"已确认"}), false).unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(
        db::query::audit_page(&c, &json!({"auditItem":"疑似重复"})).unwrap()["rows"][0]["ackNote"],
        "已确认"
    );
}

#[test]
fn 三轮08_旧版已标迁移仍修复漏掉的专栏且不二次转义() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n20250101,1,1122,应收账款,销售,100,,太原文化；项目:乙\n20250101,1,1122,应收账款,销售,100,,甲\u{e000}1\n20250101,1,6001,主营业务收入,销售,,200,")]);
    c.execute_batch(
        "UPDATE entries SET dims='客户:太原文化；项目:乙' WHERE id=1;
        DELETE FROM config WHERE key='核对原文辅助标记'",
    )
    .unwrap();
    drop(c);
    let c = db::open(&path).unwrap();
    for key in ["客户:太原文化\u{e000}1项目:乙", "客户:甲\u{e000}01"] {
        assert_eq!(
            query(
                &c,
                &Query {
                    aux: key.into(),
                    exact_aux: true,
                    ..q("辅助明细")
                }
            )
            .unwrap()
            .len(),
            1
        );
    }
}

#[test]
fn 三轮08_只识别真正未解析键() {
    let c = fresh();
    for (s, n) in [
        ("原文资料:甲", 0),
        ("客户:甲；原文项目#2:乙", 1),
        ("原文未拆分:姓名", 1),
        ("客户:甲；原文客户:乙", 1),
        ("客户:原文项目#2:甲", 0),
    ] {
        assert_eq!(
            c.query_row("SELECT unparsed_dims(?)", [s], |r| r.get::<_, i64>(0))
                .unwrap(),
            n,
            "{s}"
        );
    }
}

#[test]
fn 三轮02_层级分隔符空段与长度边界() {
    for (parent, code, ok) in [
        ("1002", "10020", false),
        ("1002", "100201", true),
        ("311", "31101", true),
        ("31101", "3110101", true),
        ("311", "3111", false),
        ("1002", "1002-01.02", true),
        ("1002", "1002.-2", false),
        ("1002", "1002.01-", false),
        ("10", "1001", false),
        ("1002", "1002AB", false),
    ] {
        assert_eq!(
            db::balance::is_child_code(parent, code),
            ok,
            "{parent} {code}"
        );
    }
}

#[test]
fn 三轮04_改名后的项目收入成本联查各自期间() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,项目名称\n20250101,1,6999,主营业务收入,收,,100,一期\n20250101,1,1002,银行存款,收,100,,\n20250201,2,6999,主营业务成本,支,20,,一期\n20250201,2,1002,银行存款,支,,20,")]);
    let s = analysis::Suite::build(&mut c, &json!({"from":202501,"to":202502,"kind":1})).unwrap();
    let t = &s.sheets[0];
    for (name, p, n) in [
        ("项目：一期·收入", 202501, 100.),
        ("项目：一期·成本", 202502, 20.),
    ] {
        let i = t.names.iter().position(|x| x == name).unwrap();
        let node = &s.graph.0[t.rows[i][0]];
        assert_eq!(node.value, Some(n));
        assert_eq!(node.sources[0]["from"], p);
        assert_eq!(node.sources[0]["to"], p);
    }
}

#[test]
fn 三轮07_科目编码含字面转义符不应改变核实分组() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n20250101,1,1122,应收账款,收,100,,甲\n20250101,1,1122,应收账款,收,100,,甲\n20250101,1,6001,主营业务收入,收,,200,")]);
    c.execute_batch("DELETE FROM config WHERE key='辅助维度转义迁移';
        UPDATE entries SET code='1122'||char(57344)||'1',dims='客户:甲'||char(57344)||'1' WHERE code='1122'").unwrap();
    db::audit::refresh(&c, &[202501].into()).unwrap();
    let rows = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"疑似重复"})).unwrap()["rows"].clone()
    };
    let items = rows(&c);
    db::audit::acknowledge(&mut c, &json!({"items":items,"note":"核对编码"}), false).unwrap();
    let before = rows(&c);
    assert_eq!(before[0]["acked"], true);
    drop(c);
    let c = db::open(&path).unwrap();
    let after = rows(&c);
    assert_eq!(after[0]["groupKey"], before[0]["groupKey"]);
    assert_eq!(after[0]["ackNote"], "核对编码");
    assert_eq!(after[0]["ackAt"], before[0]["ackAt"]);
}

#[test]
fn 三轮07_调整证据只解码辅助项且保留摘要() {
    let mut c = fresh();
    let path = PathBuf::from(c.path().unwrap());
    save(&mut c,vec![
        sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202512,1002,银行存款,0,100,0,100"),
        sheet("序时账","期间,日期,凭证号,科目编码,科目名称,摘要,借方,贷方,客户名称\n202513,20251231,1,1002,银行存款,说明\u{e000}1,20,,甲\n202513,20251231,1,6001,主营业务收入,收,,20,")]);
    c.execute_batch(
        "DELETE FROM config WHERE key='辅助维度转义迁移';
        UPDATE entries SET dims='客户:甲'||char(57344)||'1' WHERE k='J' AND code='1002'",
    )
    .unwrap();
    db::audit::refresh(&c, &[202512, 202513].into()).unwrap();
    let rows = |c: &Connection| {
        db::query::audit_page(c, &json!({"auditItem":"调整期覆盖"})).unwrap()["rows"].clone()
    };
    let items = rows(&c);
    db::audit::acknowledge(&mut c, &json!({"items":items,"note":"已核对调整"}), false).unwrap();
    let before = rows(&c);
    assert_eq!(before[0]["acked"], true);
    drop(c);
    let c = db::open(&path).unwrap();
    let after = rows(&c);
    assert_eq!(after[0]["ackNote"], "已核对调整");
    assert_eq!(after[0]["ackAt"], before[0]["ackAt"]);
}

#[test]
fn 复核_三十七列表头与系统字段边界() {
    let c = fresh();
    let names = "银行账户 银行类别 客商 业务性质 款项性质 人员档案 物料基本信息 不动产类别 不动产地址 部门 项目 税率 收支项目";
    for (prefix, dims) in [
        ("科目编码,科目名称,辅助核算编码,辅助核算名称,期初余额(借方),期初余额(贷方),累计发生额(借方),累计发生额(贷方),期末余额(借方),期末余额(贷方),科目级次",names),
        ("日期,凭证类型,凭证号,摘要,科目编码,科目名称,借方金额,贷方金额,辅助核算编码,辅助核算名称,一级编码,一级科目,期间","客商 款项性质 部门 收支项目 银行账户 银行类别 税率 人员档案 业务性质 不动产类别 不动产地址 项目"),
    ] {
        let mut header = prefix.to_string();
        for key in dims.split_whitespace() {
            header.push_str(&format!(",{key}编码,{key}名称"));
        }
        let b = Batch::new(&c,vec![sheet("账表",&header)]).unwrap();
        let fields = &b.cards[0].fields;
        assert_eq!(fields.len(),37);
        if prefix.starts_with("日期") { assert_eq!(&fields[10..12],["一级编码","一级科目"]); } else { assert_eq!(fields[10],"科目级次"); }
        for (pair,key) in fields[prefix.split(',').count()..].chunks(2).zip(dims.split_whitespace()) {
            assert_eq!(pair, [format!("维度:{key}"), format!("维度:{key}")]);
        }
    }
    for key in "科目 会计科目 总账科目 一级科目 一级 科目级次 公司 企业 主体 核算组织 核算单位 单位 账簿 账套 凭证 凭证类型 凭证类别 分录 单据 年度 期间 会计期间 月份 币种 货币 计量单位 汇率 数量 单价 辅助 辅助核算 辅助类别 辅助类型 核算项目 核算维度".split_whitespace() {
        let b = Batch::new(&c,vec![sheet("表",&format!("{key}编码,{key}名称"))]).unwrap();
        assert!(b.cards[0].fields.iter().all(|x| !x.starts_with("维度:")),"{key}");
    }
    for (key, sep, end) in [
        ("往来单位", "·", "编码"),
        ("线路", "_", "代码"),
        ("片区", "-", "编号"),
        ("项目编号", "·", "编码"),
        ("研发项目名称", "·", "编码"),
    ] {
        let b = Batch::new(
            &c,
            vec![sheet("表", &format!("{key}{sep}{end},{key}{sep}名称"))],
        )
        .unwrap();
        assert_eq!(
            b.cards[0].fields,
            [format!("维度:{key}"), format!("维度:{key}")]
        );
    }
}

#[test]
fn 多行_银行类别和款项性质分户() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额", "期间,科目编码,银行账户编码,银行账户名称,银行类别编码,银行类别名称,客商编码,客商名称,款项性质编码,款项性质名称,期末余额
202601,1002,,账户,,甲行,,,,,60
202601,1002,,账户,,乙行,,,,,40
202601,2202,,,,,,甲,,设备,20
202601,2202,,,,,,甲,,货款,30
202601,224103,,,,,,甲,,设备,10
202601,224103,,,,,,甲,,货款,25")]);
    for (code, dim) in [
        ("1002", "银行类别"),
        ("2202", "款项性质"),
        ("224103", "款项性质"),
    ] {
        for key in [dim, "原始组合"] {
            let data = db::balance::aux_children(&c, code, 202601, 202601, key).unwrap();
            assert_eq!(data["rows"].as_array().unwrap().len(), 2, "{data}");
        }
    }
    let t = query(
        &c,
        &Query {
            dim_filters: vec![("银行类别".into(), "乙行".into())],
            ..q("辅助余额")
        },
    )
    .unwrap();
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0][9], "40.00");
}

#[test]
fn 多行_长期待摊费用三行两户核平() {
    let mut c = fresh();
    let s = sheet(
        "余额",
        &format!(
            "期间,科目编码,项目,部门,期初余额,借方,贷方,期末余额\n{}202601,1801,,,0,0,0,0
202601,1801,开办费,公司,-766935.89,0,0,-766935.89
202601,1801,开办费,,19985,0,0,19985
202601,1801,开办费,,746950.89,0,0,746950.89",
            "\n".repeat(397)
        ),
    );
    save(&mut c, vec![s]);
    let t = query(&c, &q("辅助余额")).unwrap();
    assert_eq!(t.rows.len(), 2);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='H' AND line BETWEEN 400 AND 402"
        ),
        3
    );
    assert_eq!(
        scalar(&c, "SELECT sum(closing) FROM entries WHERE k='H'"),
        0
    );
    let i = t.rows.iter().position(|r| r[15] == "401").unwrap();
    assert_eq!(t.rows[i][9], "766935.89");
    assert_eq!(t.row_meta[&t.row_ids[i]]["sourceLines"], json!([401, 402]));
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='辅助余额同维度多行' AND status='说明'"
        ),
        1
    );
    c.execute("UPDATE entries SET line=403 WHERE line=402", [])
        .unwrap();
    assert!(query(&c, &q("辅助余额")).is_err());
}

#[test]
fn 多行_主科目跨表跨文件空维度及冲突保留来源不重复计入() {
    let body = "期间,科目编码,客户,期末余额\n202601,1122,甲,10";
    let mut other = sheet("余额", body);
    other.sheet = "表二".into();
    for input in [
        vec![sheet("余额","期间,科目编码,期末余额\n202601,1122,10\n202601,1122,20")],
        vec![sheet("余额",body),other],
        vec![sheet("余额",body),sheet("另一文件",body)],
        vec![sheet("辅助余额","期间,科目编码,期末余额\n202601,1122,10\n202601,1122,20")],
        vec![sheet("辅助余额","期间,科目编码,辅助,期末余额\n202601,1122,甲,10\n202601,1122,甲,20")],
        vec![sheet("辅助余额","期间,科目编码,客户,辅助,期末余额\n202601,1122,甲,客户:乙,10\n202601,1122,甲,客户:乙,20")],
    ] {
        let mut c = fresh();
        let count=input.len() as i64;
        let old=scalar(&c,"SELECT count(*) FROM sources");
        let b=preview(&mut c,input);
        let duplicate=&b.summary["duplicates"][0];
        assert_eq!(duplicate[2].as_str().unwrap().split_whitespace().next(),Some("1122"));
        b.commit(&mut c,"更新").unwrap();
        assert_eq!(scalar(&c,"SELECT count(*) FROM sources"),old+count);
        if count==2 {
            assert_eq!(duplicate[4],"相同版本仅计一次");
            assert_eq!(scalar(&c,"SELECT count(*) FROM entries WHERE k='H' AND closing=100000"),1);
            assert_eq!(scalar(&c,"SELECT count(*) FROM entries WHERE k='B' AND memo='按原表辅助明细汇总' AND closing=100000"),1);
        } else {
            assert_eq!(duplicate[4],"版本冲突，暂不计入");
            assert_eq!(scalar(&c,"SELECT count(*) FROM entries"),0);
        }
    }
}

#[test]
fn 多行_借贷翻倍期末仍平必须报警() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,客户,期初余额,借方,贷方,期末余额
202601,1122,,0,10,10,0
202601,1122,甲,0,10,10,0
202601,1122,甲,0,10,10,0",
        )],
    );
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item IN ('辅助余额核对','辅助余额同维度多行') AND status IN ('待核实','有差异') AND result LIKE '%借方%贷方%' AND dr_delta=100000 AND cr_delta=100000"),2);
    c.execute("UPDATE entries SET dr=200000,cr=200000 WHERE k='B'", [])
        .unwrap();
    db::audit::refresh_where(&c, "1").unwrap();
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item='辅助余额同维度多行' AND status='待核实' AND result LIKE '%相同%'"),1);
}

#[test]
fn 多行_分拆小计排除全部成员() {
    let mut c = fresh();
    let b = preview(
        &mut c,
        vec![sheet(
            "辅助余额",
            "期间,科目编码,客户,部门,期末余额
202601,1122,甲,,60
202601,1122,甲,,40
202601,1122,甲,东,60
202601,1122,甲,西,40",
        )],
    );
    assert_eq!(b.summary["totals"][0][2], "4");
    assert_eq!(b.summary["totals"][0][5], "100.0000");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(query(&c, &q("辅助余额")).unwrap().rows.len(), 2);
    assert_eq!(
        scalar(
            &c,
            "SELECT json_extract(evidence,'$.refAmount') FROM issues WHERE item='辅助余额核对'"
        ),
        1_000_000
    );
}

#[test]
fn 多行_空值红字数量单价() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "辅助余额",
            "期间,科目编码,客户,期初余额,借方,贷方,期末余额,数量,单位,单价
202601,1122,甲,10,-3,,7,2,件,5
202601,1122,甲,,,4,,3,件,6
202601,1122,乙,10,,,10,1,米,1
202601,1122,乙,10,3,,13,2,件,1",
        )],
    );
    let rows = query(&c, &q("辅助余额")).unwrap().rows;
    let a = rows.iter().find(|r| r[3].contains('甲')).unwrap();
    assert_eq!(
        (&a[5..8], &a[9..13]),
        (
            &["", "-3.00", "4.00"].map(String::from)[..],
            &["", "5", "件", ""].map(String::from)[..]
        )
    );
    let b = rows.iter().find(|r| r[3].contains('乙')).unwrap();
    assert_eq!(&b[6..8], ["", ""]);
    assert_eq!(&b[10..12], ["", "混合"]);
}

#[test]
fn 多行_旧模板只补齐空对并尊重确认留空() {
    let mut c = fresh();
    let input = || {
        vec![sheet("余额","公司,账簿,期间,科目编码,银行类别编码,银行类别名称,线路代码,线路名称,片区编号,片区名称\n甲,主,202601,1002,01,乙行,,东,,南")]
    };
    let b = Batch::new(&c, input()).unwrap();
    let card = &b.cards[0];
    let mut old: Value = serde_json::from_str(&importer::mapping::template(card).unwrap()).unwrap();
    old.as_array_mut().unwrap().truncate(2);
    for k in &card.labels[4..] {
        old[1][k] = json!("");
    }
    old[1]["片区名称"] = json!("摘要");
    c.execute(
        "INSERT INTO templates VALUES(?,?)",
        rusqlite::params![card.sig, old.to_string()],
    )
    .unwrap();
    let history = importer::history(&c).unwrap();
    assert_eq!(
        history["dimensionOptions"][&card.sig],
        json!(["维度:线路", "维度:银行类别"])
    );
    let mut b = preview(&mut c, input());
    assert_eq!(b.summary["direct"], false);
    assert_eq!(
        &b.cards[0].fields[4..],
        [
            "维度:银行类别",
            "维度:银行类别",
            "维度:线路",
            "维度:线路",
            "",
            "摘要"
        ]
    );
    assert!(json!(b.cards[0]).to_string().contains("补齐"));
    b.cards[0].fields[6..8].fill(String::new());
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    let again = preview(&mut c, input());
    assert_eq!(&again.cards[0].fields[6..8], ["", ""]);
    assert_eq!(again.summary["changes"][0][2], "0");
    assert_eq!(again.summary["changes"][0][3], "0");
}

#[test]
fn 多行_重导换来源保留核实而成员金额改变重新打开() {
    let mut c = fresh();
    let input = |a, b| {
        vec![sheet(
            "辅助余额",
            &format!("期间,科目编码,客户,期末余额\n202601,1122,甲,{a}\n202601,1122,甲,{b}"),
        )]
    };
    let pending = |c: &Connection| {
        db::query::audit_page(
            c,
            &json!({"auditItem":"辅助余额同维度多行","auditStatus":"待处理"}),
        )
        .unwrap()["rows"]
            .clone()
    };
    save(&mut c, input(60, 40));
    let rows = pending(&c);
    db::audit::acknowledge(&mut c, &json!({"items":rows}), false).unwrap();
    save(&mut c, input(60, 40));
    assert_eq!(pending(&c), json!([]));
    let b = preview(&mut c, input(55, 45));
    assert_eq!(b.summary["changes"][0][2], "2");
    assert_eq!(b.summary["changes"][0][3], "2");
    b.commit(&mut c, "更新").unwrap();
    assert_eq!(pending(&c).as_array().unwrap().len(), 1);
}

#[test]
fn 多行_表头两侧不等不配对且迁移只重放旧规则() {
    let mut card = importer::mapping::Card {
        labels: [
            "线路编码",
            "线路编号",
            "线路名称",
            "银行类别编码",
            "银行类别名称",
            "专项·编码",
            "专项·名称",
        ]
        .map(String::from)
        .into(),
        fields: vec![String::new(); 7],
        ..Default::default()
    };
    importer::mapping::legacy_headers(&mut card);
    assert_eq!(&card.fields[..5], [""; 5]);
    assert_eq!(&card.fields[5..], ["维度:专项"; 2]);
    importer::mapping::paired_headers(&mut card);
    assert_eq!(&card.fields[..3], [""; 3]);
    assert!(card.warning.contains("线路"));
    assert_eq!(&card.fields[3..5], ["维度:银行类别"; 2]);
}

#[test]
fn 多行_只差期初也要核对并防止篡改覆盖范围() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "余额",
            "期间,科目编码,客户,启用辅助,期初余额,借方,贷方,期末余额
202601,1122,,是,101,0,0,100
202601,1122,甲,,60,0,0,60
202601,1122,甲,,40,0,0,40",
        )],
    );
    assert_eq!(scalar(&c,"SELECT count(*) FROM issues WHERE item IN ('辅助余额核对','辅助余额同维度多行') AND status='有差异' AND result LIKE '%期初不一致%'"),2);
    for change in ["cover=0", "included='[1]'", "line=3"] {
        c.execute_batch(&format!(
            "SAVEPOINT tamper;UPDATE entries SET {change} WHERE line=4"
        ))
        .unwrap();
        assert!(query(&c, &q("辅助余额")).is_err(), "{change}");
        c.execute_batch("ROLLBACK TO tamper;RELEASE tamper")
            .unwrap();
    }
}
