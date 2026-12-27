use super::*;
use crate::analysis::{excel, Suite};
use serde_json::json;
fn sample() -> Connection {
    let mut c = fresh();
    for y in 2021..=2025 {
        let mut s = String::from("期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额");
        let mut list = vec![
            ("001", "银行存款", 5300000, 1000000, 1600000),
            ("1122", "应收账款", 100000, 0, 0),
            ("1405", "库存商品", 1200000, 0, 0),
            ("1601", "固定资产", 800000, 0, 0),
            ("1701", "无形资产", 3200000, 0, 0),
            ("2202", "应付账款", -1000000, 0, 0),
            ("4001", "实收资本", -9600000, 0, 0),
            ("6001", "主营业务收入", 0, 0, 1000000),
            ("6401", "主营业务成本", 0, 600000, 0),
            ("660201", "管理费用—工资", 0, 800000, 0),
        ];
        if y == 2023 {
            list.extend([
                ("660206", "管理费用—甲", 0, 120000, 0),
                ("660207", "管理费用—乙", 0, 80000, 0),
            ])
        } else {
            list.push((
                if y < 2023 { "660205" } else { "660208" },
                "管理费用—业务招待费",
                0,
                200000,
                0,
            ))
        }
        for (code, name, o, d, t) in list {
            s += &format!("\n{y}01,{code},{name},{o},{d},{t},{}", o + d - t)
        }
        save(&mut c, vec![sheet("余额", &s)]);
        let aux=format!("期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n{y}01,1122,应收账款,001 甲客户,80000,0,0,80000\n{y}01,1122,应收账款,002 乙客户,20000,0,0,20000");
        save(&mut c, vec![sheet("辅助余额", &aux)]);
    }
    c
}
#[test]
fn 分析_跨年对照结构与公式实测() {
    let mut c = sample();
    let mut a = json!({"from":202501,"to":202501,"kind":0,"batch":true,"structureCategory":"资产结构","structureBase":"流动资产合计","align":[{"year":2023,"code":"660206","name":"业务招待费"},{"year":2023,"code":"660207","name":"业务招待费"}]});
    let suite = Suite::build(&mut c, &a).unwrap();
    assert_eq!(suite.sheets.len(), 10);
    let firms = &suite.sheets[7];
    assert_eq!(firms.names.len(), 2);
    assert_eq!(suite.graph.0[firms.rows[0][1]].value, Some(0.8));
    assert_eq!(suite.graph.0[firms.rows[1][2]].value, Some(1.));
    let s = &suite.sheets[0];
    let get = |k: &str, j: usize| {
        suite.graph.0[s.rows[s.names.iter().position(|n| n == k).unwrap()][j]]
            .value
            .unwrap()
    };
    assert_eq!(get("存货", 1), 0.2);
    for (key, den, expected) in [
        ("存货", "资产合计", 0.12),
        ("固定资产", "非流动资产合计", 0.2),
        ("固定资产", "资产合计", 0.08),
    ] {
        let other = Suite::build(
            &mut c,
            &json!({"from":202501,"to":202501,"kind":0,"structureBase":den}),
        )
        .unwrap();
        let t = &other.sheets[0];
        let i = t.names.iter().position(|n| n == key).unwrap();
        assert_eq!(other.graph.0[t.rows[i][1]].value, Some(expected));
    }
    let fees = &suite.sheets[2];
    let i = fees
        .names
        .iter()
        .position(|k| k.contains("业务招待费"))
        .unwrap();
    for j in 0..5 {
        let col = fees.columns.iter().position(|&n| n == j).unwrap();
        assert_eq!(suite.graph.0[fees.rows[i][col]].value, Some(200000.))
    }
    let dir = path("验收");
    fs::create_dir(&dir).unwrap();
    println!("阶段三目录 {}", dir.display());
    a["exportScope"] = json!("整表");
    let suite = Suite::build(&mut c, &a).unwrap();
    // 直接留存取数引擎的值，独立于 XLSX 写入及公式缓存。
    let truth = suite
        .sheets
        .iter()
        .map(|t| {
            let values = t
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|&id| {
                            let n = &suite.graph.0[id];
                            if n.value.is_none() && json!(n.state) == "缺依据" {
                                json!("缺依据")
                            } else {
                                json!(n.value)
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            json!({"title":t.title,"names":t.names,"headers":t.headers,"values":values})
        })
        .collect::<Vec<_>>();
    fs::write(dir.join("十类.json"), serde_json::to_vec(&truth).unwrap()).unwrap();
    let data = excel::render(&suite.graph, &suite.sheets, &a, |_| Ok(())).unwrap();
    fs::write(dir.join("十类.xlsx"), data).unwrap();
    let out = read(&dir.join("十类.xlsx")).unwrap();
    assert_eq!(out.len(), 15);
    assert_eq!(out[5].rows[4][1], "400000");
    assert_eq!(out[5].rows[5][1], "0.4");
    for (key, scope) in [
        ("结构整表", "整表"),
        ("结构选区", "选区"),
        ("结构搜索", "搜索筛选"),
    ] {
        let t = &suite.sheets[0];
        let mut args = json!({"exportScope":scope});
        if scope != "整表" {
            args["rowsSelected"] = json!(t
                .names
                .iter()
                .enumerate()
                .filter(|(_, n)| matches!(n.as_str(), "存货" | "流动资产合计"))
                .map(|(i, _)| i)
                .collect::<Vec<_>>());
        }
        let bytes = excel::render(&suite.graph, &suite.sheets[..1], &args, |_| Ok(())).unwrap();
        fs::write(dir.join(format!("{key}.xlsx")), bytes).unwrap();
    }
    let mut mixed = fresh();
    save(&mut mixed,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1002,银行存款,0,110,30,80\n202601,6001,主营业务收入,0,0,100,-100\n202601,660301,财务费用—利息收入,0,0,10,-10\n202601,660302,财务费用—利息费用,0,30,0,30")]);
    db::put(&mixed, "制度:2026", "一般企业·2026列报").unwrap();
    let args = json!({"from":202601,"to":202601,"kind":0,"structureCategory":"损益结构","exportScope":"整表"});
    let s = Suite::build(&mut mixed, &args).unwrap();
    let data = excel::render(&s.graph, &s.sheets, &args, |_| Ok(())).unwrap();
    fs::write(dir.join("混合列报.xlsx"), data).unwrap();
    let mut edge = fresh();
    save(&mut edge,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202401,1002,银行存款,-200,0,0,-200\n202401,1405,库存商品,100,0,0,100\n202501,1002,银行存款,-100,0,0,-100\n202501,1405,库存商品,100,0,0,100\n202601,1002,银行存款,1234567890123.4567,0,0,1234567890123.4567\n202601,1405,库存商品,100,0,0,100")]);
    let args = json!({"from":202601,"to":202601,"kind":0,"exportScope":"整表"});
    let s = Suite::build(&mut edge, &args).unwrap();
    fs::write(
        dir.join("边界.xlsx"),
        excel::render(&s.graph, &s.sheets, &args, |_| Ok(())).unwrap(),
    )
    .unwrap();
    save(&mut edge, vec![journal(202301, 100)]);
    let s = Suite::build(&mut edge, &args).unwrap();
    fs::write(
        dir.join("缺依据.xlsx"),
        excel::render(&s.graph, &s.sheets, &args, |_| Ok(())).unwrap(),
    )
    .unwrap();
    a["kind"] = json!(2);
    a["batch"] = json!(false);
    a["expenseBases"] = json!([]);
    let suite = Suite::build(&mut c, &a).unwrap();
    let s = &suite.sheets[0];
    let idx = s
        .names
        .iter()
        .position(|k| k.contains("业务招待费"))
        .unwrap();
    for (key, p) in [
        ("局部", json!({"exportScope":"选区","rowsSelected":[idx]})),
        ("整表", json!({})),
    ] {
        let bytes = excel::render(&suite.graph, &suite.sheets, &p, |_| Ok(())).unwrap();
        fs::write(dir.join(format!("{key}.xlsx")), bytes).unwrap()
    }
    let r=reports::run(&mut c,&json!({"from":202501,"to":202501,"settings":{"forms":{"试算毛利":"营业收入-营业成本","逐步截位":"1/3*3","除零":"营业收入/0","缺失":"[缺项]+1"}}})).unwrap();
    let mut tabs = vec![];
    for (k, title, headers) in [
        ("balance", "资产负债表", json!(["项目", "年初", "期末"])),
        ("income", "利润表", json!(["项目", "本期"])),
    ] {
        tabs.push(json!({"title":title,"headers":headers,"rows":r[k],"settings":r["settings"],"catalog":r["catalog"],"accounts":r["accounts"],"inputs":r["inputs"]}))
    }
    fs::write(
        dir.join("报表.xlsx"),
        reports::workbook(&json!({"tables":tabs})).unwrap(),
    )
    .unwrap();
    let monthly = json!({"title":"月间","headers":["年月","科目编码","科目名称","辅助项目","方向","月初余额","借方发生","贷方发生","净发生额","方向","月末余额","余额来源","净额同比","净额环比"],"rows":[["202412","001","应收账款","","平","0","0","100","-100","贷","100","余额表","",""],["202501","001","应收账款","","贷","100","50","0","50","贷","50","余额表","","150%"]]});
    let moves = json!({"title":"重分类明细","headers":["时点","科目对","编码","转出项目","往来对象或合同","方向","可转余额","转入目标","报表项目","增值税","转入金额","状态","来源"],"rows":[["202501","往来","001","应收账款","客户","贷","100.00","@预收账款","预收账款","0","100.00","纳入","自动"]]});
    fs::write(
        dir.join("月间重分类.xlsx"),
        reports::workbook(&json!({"tables":[monthly,moves]})).unwrap(),
    )
    .unwrap();
    let t = query(
        &c,
        &Query {
            from: 202501,
            to: 202501,
            ..q("余额")
        },
    )
    .unwrap();
    let sel = exporter::Selection::new(&c, Arc::new(t), &[], "整表").unwrap();
    fs::write(
        dir.join("余额.xlsx"),
        sel.render(&c, false, |_| Ok(())).unwrap(),
    )
    .unwrap();
    let mut demo = sample();
    save(&mut demo,vec![sheet("序时账","期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额\n202501,2025-01-01,记,0001,001,银行存款,销售,1000000,\n202501,2025-01-01,记,0001,6001,主营业务收入,销售,,1000000")]);
    db::pack(&demo, &dir.join("界面.auditbook")).unwrap();
}

#[test]
fn 季度重分类两端与制度过滤() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202506,001,应收账款,0,0,100,-100\n202506,002,银行存款,0,200,0,200\n202509,001,应收账款,-100,100,0,0\n202509,002,银行存款,200,100,0,300\n202509,6001,主营业务收入,0,0,500,-500")]);
    for (reclass, n) in [(false, 2.5), (true, 2.)] {
        let s = Suite::build(
            &mut c,
            &json!({"from":202507,"to":202509,"kind":5,"reclass":reclass}),
        )
        .unwrap();
        let t = &s.sheets[0];
        let i = t.names.iter().position(|s| s == "总资产周转率").unwrap();
        assert_eq!(s.graph.0[t.rows[i][0]].value, Some(n));
    }
    db::put(&c, "制度:2025", "银行·新准则").unwrap();
    let s = Suite::build(&mut c, &json!({"from":202507,"to":202509,"batch":true})).unwrap();
    for i in [1, 3, 4, 5] {
        assert!(!s.sheets[i]
            .names
            .iter()
            .any(|n| ["存货周转率", "毛利率", "流动比率", "速动比率"].contains(&n.as_str())))
    }
}
#[test]
fn 往来收入拆分以及归并不改原账() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账",&format!("{J}\n甲,主,202501,2025-01-01,记,1,1122,应收账款,销售,113,,001 华兴商贸,,\n甲,主,202501,2025-01-01,记,1,6001,主营业务收入,销售,,100,,,\n甲,主,202501,2025-01-01,记,1,2221,应交税费,销售,,13,,,"))]);
    save(&mut c,vec![sheet("辅助余额","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,001 华兴商贸,0,113,0,113")]);
    let mut a = json!({"kind":7,"from":202501,"to":202501,"aliases":[{"year":2025,"type":"客户","code":"001","name":"华兴商贸","id":"X","label":"华兴集团"}]});
    for (rank, n) in [("余额", 113.), ("借方发生", 113.), ("销售收入", 100.)] {
        a["rank"] = json!(rank);
        if rank == "销售收入" {
            let s = Suite::build(&mut c, &a).unwrap();
            assert!(s.sheets[0].names.is_empty());
            assert!(s.options.to_string().contains("缺少客户"));
            let v = sets(&c, "SELECT DISTINCT v FROM entries WHERE k='J'").unwrap()[0][0].clone();
            let rows = counterpart::lines(&c, &v).unwrap();
            let p = counterpart::split(&rows, 200);
            counterpart::jobs::store(&c, &v, &rows, &p, false).unwrap();
        }
        let s = Suite::build(&mut c, &a).unwrap();
        let t = &s.sheets[0];
        assert!(t.names[0].contains("华兴集团"));
        assert_eq!(s.graph.0[t.rows[0][0]].value, Some(n));
    }
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE dims LIKE '%华兴商贸%'"
        ),
        2
    )
}
#[test]
fn 连续三年辅助月间() {
    let mut c = fresh();
    for y in 2023..=2025 {
        let mut text = J.to_string();
        for m in 1..=12 {
            let p = y * 100 + m;
            let n = 100 + m;
            let j = journal(p, n);
            for r in &j.rows[1..] {
                text += &format!("\n{}", r.join(","))
            }
        }
        save(&mut c, vec![sheet("序时账", &text)]);
    }
    let data = monthly::read(
        &c,
        &json!({"from":202301,"to":202512,"code":"001","aux":"甲方"}),
    )
    .unwrap();
    assert_eq!(data.as_array().unwrap().len(), 36);
    assert_eq!(data[12][0], 202401);
    assert_eq!(data[35][8], "112.00");
}
#[test]
fn 明细快照隔离及临界值() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 100)]);
    let copy = Connection::open(c.path().unwrap()).unwrap();
    copy.execute_batch("BEGIN;SELECT * FROM schema_version;")
        .unwrap();
    let sel = exporter::Selection::new(
        &copy,
        Arc::new(query(&copy, &q("序时账")).unwrap()),
        &[],
        "整表",
    )
    .unwrap();
    save(&mut c, vec![journal(202501, 200)]);
    assert!(sel.copy(&copy, 0).unwrap().contains("100.00"));
    assert_eq!(scalar(&c, "SELECT sum(dr) FROM entries"), 2000000);
    let bytes = sel.render(&copy, false, |_| Ok(())).unwrap();
    let file = path("xlsx");
    fs::write(&file, bytes).unwrap();
    assert!(read(&file).unwrap()[0].rows[1].iter().any(|s| s == "100"));
    for n in [490000, 500000, 500001] {
        assert_eq!(exporter::offer_csv(n), n == 500001)
    }
}

