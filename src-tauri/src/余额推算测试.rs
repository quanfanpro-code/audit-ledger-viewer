use super::*;
use serde_json::json;

fn report_row<'a>(report: &'a Value, key: &str) -> &'a Value {
    report["balance"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r[0] == key)
        .unwrap()
}

fn years() -> Connection {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "三年序时账",
            &format!(
                "{J}
甲,主,202301,20230105,记,1,112201,应收账款/华东,销售,100,,甲方,,
甲,主,202301,20230105,记,1,600101,主营业务收入/产品,销售,,100,甲方,,
甲,主,202313,20231231,记,2,6602,管理费用,调整,20,,,,
甲,主,202313,20231231,记,2,112201,应收账款/华东,调整,,20,甲方,,
甲,主,202403,20240305,记,3,112201,应收账款/华东,销售,30,,甲方,,
甲,主,202403,20240305,记,3,600101,主营业务收入/产品,销售,,30,甲方,,
甲,主,202412,20241231,记,4,600101,主营业务收入/产品,结转,30,,甲方,,
甲,主,202412,20241231,记,4,4103,本年利润,结转,,30,,,
甲,主,202412,20241231,记,5,4103,本年利润,分配,30,,,,
甲,主,202412,20241231,记,5,410415,利润分配/未分配利润,分配,,30,,,
甲,主,202501,20250103,记,6,1002,银行存款,收款,10,,,,
甲,主,202501,20250103,记,6,112201,应收账款/华东,收款,,10,甲方,,"
            ),
        )],
    );
    db::put(&c, "无余额表按零推算", "1").unwrap();
    c
}

fn row<'a>(rows: &'a [Vec<String>], code: &str) -> &'a [String] {
    rows.iter()
        .find(|r| r[0] == code)
        .unwrap_or_else(|| panic!("缺少科目 {code}，{rows:?}"))
}

#[test]
fn 三年调整期与两种结转() {
    let mut c = years();
    for (year, opening, closing) in [(2024, "80.00", "110.00"), (2025, "110.00", "100.00")] {
        let from = year * 100 + 1;
        let to = year * 100 + 12;
        let rows = query(
            &c,
            &Query {
                from,
                to,
                level: 99,
                ..q("余额")
            },
        )
        .unwrap()
        .rows;
        for code in ["112201", "1122"] {
            assert_eq!(&row(&rows, code)[5], opening);
            assert_eq!(&row(&rows, code)[9], closing);
            assert!(
                row(&rows, code)[13].contains("跨年") && row(&rows, code)[13].contains("调整期")
            );
        }
        for code in ["600101", "6001", "6602"] {
            assert_eq!(row(&rows, code)[5], "0.00");
        }
        for code in ["4104", "410415"] {
            assert_eq!(&row(&rows, code)[4..6], ["贷", opening]);
            assert_eq!(row(&rows, code)[9], "110.00");
        }
        for i in [4, 8] {
            assert_eq!(
                rows.iter()
                    .filter(|r| r[2] == "1")
                    .map(|r| reports::signed(r, i).unwrap().unwrap())
                    .sum::<i64>(),
                0
            );
        }
        let report = reports::run(&mut c, &json!({"from":from,"to":to})).unwrap();
        assert_eq!(
            report_row(&report, "平衡差额"),
            &json!(["平衡差额", "0.00", "0.00"])
        );
        assert_eq!(
            report_row(&report, "未分配利润"),
            &json!(["未分配利润", opening, "110.00"])
        );
    }
    let mid = reports::run(&mut c, &json!({"from":202401,"to":202406})).unwrap();
    assert_eq!(
        report_row(&mid, "其中：未结转本期损益"),
        &json!(["其中：未结转本期损益", "0.00", "30.00"])
    );
    assert_eq!(
        report_row(&mid, "未分配利润"),
        &json!(["未分配利润", "80.00", "110.00"])
    );
    let months = monthly::read(&c, &json!({"from":202402,"to":202403,"code":"112201"})).unwrap();
    assert_eq!(months[0][10], "80.00");
    assert_eq!(months[1][10], "110.00");
    let aux = query(
        &c,
        &Query {
            from: 202501,
            to: 202501,
            aux: "甲方".into(),
            ..q("辅助余额")
        },
    )
    .unwrap()
    .rows;
    assert_eq!(
        &row(&aux, "112201")[4..10],
        ["借", "110.00", "0.00", "10.00", "借", "100.00"]
    );
    assert!(row(&aux, "112201")[13].contains("假设期初为0由序时账推算"));
    assert_eq!(row(&aux, "600101")[5], "0.00");
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 12);
    let suite =
        analysis::Suite::build(&mut c, &json!({"from":202401,"to":202412,"kind":0})).unwrap();
    assert!(suite.options["notices"]
        .to_string()
        .contains("请结合建账时点核实期初"));
    if let Some(file) = std::env::var_os("LEDGER_ROLLING_SAMPLE") {
        db::put(&c, "无余额表按零推算", "").unwrap();
        db::pack(&c, std::path::Path::new(&file)).unwrap();
    }
}

#[test]
fn 默认关闭与单年推算及交接恢复() {
    let mut c = fresh();
    save(&mut c, vec![journal(202301, 100), journal(202303, 20)]);
    let original = query(&c, &q("余额")).unwrap().rows;
    assert_eq!((&original[0][5][..], &original[0][9][..]), ("", ""));
    let detail = Query {
        code: "001".into(),
        ..q("明细")
    };
    assert_eq!(
        query(&c, &detail).unwrap().read(&c, 0, 2).unwrap()[0][9],
        ""
    );
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let rows = query(&c, &q("余额")).unwrap().rows;
    assert_eq!(
        &rows[0][4..10],
        ["平", "0.00", "120.00", "0.00", "借", "120.00"]
    );
    assert!(rows
        .iter()
        .all(|r| r[13].contains("假设期初为0由序时账推算")));
    let lines = query(&c, &detail).unwrap().read(&c, 0, 2).unwrap();
    assert_eq!(lines[0][9], "100.00");
    assert_eq!(lines[1][9], "120.00");
    let report = reports::run(&mut c, &json!({"from":202301,"to":202303})).unwrap();
    assert_eq!(
        report_row(&report, "平衡差额"),
        &json!(["平衡差额", "0.00", "0.00"])
    );
    assert!(report["warnings"]
        .to_string()
        .contains("请结合建账时点核实期初"));
    assert!(query(&c, &q("体检"))
        .unwrap()
        .rows
        .iter()
        .any(|r| r[2].contains("未与原余额表核对")));
    let copy = path("auditbook");
    db::pack(&c, &copy).unwrap();
    db::put(&c, "无余额表按零推算", "").unwrap();
    assert_eq!(query(&c, &q("余额")).unwrap().rows, original);
    assert_eq!(
        query(&db::open(&copy).unwrap(), &q("余额")).unwrap().rows,
        rows
    );
    assert_eq!(scalar(&c, "SELECT count(*) FROM entries"), 4);
}

#[test]
fn 真实余额优先含后续月份和辅助() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            journal(202301, 90),
            journal(202401, 10),
            journal(202403, 20),
            journal(202501, 5),
            sheet(
                "余额",
                "期间,科目编码,科目名称,期末余额\n202403,001,应收账款,530",
            ),
            sheet(
                "辅助余额",
                "期间,科目编码,科目名称,客户,期初余额,期末余额\n202401,001,应收账款,甲方,300,310",
            ),
        ],
    );
    db::put(&c, "无余额表按零推算", "1").unwrap();
    for (page, p, open, close) in [
        ("余额", 202401, "500.00", "510.00"),
        ("余额", 202403, "510.00", "530.00"),
        ("余额", 202501, "530.00", "535.00"),
        ("辅助余额", 202401, "300.00", "310.00"),
        ("辅助余额", 202501, "330.00", "335.00"),
    ] {
        let rows = query(
            &c,
            &Query {
                from: p,
                to: p,
                ..q(page)
            },
        )
        .unwrap()
        .rows;
        let r = row(&rows, "001");
        assert_eq!((&r[5][..], &r[9][..]), (open, close), "{r:?}");
        assert!(!r[13].contains("假设期初为0"), "{r:?}");
    }
}

#[test]
fn 无利润分配科目时推算滚存与制度分类() {
    for (version, name, retained) in [
        ("一般企业·新准则", "收入", "未分配利润"),
        ("小企业会计准则", "主营业务收入", "未分配利润"),
        ("银行·新准则", "利息收入", "未分配利润"),
        ("民非·原制度", "捐赠收入", "非限定性净资产"),
        ("农村集体经济组织", "经营收入", "未分配收益"),
    ] {
        let mut c = fresh();
        let mut j = journal(202401, 88);
        j.rows[2][7] = name.into();
        save(&mut c, vec![j]);
        db::put(&c, "无余额表按零推算", "1").unwrap();
        let rows = query(
            &c,
            &Query {
                from: 202501,
                to: 202501,
                ..q("余额")
            },
        )
        .unwrap()
        .rows;
        assert_eq!(row(&rows, "002")[5], "0.00");
        assert!(rows
            .iter()
            .any(|r| r[1].contains("推算滚存") && r[4] == "贷" && r[5] == "88.00"));
        let r = reports::run(
            &mut c,
            &json!({"from":202501,"to":202501,"version":version}),
        )
        .unwrap();
        assert_eq!(
            report_row(&r, retained)[1],
            "88.00",
            "{version} {}",
            r["warnings"]
        );
        assert_eq!(report_row(&r, "平衡差额")[2], "0.00");
    }
}