#[test]
#[ignore = "指定本次性能02生成的250万行合成账套"]
fn 导出04_四类边界和分表() {
    let file = std::env::var("LEDGER_STAGE3_BOOK").unwrap();
    let c = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    c.execute_batch("PRAGMA temp_store=MEMORY;BEGIN;").unwrap();
    assert_eq!(
        scalar(&c, "SELECT count(*) FROM entries WHERE k='J'"),
        2500000
    );
    let folder = path("分表");
    fs::create_dir(&folder).unwrap();
    println!("边界目录 {}", folder.display());
    for page in ["序时账", "明细", "辅助明细", "对方"] {
        let pairs = page == "对方";
        let t = if pairs {
            // 合成账每张两行，直接按已知配对构造拆分结果，验证生产导出查询。
            c.execute_batch("CREATE TEMP VIEW allocation AS SELECT v,id i,id+1 j,dr a,-dr b,'人工拆分' why,1 manual FROM entries WHERE k='J' AND dr>0 AND p<=202412").unwrap();
            counterpart::jobs::export_table(&c, &json!({"from":202201,"to":202412})).unwrap()
        } else {
            query(&c, &q(page)).unwrap()
        };
        let t = Arc::new(t);
        let j = if pairs { 10 } else { 6 };
        if page == "序时账" {
            let s = exporter::Selection::new(
                &c,
                t.clone(),
                &[[0, 1, 2499999, 1], [0, 6, 2499999, 7]],
                "选区",
            )
            .unwrap();
            let f = folder.join("分表.xlsx");
            assert_eq!(s.count, 2500000);
            assert!(s
                .render(&c, false, |i| {
                    anyhow::ensure!(i < 2048, "主动取消");
                    Ok(())
                })
                .is_err());
            fs::write(&f, s.render(&c, false, |_| Ok(())).unwrap()).unwrap();
            println!("已导出 2500000 行 {}", f.display());
        }
        for n in [490000, 500000, 500001] {
            let s =
                exporter::Selection::new(&c, t.clone(), &[[0, j, n - 1, j + 1]], "选区").unwrap();
            assert_eq!(s.count, n);
            assert_eq!(exporter::offer_csv(n), n > 500000);
            let p = folder.join(format!("{page}-{n}.xlsx"));
            fs::write(&p, s.render(&c, false, |_| Ok(())).unwrap()).unwrap();
            println!("{page} {n} 完成，CSV 提示 {}", exporter::offer_csv(n));
        }
    }
}