#[test]
fn 末级混合基准及跨年辅助逐笔余额() {
    let mut c = years();
    save(&mut c,vec![sheet("余额","期间,科目编码,科目名称,期初余额,期末余额\n202401,112201,应收账款/华东,500,500\n202401,112202,应收账款/华南,60,60")]);
    for (period, open, close) in [(202403, "560.00", "590.00"), (202501, "590.00", "580.00")] {
        let rows = query(
            &c,
            &Query {
                from: period,
                to: period,
                ..q("余额")
            },
        )
        .unwrap()
        .rows;
        let r = row(&rows, "1122");
        assert_eq!((&r[5][..], &r[9][..]), (open, close), "{r:?}");
        assert!(!r[13].contains("假设期初为0"));
    }
    let aux = query(
        &c,
        &Query {
            from: 202401,
            to: 202501,
            code: "112201".into(),
            aux: "甲方".into(),
            ..q("辅助明细")
        },
    )
    .unwrap();
    let lines = aux.read(&c, 0, 10).unwrap();
    assert_eq!(
        (lines[0][9].as_str(), lines[1][9].as_str()),
        ("110.00", "100.00")
    );
}

#[test]
fn 跨年未结转亏损和生产成本() {
    let mut c = fresh();
    save(
        &mut c,
        vec![sheet(
            "序时账",
            &format!(
                "{J}
甲,主,2023-AA,20231231,记,1,500101,生产成本/人工,归集,20,,,,
甲,主,2023-AA,20231231,记,1,660201,管理费用/办公费,费用,50,,,,
甲,主,2023-AA,20231231,记,1,1002,银行存款,支付,,70,,,
甲,主,202501,20250101,记,1,1002,银行存款,增资,10,,,,
甲,主,202501,20250101,记,1,4001,实收资本,增资,,10,,,"
            ),
        )],
    );
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let rows = query(
        &c,
        &Query {
            from: 202501,
            to: 202501,
            ..q("余额")
        },
    )
    .unwrap()
    .rows;
    assert_eq!(row(&rows, "5001")[5], "20.00");
    assert_eq!(row(&rows, "6602")[5], "0.00");
    assert_eq!(&row(&rows, "推算滚存")[4..6], ["借", "50.00"]);
    assert!(row(&rows, "推算滚存")[13].contains("调整期"));
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    assert_eq!(report_row(&r, "平衡差额")[2], "0.00");
}

#[test]
fn 未分配利润后年才出现仍应沿用原科目() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            journal(202301, 70),
            sheet(
                "结转",
                &format!(
                    "{J}
甲,主,202512,20251231,记,1,4103,本年利润,转入,10,,,,
甲,主,202512,20251231,记,1,410401,利润分配-未分配利润,转入,,10,,,"
                ),
            ),
        ],
    );
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let rows = query(
        &c,
        &Query {
            from: 202401,
            to: 202401,
            code: "4104".into(),
            ..q("余额")
        },
    )
    .unwrap()
    .rows;
    assert_eq!(row(&rows, "410401")[5], "70.00");
    assert_eq!(row(&rows, "4104")[5], "70.00");
    assert_eq!(row(&rows, "4104")[7], "0.00");
}

#[test]
fn 只有其他利润分配明细时滚存并入上级() {
    let mut c = fresh();
    save(
        &mut c,
        vec![
            journal(202301, 70),
            sheet(
                "分配",
                &format!(
                    "{J}
甲,主,202312,20231231,记,1,410402,利润分配/提取盈余公积,提取,10,,,,
甲,主,202312,20231231,记,1,4101,盈余公积,提取,,10,,,"
                ),
            ),
        ],
    );
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let rows = query(
        &c,
        &Query {
            from: 202401,
            to: 202401,
            level: 99,
            ..q("余额")
        },
    )
    .unwrap()
    .rows;
    assert_eq!(&row(&rows, "4104")[4..6], ["贷", "60.00"]);
    assert!(rows
        .iter()
        .any(|r| r[0].starts_with("4104") && r[1].contains("推算滚存") && r[5] == "70.00"));
    let r = reports::run(&mut c, &json!({"from":202401,"to":202401})).unwrap();
    assert_eq!(report_row(&r, "未分配利润")[2], "60.00");
    assert_eq!(report_row(&r, "平衡差额")[2], "0.00");
}

#[test]
fn 仅辅助使用推算也须提醒() {
    let mut c = fresh();
    save(&mut c, vec![journal(202501, 50), bal(202501, 50)]);
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501})).unwrap();
    assert!(!r["warnings"].to_string().contains("请结合建账时点核实期初"));
    let r = reports::run(&mut c, &json!({"from":202501,"to":202501,"reclass":true})).unwrap();
    assert!(r["warnings"].to_string().contains("请结合建账时点核实期初"));
    let suite =
        analysis::Suite::build(&mut c, &json!({"from":202501,"to":202501,"kind":7})).unwrap();
    assert!(suite.options["notices"]
        .to_string()
        .contains("请结合建账时点核实期初"));
}

#[test]
fn 本月真实期末优先于下月期初并保留衔接差异() {
    let mut c = fresh();
    save(&mut c,vec![journal(202401,10),sheet("余额","期间,科目编码,科目名称,期初余额,期末余额\n202401,001,应收账款,80,90\n202402,001,应收账款,120,120")]);
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let jan = query(
        &c,
        &Query {
            from: 202401,
            to: 202401,
            ..q("余额")
        },
    )
    .unwrap();
    let feb = query(
        &c,
        &Query {
            from: 202402,
            to: 202402,
            ..q("余额")
        },
    )
    .unwrap();
    assert_eq!(row(&jan.rows, "001")[9], "90.00");
    assert_eq!(row(&feb.rows, "001")[5], "120.00");
}

#[test]
fn 原表已经包含的调整不能滚存两次() {
    let mut c = fresh();
    save(
        &mut c,
        vec![journal(202312, 100), journal(202313, 5), journal(202315, 7)],
    );
    let mut batch = Batch::new(&c, vec![bal(202312, 105)]).unwrap();
    batch.cards[0].cover = "13".into();
    batch.preview(&mut c).unwrap();
    batch.commit(&mut c, "更新").unwrap();
    db::put(&c, "无余额表按零推算", "1").unwrap();
    let rows = query(
        &c,
        &Query {
            from: 202401,
            to: 202401,
            ..q("余额")
        },
    )
    .unwrap()
    .rows;
    assert_eq!(row(&rows, "001")[5], "112.00");
    assert_eq!(row(&rows, "002")[5], "0.00");
    assert_eq!(row(&rows, "推算滚存")[5], "112.00");
}

#[test]
fn 当年真实未分配利润不再叠加往年推算数() {
    let mut c = years();
    save(&mut c, vec![sheet("年初余额","期间,科目编码,科目名称,期初余额,期末余额\n202401,410415,利润分配/未分配利润,-800,-800\n202401,112201,应收账款/华东,800,800")]);
    let rows = query(
        &c,
        &Query {
            from: 202401,
            to: 202412,
            level: 99,
            full: true,
            ..q("余额")
        },
    )
    .unwrap()
    .rows;
    assert_eq!(row(&rows, "410415")[5], "800.00");
    assert_eq!(row(&rows, "4104")[9], "830.00");
    assert_eq!(row(&rows, "112201")[1], "应收账款/华东");
    let r = reports::run(&mut c, &json!({"from":202401,"to":202412})).unwrap();
    assert_eq!(report_row(&r, "未分配利润")[2], "830.00");
    assert_eq!(report_row(&r, "平衡差额")[2], "0.00");
}

#[test]
fn 导出工作簿说明保留推算来源() {
    let mut c = years();
    for page in ["余额", "辅助余额"] {
        let t = Arc::new(
            query(
                &c,
                &Query {
                    from: 202401,
                    to: 202412,
                    ..q(page)
                },
            )
            .unwrap(),
        );
        let s = exporter::Selection::new(&c, t, &[], "整表").unwrap();
        let file = path("xlsx");
        fs::write(&file, s.render(&c, false, |_| Ok(())).unwrap()).unwrap();
        assert!(read(&file).unwrap()[0].rows[0][0].contains("假设期初为0由序时账推算"));
    }
    let suite =
        analysis::Suite::build(&mut c, &json!({"from":202401,"to":202412,"kind":0})).unwrap();
    assert!(suite.sheets[0].note.contains("假设期初为0由序时账推算"));
}