#[test]
fn 十年真实入库逐月季度及缺月() {
    let mut c = fresh();
    for y in 2016..=2025 {
        let mut text = J.to_string();
        for m in 1..=12 {
            let j = journal(y * 100 + m, 100 + m);
            for r in &j.rows[1..] {
                text += &format!("\n{}", r.join(","))
            }
        }
        save(&mut c, vec![sheet("序时账", &text)]);
        if y == 2020 || y == 2025 {
            let s = Suite::build(
                &mut c,
                &json!({"kind":1,"from":y*100+1,"to":y*100+9,"annual":true}),
            )
            .unwrap();
            assert_eq!(s.periods.len(), (y - 2015) as usize);
            assert_eq!(s.sheets[0].headers.len(), 1 + 3 * (y as usize - 2016));
            assert_eq!(s.graph.0[s.sheets[0].rows[0][0]].value, Some(945.));
            assert!(!s.sheets[0].headers[0].contains("已年化"));
            let profit = Suite::build(
                &mut c,
                &json!({"kind":3,"from":y*100+1,"to":y*100+9,"annual":true}),
            )
            .unwrap();
            assert!(profit.sheets[0].headers[0].contains("已年化"));
            assert_eq!(profit.periods[0].factor, 12. / 9.);
        }
    }
    for quarter in [true, false] {
        let s = Suite::build(
            &mut c,
            &json!({"kind":8,"from":201601,"to":202512,"mode":"分月分季度","quarter":quarter}),
        )
        .unwrap();
        let n = if quarter { 40 } else { 120 };
        assert_eq!(s.periods.len(), n);
        let t = &s.sheets[0];
        let revenue = t.names.iter().position(|x| x == "营业收入").unwrap();
        let id = t.rows[revenue][t.columns.iter().position(|&j| j == n - 1).unwrap()];
        assert_eq!(s.graph.0[id].value, Some(if quarter { 333. } else { 112. }));
        let bytes = excel::render(&s.graph, &s.sheets, &json!({}), |_| Ok(())).unwrap();
        let file = path("xlsx");
        fs::write(&file, bytes).unwrap();
        let w = read(&file).unwrap();
        assert_eq!(w[0].rows[1].len(), t.headers.len() + 1);
        println!("连续 {n} 期回读 {}", file.display())
    }
}

#[test]
fn 导出06_文本精度红字日期() {
    use calamine::{Data, Reader};
    let c = fresh();
    let mut t = db::query::Table::small("科目编码|借方金额|贷方金额|记账日期");
    t.rows.push(
        [
            "001234567890123456",
            "-12345678901.2345",
            "123456789012.3456",
            "2026-01-02",
        ]
        .map(String::from)
        .to_vec(),
    );
    let s = exporter::Selection::new(&c, Arc::new(t), &[], "整表").unwrap();
    let p = path("xlsx");
    fs::write(&p, s.render(&c, false, |_| Ok(())).unwrap()).unwrap();
    let mut w = calamine::open_workbook_auto(&p).unwrap();
    let data = w.worksheet_range("查账1").unwrap();
    assert!(matches!(&data[(2,0)],Data::String(v) if v=="001234567890123456"));
    assert!(matches!(data[(2,1)],Data::Float(v) if v== -12345678901.2345));
    assert!(matches!(&data[(2,2)],Data::String(v) if v=="123456789012.3456"));
    assert!(matches!(data[(2, 3)], Data::DateTime(_)));
    assert!(
        matches!(&data[(1,2)],Data::String(v) if v.contains("超精度")&&v.contains("123456789012.3456"))
    );
    assert_eq!(
        w.worksheet_formula("查账1").unwrap().used_cells().count(),
        1
    );
}

#[test]
fn 防重_客户汇总与项目明细不叠加() {
    let mut c = fresh();
    let b = sheet("科目余额表", "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,,0,100,20,80\n202601,1122,应收账款,甲,0,100,0,100\n202601,1122,应收账款,乙,0,0,20,-20\n202601,6001,主营业务收入,,0,0,80,-80");
    let j = sheet("序时账", "日期,凭证号,科目编码,科目名称,客户,项目,借方,贷方\n20260101,1,1122,应收账款,甲,东,60,\n20260101,1,1122,应收账款,甲,西,40,\n20260101,1,1122,应收账款,乙,东,,20\n20260101,1,6001,主营业务收入,,,,80");
    save(&mut c, vec![b, j]);
    for estimate in ["", "1"] {
        db::put(&c, db::balance::OPTION, estimate).unwrap();
        let t = query(&c, &q("辅助余额")).unwrap();
        assert_eq!(t.rows.len(), 2);
        assert_eq!(
            t.rows
                .iter()
                .map(|r| reports::val(&r[6]).unwrap())
                .sum::<i64>(),
            1000000
        );
        assert_eq!(
            query(
                &c,
                &Query {
                    aux: "西".into(),
                    ..q("辅助明细")
                }
            )
            .unwrap()
            .dr,
            400000
        );
        let a = json!({"from":202601,"to":202601,"reclass":true,"readOnly":true,"kind":7,"rank":"借方发生"});
        let r = reports::run(&mut c, &a).unwrap();
        let bs = r["balance"].as_array().unwrap();
        for (item, expected) in [("应收账款", "100.00"), ("预收账款", "20.00")] {
            assert_eq!(bs.iter().find(|x| x[0] == item).unwrap()[2], expected);
        }
        let s = Suite::build(&mut c, &a).unwrap();
        let t = &s.sheets[0];
        assert_eq!(s.graph.0[t.rows[0][0]].value, Some(100.));
        let balance = t
            .headers
            .iter()
            .position(|h| h.ends_with("往来余额"))
            .unwrap();
        assert_eq!(s.graph.0[t.rows[0][balance]].value, Some(100.));
        let m =
            crate::monthly::read(&c, &json!({"from":202601,"to":202601,"aux":"客户:甲"})).unwrap();
        assert_eq!(m.as_array().unwrap().len(), 1);
        assert_eq!(m[0][6], "100.00");
        let by_project =
            crate::monthly::read(&c, &json!({"from":202601,"to":202601,"aux":"项目:西"})).unwrap();
        assert_eq!(by_project[0][6], "40.00");
    }
}

#[test]
fn 防重_同凭证多行未逐行关联不重复取数() {
    let mut c = fresh();
    let header = "日期,凭证号,科目编码,科目名称,客户,借方,贷方";
    let j=sheet("序时账",&format!("{header}\n20260101,1,1122,应收账款,甲,60,\n20260101,1,1122,应收账款,乙,40,\n20260101,1,6001,主营业务收入,,,100"));
    let a = sheet(
        "辅助明细",
        &format!("{header}\n20260101,1,1122,应收账款,甲,60,\n20260101,1,1122,应收账款,乙,40,"),
    );
    save(&mut c, vec![j, a]);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM entries WHERE k='A' AND link IS NULL"
        ),
        2
    );
    assert_eq!(query(&c, &q("辅助明细")).unwrap().dr, 1000000);
    assert_eq!(
        query(&c, &q("辅助余额"))
            .unwrap()
            .rows
            .iter()
            .map(|r| reports::val(&r[6]).unwrap())
            .sum::<i64>(),
        1000000
    );
}

#[test]
fn 防重_独立辅助余额同表含合计行() {
    let mut c = fresh();
    let b=sheet("辅助余额表","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,,0,100,0,100\n202601,1122,应收账款,甲,0,60,0,60\n202601,1122,应收账款,乙,0,40,0,40");
    let summary=sheet("科目余额表","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,0,100,0,100");
    let batch = preview(&mut c, vec![b, summary]);
    let totals = batch.summary["totals"].as_array().unwrap();
    assert_eq!(totals.iter().find(|v| v[0] == "H").unwrap()[3], "100.0000");
    batch.commit(&mut c, "更新").unwrap();
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM issues WHERE item='辅助余额核对' AND result='相符'"
        ),
        1
    );
    let t = query(&c, &q("辅助余额")).unwrap();
    assert_eq!(
        t.rows
            .iter()
            .map(|r| reports::val(&r[6]).unwrap())
            .sum::<i64>(),
        1000000
    );
}

#[test]
fn 防重_辅助余额比凭证更细时不能再加凭证汇总() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("辅助余额","期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,甲,东,0,60,0,60\n202601,1122,应收账款,甲,西,0,40,0,40"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,客户,借方,贷方\n20260101,1,1122,应收账款,甲,100,\n20260101,1,6001,主营业务收入,,,100")
    ]);
    for estimate in ["", "1"] {
        db::put(&c, db::balance::OPTION, estimate).unwrap();
        let t = query(&c, &q("辅助余额")).unwrap();
        assert_eq!(t.rows.len(), 2);
        assert_eq!(
            t.rows
                .iter()
                .map(|r| reports::val(&r[6]).unwrap())
                .sum::<i64>(),
            1000000
        );
        assert_eq!(
            t.rows
                .iter()
                .map(|r| reports::signed(r, 8).unwrap().unwrap())
                .sum::<i64>(),
            1000000
        );
    }
}

#[test]
fn 防重_不能因同额误并不同客户或吞掉未列户() {
    let mut c = fresh();
    save(&mut c,vec![
        sheet("辅助余额","期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,甲,0,60,0,60"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,客户,项目,借方,贷方\n20260101,1,1122,应收账款,甲乙,东,60,\n20260101,1,6001,主营业务收入,,,,60")
    ]);
    let t = query(&c, &q("辅助余额")).unwrap();
    assert_eq!(t.rows.len(), 2);
    assert!(t
        .rows
        .iter()
        .any(|r| r[3].contains("甲乙") && r[6] == "60.00"));
}

#[test]
fn 防重_部分辅助明细不能重复加到未关联的主账上() {
    let mut c = fresh();
    let header = "日期,凭证号,科目编码,科目名称,客户,借方,贷方";
    save(&mut c,vec![
       sheet("序时账",&format!("{header}\n20260101,1,1122,应收账款,甲,60,\n20260101,1,1122,应收账款,乙,40,\n20260101,1,6001,主营业务收入,,,100")),
       sheet("辅助明细",&format!("{header}\n20260101,1,1122,应收账款,甲,60,"))
    ]);
    assert_eq!(query(&c, &q("辅助明细")).unwrap().dr, 1000000);
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries WHERE k='A'"), 1);
}

#[test]
fn 防重_财务报表和十类分析同源不叠加() {
    let mut c = fresh();
    let main="期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1002,银行存款,200,0,50,150\n202601,1122,应收账款,0,100,0,100\n202601,4001,实收资本,-200,0,0,-200\n202601,6001,主营业务收入,0,0,100,-100\n202601,6401,主营业务成本,0,40,0,40\n202601,6602,管理费用,0,10,0,10";
    let aux="期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额,客户\n202601,1122,应收账款,0,100,0,100,甲\n202601,6001,主营业务收入,0,0,100,-100,甲\n202601,6401,主营业务成本,0,40,0,40,甲\n202601,6602,管理费用,0,10,0,10,甲";
    let journal="日期,凭证号,科目编码,科目名称,客户,项目,借方,贷方\n20260101,1,1122,应收账款,甲,东,100,\n20260101,1,6001,主营业务收入,甲,东,,100\n20260101,2,6401,主营业务成本,甲,东,40,\n20260101,2,6602,管理费用,甲,东,10,\n20260101,2,1002,银行存款,,,,50";
    save(
        &mut c,
        vec![
            sheet("科目余额", main),
            sheet("辅助余额", aux),
            sheet("序时账", journal),
        ],
    );
    let a = json!({"from":202601,"to":202601,"batch":true,"rank":"借方发生","readOnly":true});
    let r = reports::run(&mut c, &a).unwrap();
    for (key, name, expected) in [
        ("balance", "资产合计", "250.00"),
        ("income", "营业收入", "100.00"),
        ("income", "净利润", "50.00"),
    ] {
        let item = r[key]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x[0] == name)
            .unwrap();
        assert_eq!(item.as_array().unwrap().last().unwrap(), expected);
    }
    let s = Suite::build(&mut c, &a).unwrap();
    let checks = [
        ("资产合计", 250.),
        ("毛利", 60.),
        ("期间费用合计", 10.),
        ("销售净利率", 0.5),
        ("资产合计", 250.),
        ("应收账款周转率", 2.),
        ("净利润", 50.),
        ("甲", 100.),
        ("营业收入", 100.),
        ("净资产收益率", 50. / 225.),
    ];
    for (i, (key, expected)) in checks.into_iter().enumerate() {
        let t = &s.sheets[i];
        let row = t
            .names
            .iter()
            .position(|x| x.starts_with(key) || i == 7 && x.contains(key))
            .unwrap_or_else(|| panic!("{} 缺少 {key}", t.title));
        let n = s.graph.0[t.rows[row][0]].value.unwrap();
        assert!((n - expected).abs() < 1e-8, "{} {key} {n}", t.title);
    }
}

#[test]
fn 防重_新旧导入预览只汇总末级而保留原行数() {
    let mut c = fresh();
    let sample = || {
        sheet("科目余额表","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,0,100,0,100\n202601,112201,应收甲,0,60,0,60\n202601,112202,应收乙,0,40,0,40")
    };
    save(&mut c, vec![sample()]);
    let b = preview(&mut c, vec![sample()]);
    for key in ["totals", "overlap"] {
        let row = &b.summary[key][0];
        assert_eq!(row[2], "3");
        assert_eq!(row[3], "100.0000");
        assert_eq!(row[5], "100.0000");
    }
}

#[test]
fn 防重_累计辅助表不能冲掉单月凭证() {
    let mut c = fresh();
    let mut b=Batch::new(&c,vec![
        sheet("辅助余额","期间,科目编码,科目名称,客户,项目,期初余额,累计借方,累计贷方,期末余额\n202602,1122,应收账款,甲,东,0,60,0,60\n202602,1122,应收账款,甲,西,0,40,0,40"),
        sheet("序时账","日期,凭证号,科目编码,科目名称,客户,借方,贷方\n20260101,1,1122,应收账款,甲,60,\n20260101,1,6001,主营业务收入,,,60\n20260201,2,1122,应收账款,甲,40,\n20260201,2,6001,主营业务收入,,,40")
    ]).unwrap();
    b.cards[0].cumulative = true;
    b.preview(&mut c).unwrap();
    b.commit(&mut c, "更新").unwrap();
    for mode in ["", "1"] {
        db::put(&c, db::balance::OPTION, mode).unwrap();
        for (from, want) in [(202602, 400000), (202601, 1000000)] {
            let t = query(
                &c,
                &Query {
                    from,
                    to: 202602,
                    ..q("辅助余额")
                },
            )
            .unwrap();
            let amount = t
                .rows
                .iter()
                .map(|r| reports::val(&r[6]).unwrap())
                .sum::<i64>();
            let end = t
                .rows
                .iter()
                .filter_map(|r| reports::signed(r, 8).unwrap())
                .sum::<i64>();
            assert_eq!((amount, end), (want, 1000000));
        }
    }
}

#[test]
fn 映射核对_备抵抵减对应资产且不转出真正的贷方仍转出() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,8110,应收账款,100,0,0,100\n202501,8130,其他应收款,80,0,0,80\n202501,8310,坏账准备,-15,0,0,-15\n202501,831001,应收账款坏账,-10,0,0,-10\n202501,831002,其他应收款坏账,-5,0,0,-5\n202501,8820,应收账款,-6,0,0,-6\n202501,9000,实收资本,-159,0,0,-159")]);
    let mut a = json!({"from":202501,"to":202501,"reclass":true});
    for manual in [false, true] {
        let r = reports::run(&mut c, &a).unwrap();
        assert_eq!(r["accounts"]["831002"]["item"], "其他应收款");
        let rows = r["balance"].as_array().unwrap();
        for (item, n) in [
            ("应收账款", "90.00"),
            ("其他应收款", "75.00"),
            ("预收账款", "6.00"),
            ("平衡差额", "0.00"),
        ] {
            let row = rows.iter().find(|x| x[0] == item).unwrap();
            assert_eq!(row[1], n, "{item}");
            assert_eq!(row[2], n);
        }
        let detail = r["detail"].as_array().unwrap();
        assert_eq!(detail.len(), 2);
        assert!(detail.iter().all(|d| d["code"] == "8820"));
        if !manual {
            a["settings"] = r["settings"].clone();
            a["settings"]["maps"]["831002"] = r["catalog"]["其他应收款"].clone();
        }
    }
}

#[test]
fn 映射核对_按层次归属并保留需判断事项() {
    let mut c = fresh();
    let b=preview(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,7100,研发支出,30,0,0,30\n202501,710001,资本化支出,30,0,0,30\n202501,71000101,人工,30,0,0,30\n202501,7200,使用权资产累计折旧,-6,0,0,-6\n202501,7300,合同履约成本,22,0,0,22\n202501,112299,坏账准备,-2,0,0,-2\n202501,7400,信用减值损失,0,3,3,0\n202501,7401,应收票据坏账准备,-1,0,0,-1")]);
    b.commit(&mut c, "更新").unwrap();
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    let items = &r["accounts"];
    for (code, item) in [
        ("71000101", "开发支出"),
        ("7200", "使用权资产"),
        ("7400", "信用减值损失"),
        ("7401", "应收票据"),
    ] {
        assert_eq!(items[code]["item"], item, "{code}");
    }
    assert!(items["112299"].is_null());
    assert_eq!(items["7300"]["item"], "存货");
}

#[test]
fn 映射核对_导入前列出未知末级并隔离年度() {
    let mut c = fresh();
    let mut b=Batch::new(&c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,8800,特殊资产,12,0,0,12\n202501,880001,短期,12,0,0,12\n202601,880001,合同履约成本,13,0,0,13")]).unwrap();
    let t = b.preview(&mut c).unwrap();
    assert_eq!(t["mapping"].as_array().map(Vec::len), Some(2));
    assert_eq!(t["mapping"][0]["rows"][0]["code"], "880001");
    assert_eq!(t["mapping"][0]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(t["mapping"][1]["year"], 2026);
    assert_eq!(
        t["mapping"][1]["rows"][0]["options"],
        json!(["存货", "其他非流动资产"])
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 0);
}

#[test]
fn 映射核对_导入选择与原账一起提交且跨年同码改名不误套() {
    let mut c = fresh();
    let b=preview(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,9050,合同履约成本,120,0,0,120\n202501,9051,坏账准备,-8,0,0,-8\n202601,9050,应收票据,200,0,0,200")]);
    let choice = |code: &str, item: &str| {
        serde_json::from_value::<reports::导入映射::Choice>(
            json!({"year":2025,"version":"一般企业·新准则","code":code,"item":item}),
        )
        .unwrap()
    };
    let write = |c: &mut Connection, edits: &[_]| {
        b.commit_with_rules(c, "更新", &Default::default(), edits, false)
    };
    for bad in [
        vec![],
        vec![choice("9999", "存货")],
        vec![choice("9050", "管理费用")],
        vec![choice("9051", "应付账款")],
        vec![choice("9051", "其他应收款"), choice("9051", "应收账款")],
        vec![choice("9050", "其他非流动资产")],
    ] {
        assert!(write(&mut c, &bad).is_err());
        assert_eq!(scalar(&c, "select count(*) from entries"), 0);
        assert!(db::setting(&c, "表样:一般企业·新准则:2025")
            .unwrap()
            .is_empty());
    }
    let summary = write(
        &mut c,
        &[
            choice("9050", "其他非流动资产"),
            choice("9051", "其他应收款"),
        ],
    )
    .unwrap();
    assert_eq!(summary["unmapped"], 0);
    let a = reports::run(&mut c, &json!({"from":202501,"to":202501,"reclass":true})).unwrap();
    assert_eq!(a["accounts"]["9050"]["item"], "其他非流动资产");
    assert_eq!(a["accounts"]["9051"]["item"], "其他应收款");
    assert_eq!(a["detail"], json!([]));
    let next = reports::run(&mut c, &json!({"from":202601,"to":202601})).unwrap();
    assert_eq!(next["accounts"]["9050"]["item"], "应收票据");
}
#[test]
fn 映射核对_已知模板新增未知科目须提示且允许显式延期() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 10), bal(202501, 10)]);
    let mut sheets = vec![journal(202502, 20), bal(202502, 20)];
    for s in &mut sheets {
        for cell in s.rows.iter_mut().flatten() {
            if cell == "应收账款" {
                *cell = "新设待核项目".into();
            }
        }
    }
    let mut b = Batch::new(&c, sheets).unwrap();
    let t = b.preview(&mut c).unwrap();
    assert_eq!(t["direct"], false);
    assert_eq!(t["mapping"][0]["rows"][0]["name"], "新设待核项目");
    assert!(b
        .commit_with_rules(&mut c, "更新", &Default::default(), &[], false)
        .is_err());
    assert_eq!(
        b.commit_with_rules(&mut c, "更新", &Default::default(), &[], true)
            .unwrap()["unmapped"],
        1
    );
}

#[test]
fn 映射核对_只补新不能覆盖跳过月份的科目规则() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,9871,银行存款,10,0,0,10")]);
    let b=preview(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,9871,未定,20,0,0,20\n202502,9872,库存现金,30,0,0,30")]);
    let choice = serde_json::from_value(
        json!({"year":2025,"version":"一般企业·新准则","code":"9871","item":"存货"}),
    )
    .unwrap();
    b.commit_with_rules(&mut c, "补新", &Default::default(), &[choice], false)
        .unwrap();
    assert!(reports::config(&c, 2025, "一般企业·新准则")
        .unwrap()
        .maps
        .is_empty());
}

#[test]
fn 映射核对_备抵别名和多项混合不能误转() {
    let mut c = fresh();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,8801,坏账准备—其他应收账款,-20,0,0,-20\n202501,8802,坏账准备—应收账款及其他应收款,-32,0,0,-32\n202501,8803,信用减值损失—坏账准备,0,4,4,0\n202501,8804,坏帐准备—其它应收,-7,0,0,-7")]);
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501,"reclass":true})).unwrap();
    let items = &r["accounts"];
    assert_eq!(items["8801"]["item"], "其他应收款");
    assert!(items["8802"].is_null());
    assert_eq!(items["8803"]["item"], "信用减值损失");
    assert_eq!(items["8804"]["item"], "其他应收款");
    assert_eq!(r["detail"], json!([]));
}

fn 费用选区(args: serde_json::Value) -> Vec<Vec<String>> {
    let s = Suite::build(
        &mut sample(),
        &json!({"kind":2,"from":202501,"to":202501,"first":2024}),
    )
    .unwrap();
    let p = path("xlsx");
    fs::write(
        &p,
        excel::render(&s.graph, &s.sheets, &args, |_| Ok(())).unwrap(),
    )
    .unwrap();
    read(&p).unwrap().remove(0).rows
}

#[test]
fn 首波_全选不冻结费用公式() {
    let rows = 费用选区(json!({"exportScope":"选区"}));
    assert!(!rows[0][0].contains("局部导出"));
    assert!(!rows.iter().any(|r| r[0].contains("选区小计")));
}
#[test]
fn 首波_多块导出不含交叉值和虚假小计() {
    let rows = 费用选区(
        json!({"exportScope":"选区","rowsSelected":[1,2],"colsSelected":[0,3],
        "rects":[[1,0,1,0],[2,3,2,3]]}),
    );
    assert_eq!(rows[2][2], "");
    assert_eq!(rows[3][1], "");
    assert_eq!(rows[2][1], "200000");
    assert_eq!(rows[3][2], "800000");
    assert_eq!(
        rows.last().unwrap()[1..],
        [rows[2][1].clone(), rows[3][2].clone()]
    );
}

#[test]
fn 首波_费用列用途独立于显示名称() {
    let mut s = Suite::build(
        &mut sample(),
        &json!({"kind":2,"from":202501,"to":202501,"first":2024}),
    )
    .unwrap();
    let v = s.data();
    assert_eq!(v["roles"][0], "value");
    assert_eq!(v["roles"][4], "delta");
    assert_eq!(v["roles"][5], "rate");
    assert!(!v["headers"].to_string().contains("Δ÷"));
    s.sheets[0].headers[0] = "改名后".into();
    let p = path("xlsx");
    fs::write(
        &p,
        excel::render(
            &s.graph,
            &s.sheets,
            &json!({"exportScope":"选区","rowsSelected":[1]}),
            |_| Ok(()),
        )
        .unwrap(),
    )
    .unwrap();
    let data = read(&p).unwrap();
    assert_eq!(data[0].rows.last().unwrap()[1], "200000");
}

#[test]
fn 首波_三表补齐基础节点() {
    let mut c = sample();
    for (kind, names) in [
        (3, ["净利润", "营业收入", "平均总资产"]),
        (4, ["流动资产合计", "流动负债合计", "存货"]),
        (5, ["平均应收账款", "平均存货", "平均应付账款"]),
    ] {
        let s = Suite::build(&mut c, &json!({"kind":kind,"from":202501,"to":202501})).unwrap();
        let t = &s.sheets[0];
        for name in names {
            let i = t.names.iter().position(|k| k == name).expect(name);
            assert_eq!(s.graph.0[t.rows[i][0]].name, name);
        }
        assert!(s.data()["baseStart"]
            .as_u64()
            .is_some_and(|i| i > 0 && i < t.names.len() as u64));
    }
}

#[test]
fn 首波_趋势分类与有效期统计() {
    let mut c = sample();
    for (ranges, show) in [
        (json!([[202401, 202401], [202501, 202501]]), false),
        (
            json!([[202301, 202301], [202401, 202402], [202501, 202501]]),
            false,
        ),
        (
            json!([[202301, 202301], [202401, 202401], [202501, 202501]]),
            true,
        ),
    ] {
        let s = Suite::build(
            &mut c,
            &json!({"kind":8,"mode":"自定义期间","ranges":ranges}),
        )
        .unwrap();
        let t = &s.sheets[0];
        for h in ["期间排名", "同期均值", "最大值", "最小值"] {
            assert_eq!(t.headers.iter().any(|x| x.ends_with(h)), show);
        }
        let v = s.data();
        for (key, group) in [
            ("存货", "资产"),
            ("负债合计", "负债"),
            ("权益合计", "权益"),
            ("营业收入", "损益"),
        ] {
            let i = t.names.iter().position(|x| x == key).unwrap();
            assert_eq!(v["categories"][i], group);
        }
        assert!(t.rows.iter().all(|r| r.len() == t.headers.len()));
    }
}
#[test]
fn 首波_杜邦保留后台勾稽且不重复展示() {
    let s = Suite::build(&mut sample(), &json!({"kind":9,"from":202501,"to":202501})).unwrap();
    assert!(s.graph.0.iter().any(|n| n.name == "杜邦乘积"));
    assert!(!s.sheets[0].names.iter().any(|n| n == "杜邦乘积"));
    assert!(!s.options["notices"].to_string().contains("勾稽一致"));
}

#[test]
fn 首波_图表联查公式包含两期来源() {
    let mut c = sample();
    for (kind, key, role, op) in [
        (6, "营业收入", "rate", "rate"),
        (2, "业务招待费", "delta", "sub"),
    ] {
        let s = Suite::build(
            &mut c,
            &json!({"kind":kind,"from":202501,"to":202501,"first":2024}),
        )
        .unwrap();
        let t = &s.sheets[0];
        let row = &t.rows[t.names.iter().position(|n| n.contains(key)).unwrap()];
        let col = t.roles.iter().position(|&r| r == role).unwrap();
        let id = row[col];
        assert_eq!(s.graph.0[id].op, op);
        assert_eq!(
            s.graph.0[id].deps,
            [row[t.columns.iter().position(|&p| p == 1).unwrap()], row[0]]
        );
        let detail = s.explain(id).unwrap();
        assert!(detail["forms"][0].as_str().unwrap().contains('='));
        let sources = detail["sources"].to_string();
        assert!(
            sources.contains("202401") && sources.contains("202501"),
            "{sources}"
        );
    }
}

#[test]
fn 首波_单分母两期表头保留百分点单位() {
    let s = Suite::build(
        &mut sample(),
        &json!({"kind":0,"from":202501,"to":202501,"first":2024}),
    )
    .unwrap();
    let t = &s.sheets[0];
    assert_eq!(
        t.headers[t.roles.iter().position(|&r| r == "pp").unwrap()],
        "变动(百分点)"
    );
}

#[test]
fn f11_原始组合辅助余额导出回读() {
    use calamine::{Reader, Xlsx};
    let mut c = fresh();
    save(&mut c,vec![sheet("辅助余额","期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额\n202601,1122,应收账款,甲,东,0,60,0,60\n202601,1122,应收账款,甲,西,0,40,0,40\n202601,1122,应收账款,乙,东,0,50,0,50")]);
    let query_args = serde_json::from_value(
        json!({"page":"辅助余额","dimFilters":[["客户","甲"],["项目","东"]]}),
    )
    .unwrap();
    let rows = query(&c, &query_args).unwrap();
    let sel = crate::exporter::Selection::new(&c, std::sync::Arc::new(rows), &[], "整表").unwrap();
    let mut file = Xlsx::new(std::io::Cursor::new(
        sel.render(&c, false, |_| Ok(())).unwrap(),
    ))
    .unwrap();
    let data = file.worksheet_range_at(0).unwrap().unwrap();
    let v = data
        .cells()
        .map(|(_, _, v)| v.to_string())
        .collect::<Vec<_>>();
    assert!(
        v.iter()
            .any(|x| x.contains("客户:甲") && x.contains("项目:东")),
        "{v:?}"
    );
    assert!(!v
        .iter()
        .any(|x| x.contains("项目:西") || x.contains("客户:乙")));
}

#[test]
fn 三波_往来四口径两种排名只列一次并保留变动() {
    let mut c = sample();
    for (rank, duplicate) in [
        ("余额", "往来余额"),
        ("借方发生", "借方发生额"),
        ("贷方发生", "贷方发生额"),
        ("销售收入", "无重复"),
    ] {
        let s = Suite::build(&mut c,&json!({"kind":7,"from":202501,"to":202501,"first":2024,"rank":rank,"rankMode":"per_year"})).unwrap();
        let t = &s.sheets[0];
        let n = if rank == "销售收入" { 6 } else { 5 };
        assert_eq!(t.headers.len(), n * 2 + 2);
        assert!(t.headers[0].ends_with(rank));
        assert!(!t.headers.iter().any(|h| h.ends_with(duplicate)));
        assert_eq!(&t.roles[n + 1..n + 3], &["delta", "rate"]);
        for r in s.options["rankings"].as_array().unwrap() {
            assert_eq!(r["headers"].as_array().unwrap().len(), n + 2);
            for row in r["rows"].as_array().unwrap() {
                assert_eq!(row.as_array().unwrap().len(), n + 2);
            }
        }
        if rank == "余额" {
            assert_eq!(s.options["concentration"][0], json!([1., 1.]));
            assert_eq!(s.options["rankings"][1]["concentration"], json!([1., 1.]));
            assert_eq!(s.options["rankings"][1]["rows"][0][n][1], 0.);
        }
    }
}
#[test]
fn 三波_多专栏分别联查且未归属成本不算毛利() {
    let mut c = fresh();
    save(&mut c,vec![sheet("序时账","日期,凭证号,科目编码,科目名称,借方,贷方,项目,项目,产品\n20250101,1,1002,银行存款,100,,,,\n20250101,1,6001,主营业务收入,,100,P1,P10,001\n20250102,2,6401,主营业务成本,60,,,,001\n20250102,2,1002,银行存款,,60,,,")]);
    let s = Suite::build(&mut c, &json!({"kind":1,"from":202501,"to":202501})).unwrap();
    let t = &s.sheets[0];
    for (group, want, filters) in [
        ("项目", None, json!([["项目", "P1"], ["项目#2", "P10"]])),
        ("产品", Some(40.), json!([["产品", "001"]])),
    ] {
        let i = t
            .names
            .iter()
            .position(|n| n.starts_with(group) && n.ends_with("·收入"))
            .unwrap();
        assert_eq!(
            s.explain(t.rows[i][0]).unwrap()["sources"][0]["dimFilters"],
            filters
        );
        assert_eq!(s.graph.0[t.rows[i + 2][0]].value, want);
        assert_eq!(t.categories[i], group);
    }
    assert_eq!(s.graph.0[t.rows[0][0]].value, Some(100.));
}
